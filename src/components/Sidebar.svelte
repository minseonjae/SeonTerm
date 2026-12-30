<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { IS_MAC } from '../lib/shortcuts';
  import { app, localStore, type MenuItem } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { baseName, folded, kindOf, lookOf, sessionAddr, type Folder, type Session } from '../lib/types';

  let query = $state('');
  /** 검색어 (앞뒤 공백 제거, 소문자) — 비어 있으면 검색 안 함 */
  const q = $derived(folded(query.trim()));
  // 닫아 둔 폴더 (앱을 다시 켜도 유지)
  let collapsed = $state<Record<string, boolean>>(Object.fromEntries(localStore.getList('collapsed').map((id) => [id, true])));

  $effect(() => {
    // 폴더 목록을 불러온 뒤에는 지워진 폴더 id를 빼고 저장한다
    const exists = new Set(app.folders.map((f) => f.id));
    const ids = Object.keys(collapsed).filter((id) => collapsed[id] && (!exists.size || exists.has(id)));
    localStore.set('collapsed', JSON.stringify(ids));
  });
  // 드래그 중인 항목과 놓을 위치
  //  dropTarget: 'sb:<세션>'(앞) 'sa:<세션>'(뒤) 'fb:<폴더>'(앞) 'fa:<폴더>'(뒤) 'fi:<폴더>'(안) 'root'
  //  ids: 함께 옮기는 세션 (여러 개를 골라 둔 상태에서 그 중 하나를 끌면 전부)
  let drag = $state<{ kind: 'session' | 'folder'; id: string; ids: string[] } | null>(null);
  let dropTarget = $state<string | null>(null);
  /** 끄는 동안 포인터를 따라다니는 이름표 */
  let ghost = $state<{ x: number; y: number; label: string } | null>(null);
  let treeEl = $state<HTMLElement | null>(null);

  // 보기: 전체(폴더 트리) / 즐겨찾기 / 최근 접속
  type View = 'all' | 'fav' | 'recent';
  let view = $state<View>((['all', 'fav', 'recent'] as const).find((v) => v === localStore.get('sbView')) ?? 'all');
  $effect(() => localStore.set('sbView', view));

  /** 검색: 세션 이름·호스트, 또는 세션이 들어 있는 폴더(상위 폴더 포함)의 이름.
   *  AI 세션은 경로 전체가 아니라 마지막 폴더 이름만 본다 (앞부분은 모두 같아서 `user`로 서버를 찾을 때 섞여 나온다) */
  function matcher(q: string): (s: Session) => boolean {
    const byId = new Map(app.folders.map((f) => [f.id, f]));
    const hit = new Map<string, boolean>();
    const folderHit = (id: string, depth = 0): boolean => {
      if (!id || depth > 50) return false;
      if (hit.has(id)) return hit.get(id)!;
      const f = byId.get(id);
      const r = !!f && (folded(f.name).includes(q) || folderHit(f.parent ?? '', depth + 1));
      hit.set(id, r);
      return r;
    };
    const place = (s: Session) => (s.session_type === 'AI' ? baseName(s.host) : s.host);
    return (s) => folded(s.name).includes(q) || folded(place(s)).includes(q) || folderHit(s.folder ?? '');
  }

  // 트리 구조: 상위 폴더가 없어진 폴더·세션은 최상위로 본다
  const tree = $derived.by(() => {
    const ids = new Set(app.folders.map((f) => f.id));
    const parentOf = (f: Folder) => (f.parent && ids.has(f.parent) && f.parent !== f.id ? f.parent : '');
    const folderOf = (s: Session) => (s.folder && ids.has(s.folder) ? s.folder : '');
    const visible = q ? app.sessions.filter(matcher(q)) : app.sessions;

    const childFolders = new Map<string, Folder[]>();
    for (const f of app.folders) {
      const p = parentOf(f);
      if (!childFolders.has(p)) childFolders.set(p, []);
      childFolders.get(p)!.push(f);
    }
    const sessionsIn = new Map<string, Session[]>();
    for (const s of visible) {
      const f = folderOf(s);
      if (!sessionsIn.has(f)) sessionsIn.set(f, []);
      sessionsIn.get(f)!.push(s);
    }
    // 하위 폴더까지 합친 세션 수 (검색 중 빈 폴더 숨김용)
    const deep = new Map<string, number>();
    const count = (id: string, guard: Set<string>): number => {
      if (deep.has(id)) return deep.get(id)!;
      if (guard.has(id)) return 0;
      guard.add(id);
      let n = sessionsIn.get(id)?.length ?? 0;
      for (const c of childFolders.get(id) ?? []) n += count(c.id, guard);
      deep.set(id, n);
      return n;
    };
    for (const f of app.folders) count(f.id, new Set());
    return { childFolders, sessionsIn, deep, total: visible.length };
  });

  /** 즐겨찾기·최근 보기의 세션 목록 (검색어 적용) */
  const flatList = $derived.by(() => {
    const ok = q ? matcher(q) : () => true;
    if (view === 'fav') return app.sessions.filter((s) => s.favorite && ok(s));
    if (view === 'recent') {
      const byId = new Map(app.sessions.map((s) => [s.id, s]));
      return app.recent.map((id) => byId.get(id)).filter((s): s is Session => !!s && ok(s));
    }
    return [];
  });


  const collapseAll = () => (collapsed = Object.fromEntries(app.folders.map((f) => [f.id, true])));
  const expandAll = () => (collapsed = {});

  const descendants = (folderId: string) => app.descendantsOf(folderId);

  // 세션 줄마다 탭 목록을 훑지 않도록 한 번만 계산
  const activeSid = $derived(app.activeTab?.session?.id);
  const connectedSids = $derived(new Set(app.tabs.filter((t) => t.status === 'connected' && t.session).map((t) => t.session!.id)));

  /** "폴더로 이동…" 메뉴 항목. 누르면 폴더 고르기 창을 연다 (current가 없으면 현재 위치 표시 없음) */
  function moveItem(name: string, exclude: string[], current: string | undefined, pick: (to: string) => void): MenuItem {
    return {
      label: t('menu.move'),
      icon: 'ti-folder-symlink',
      action: () => (app.movePick = { title: t('move.title', { name }), exclude, current, pick }),
    };
  }

  // ── 여러 세션 선택 (클릭 / Ctrl+클릭 / Shift+클릭) ──────────
  let picked = $state<Set<string>>(new Set());
  let pickAnchor: string | null = null;

  // ── 화면에 보이는 줄 (키보드 이동용) ──────────────────
  //  key: 'f:<폴더>' / 's:<세션>', parent: 들어 있는 폴더 id (최상위는 '')
  type Row = { key: string; kind: 'folder' | 'session'; id: string; parent: string; open: boolean };
  type RowRef = Pick<Row, 'key' | 'kind' | 'id'>;
  const rows = $derived.by(() => {
    if (view !== 'all') return flatList.map((s): Row => ({ key: `s:${s.id}`, kind: 'session', id: s.id, parent: '', open: false }));
    const out: Row[] = [];
    // 화면 그리기(folderNode)와 같은 규칙으로 훑는다
    const walk = (fid: string) => {
      for (const f of tree.childFolders.get(fid) ?? []) {
        if (q && (tree.deep.get(f.id) ?? 0) === 0) continue;
        const open = !collapsed[f.id] || !!q;
        out.push({ key: `f:${f.id}`, kind: 'folder', id: f.id, parent: fid, open });
        if (open) walk(f.id);
      }
      for (const s of tree.sessionsIn.get(fid) ?? []) out.push({ key: `s:${s.id}`, kind: 'session', id: s.id, parent: fid, open: false });
    };
    walk('');
    return out;
  });
  const sessionById = $derived(new Map(app.sessions.map((s) => [s.id, s])));
  const folderById = $derived(new Map(app.folders.map((f) => [f.id, f])));

  // 로빙 tabindex: Tab으로는 목록에서 한 줄(마지막으로 머문 줄)만 거친다
  let focusKey = $state<string | null>(null);
  const currentKey = $derived(rows.some((r) => r.key === focusKey) ? focusKey : (rows[0]?.key ?? null));

  /** 지금 화면에 보이는 순서대로 세션 id (펼친 폴더 기준) */
  function visibleOrder(): string[] {
    return rows.filter((r) => r.kind === 'session').map((r) => r.id);
  }

  /** 줄로 포커스를 옮기고 보이도록 스크롤 */
  async function focusRow(key: string | null | undefined) {
    if (!key) return;
    focusKey = key;
    await tick();
    const el = treeEl?.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
    if (!el) return;
    el.focus({ preventScroll: true });
    el.scrollIntoView({ block: 'nearest' });
  }

  function clickSession(e: MouseEvent, s: Session) {
    if (swallowClick) {
      swallowClick = false;
      return;
    }
    if (e.detail < 2) firstHit = s.id;
    focusKey = `s:${s.id}`;
    if (e.shiftKey && pickAnchor) {
      const order = visibleOrder();
      const a = order.indexOf(pickAnchor);
      const b = order.indexOf(s.id);
      if (a !== -1 && b !== -1) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        picked = new Set([...(e.ctrlKey || e.metaKey ? picked : []), ...order.slice(lo, hi + 1)]);
        return;
      }
    }
    if (e.ctrlKey || e.metaKey) {
      const next = new Set(picked);
      if (next.has(s.id)) next.delete(s.id);
      else next.add(s.id);
      picked = next;
    } else {
      picked = new Set([s.id]);
    }
    pickAnchor = s.id;
  }

  const pickedSessions = () => app.sessions.filter((s) => picked.has(s.id));

  /** 고른 것을 푼다. 세션을 열면 고른 일이 끝난 것이므로 푼다 (남겨 두면 탭을 바꾼 뒤에도 앞에 연 세션이 골라져 있는 것처럼 보인다) */
  const unpick = () => (picked = new Set());
  function open(...list: Session[]) {
    void app.launch(list);
    unpick();
  }
  /** 목록의 빈 곳을 누르면 고른 것을 푼다 */
  function clickBlank(e: MouseEvent) {
    if ((e.target as HTMLElement).closest('[data-key], button')) return;
    const s = down?.kind === 'session' && sessionById.get(down.id);
    if (down && !swallowClick && Math.hypot(e.clientX - down.x, e.clientY - down.y) <= DRAG_START_PX) {
      if (s) clickSession(e, s);
      else clickFolder(e, down.id);
      return;
    }
    firstHit = '';
    if (swallowClick) swallowClick = false; // 끌어서 빈 곳에 놓은 것이다
    else unpick();
  }

  // 검색·폴더 접기·보기 전환으로 화면에서 사라진 세션은 선택에서 뺀다
  // (보이지 않는 세션까지 Enter로 한꺼번에 열리거나 Delete로 지워지는 일 방지)
  $effect(() => {
    const shown = new Set(visibleOrder());
    untrack(() => {
      if ([...picked].some((id) => !shown.has(id))) picked = new Set([...picked].filter((id) => shown.has(id)));
    });
  });

  function openPicked() {
    const list = pickedSessions();
    const isAi = (s: Session) => s.session_type === 'AI';
    // AI를 먼저 연다: 마지막에 연 탭이 앞에 오므로, 여러 서버에 한 번에 로그인하려고 친 비밀번호가 AI에게 가지 않게
    open(...list.filter(isAi), ...list.filter((s) => !isAi(s)));
  }

  function pickedMenu(e: MouseEvent) {
    const list = pickedSessions();
    const items: MenuItem[] = [
      { label: t('sb.connectN', { n: list.length }), icon: 'ti-plug-connected', action: openPicked },
      { divider: true },
    ];
    const same = list.every((s) => (s.folder ?? '') === (list[0].folder ?? ''));
    items.push(
      moveItem(t('move.nSessions', { n: list.length }), [], same ? (list[0].folder ?? '') : undefined, (to) =>
        app.moveSessions(list.map((s) => s.id), to),
      ),
    );
    items.push({ divider: true }, { label: t('sb.deleteN', { n: list.length }), icon: 'ti-trash', danger: true, action: () => app.removeSessions(list) });
    app.openMenu(e, items);
  }

  function sessionMenu(e: MouseEvent, s: Session) {
    // 여러 개를 골라 둔 상태에서 그 중 하나를 우클릭하면 묶음 메뉴
    if (picked.size > 1 && picked.has(s.id)) return pickedMenu(e);
    picked = new Set([s.id]);
    pickAnchor = s.id;
    const items: MenuItem[] = [
      ...(s.session_type === 'AI'
        ? [
            { label: t('ai.runNew'), icon: 'ti-message-plus', action: () => open({ ...s, ai_start: '' }) },
            { label: t('ai.runPick'), icon: 'ti-history', action: () => open({ ...s, ai_start: 'pick' }) },
          ]
        : [{ label: t('menu.connect'), icon: 'ti-plug-connected', action: () => open(s) }]),
      { label: t('menu.edit'), icon: 'ti-edit', action: () => (app.dialog = { mode: 'edit', session: { ...s } }) },
      {
        label: t('menu.duplicate'),
        icon: 'ti-copy',
        action: () => app.duplicateSession(s),
      },
      {
        label: t(s.favorite ? 'menu.favRemove' : 'menu.favAdd'),
        icon: s.favorite ? 'ti-star-off' : 'ti-star',
        action: () => app.setFavorite(s, !s.favorite),
      },
      { divider: true },
    ];
    items.push(moveItem(s.name || s.host, [], s.folder ?? '', (to) => app.moveSession(s.id, to)));
    items.push({ divider: true }, { label: t('menu.delete'), icon: 'ti-trash', danger: true, action: () => app.removeSession(s) });
    app.openMenu(e, items);
  }

  function folderMenu(e: MouseEvent, f: Folder) {
    const blocked = descendants(f.id);
    const items: MenuItem[] = [
      // 이어서 같은 자리에 종류를 고르는 메뉴가 뜬다
      { label: t('menu.newHere'), icon: 'ti-plus', action: () => (app.menu = { x: e.clientX, y: e.clientY, items: app.newSessionItems(f.id) }) },
      { label: t('menu.newSubfolder'), icon: 'ti-folder-plus', action: () => app.createFolder(f.id) },
      { label: t('bulk.menu'), icon: 'ti-list-numbers', action: () => (app.bulkOpen = { folder: f.id }) },
      { label: t('menu.rename'), icon: 'ti-edit', action: () => app.renameFolder(f) },
      { divider: true },
    ];
    items.push(moveItem(f.name, [...blocked], f.parent ?? '', (to) => app.placeFolder(f.id, to)));
    items.push({ divider: true }, { label: t('menu.delete'), icon: 'ti-trash', danger: true, action: () => app.removeFolder(f) });
    app.openMenu(e, items);
  }

  function moreMenu(e: MouseEvent) {
    app.dropMenu(e, 'sb-more', [
      { label: t('sb.newFolder'), icon: 'ti-folder-plus', action: () => app.createFolder('') },
      { label: t('bulk.menu'), icon: 'ti-list-numbers', action: () => (app.bulkOpen = { folder: '' }) },
      { divider: true },
      { label: t('xfer.import'), icon: 'ti-file-import', action: () => (app.importOpen = true) },
      { label: t('xfer.export'), icon: 'ti-file-export', action: () => app.exportSessions(false) },
      { label: t('xfer.exportPw'), icon: 'ti-lock-open', action: () => app.exportSessions(true) },
    ]);
  }

  // ── 끌어서 옮기기 (포인터 이벤트) ─────────────────────
  // Windows에서는 Tauri의 파일 끌어놓기 처리(dragDropEnabled, SFTP가 사용)가 웹뷰 안의 HTML5 드래그를 막아서
  // 포인터 이벤트로 직접 구현한다. 조금 넘게 움직여야 드래그가 시작되므로 그냥 누르면 평소처럼 클릭·더블클릭이 된다.
  /** 이만큼 움직여야 끄는 것이다. 누르다 조금 밀린 것까지 끌기로 보면 고르려던 세션이 옆 폴더로 옮겨진다 (탭 줄과 같은 값) */
  const DRAG_START_PX = 15;
  const SCROLL_EDGE_PX = 32;
  let press: { kind: 'session' | 'folder'; id: string; x: number; y: number; pointerId: number; el: HTMLElement } | null = null;
  /** 폴더를 끌 때 놓을 수 없는 폴더(자기 자신·하위 폴더) */
  let blocked = new Set<string>();
  let lastPt = { x: 0, y: 0 };
  let scrollRaf = 0;
  /** 드래그가 끝난 직후 따라오는 click을 무시한다 (다음 누름에서 풀림) */
  let swallowClick = false;

  /** 누르기 시작한 줄. 누른 채 옆 줄로 조금 밀리면 click이 두 줄을 감싼 목록으로 오므로, 이것으로 어느 줄을 누른 것인지 안다 */
  let down: { kind: 'session' | 'folder'; id: string; x: number; y: number } | null = null;
  /** 더블클릭의 첫 번째가 눌린 줄. 폴더가 펼쳐져 줄이 밀리면 두 번째는 엉뚱한 세션을 누른다 */
  let firstHit = '';

  function pressRow(e: PointerEvent, kind: 'session' | 'folder', id: string) {
    swallowClick = false;
    down = { kind, id, x: e.clientX, y: e.clientY };
    focusKey = `${kind === 'folder' ? 'f' : 's'}:${id}`;
    if (e.button !== 0 || press || drag) return;
    // 기존 규칙: 전체 보기에서만, 폴더는 검색 중이 아닐 때만 옮길 수 있다
    if (view !== 'all' || (kind === 'folder' && q)) return;
    press = { kind, id, x: e.clientX, y: e.clientY, pointerId: e.pointerId, el: e.currentTarget as HTMLElement };
    window.addEventListener('pointermove', onDragMove);
    window.addEventListener('pointerup', onDragUp);
    window.addEventListener('pointercancel', cancelDrag);
    window.addEventListener('keydown', onDragKey, true);
    window.addEventListener('blur', cancelDrag);
  }

  function beginDrag() {
    if (!press) return;
    const { kind, id } = press;
    const ids = kind === 'session' && picked.size > 1 && picked.has(id) ? pickedSessions().map((s) => s.id) : [id];
    blocked = kind === 'folder' ? descendants(id) : new Set();
    const s = sessionById.get(id);
    let label = ids.length > 1 ? t('move.nSessions', { n: ids.length }) : s ? s.name || s.host : '';
    if (kind === 'folder') label = folderById.get(id)?.name ?? '';
    try {
      press.el.setPointerCapture(press.pointerId);
    } catch {
      /* 이미 떼었으면 무시 */
    }
    drag = { kind, id, ids };
    ghost = { ...lastPt, label };
    scrollRaf = requestAnimationFrame(autoScroll);
  }

  function onDragMove(e: PointerEvent) {
    if (!press || e.pointerId !== press.pointerId) return;
    // 왼쪽 버튼이 이미 떼어져 있으면(창 밖에서 놓음) 끌기를 취소한다. 다음에 움직일 때 엉뚱한 곳에 놓이지 않게
    if ((e.buttons & 1) === 0) return cancelDrag();
    lastPt = { x: e.clientX, y: e.clientY };
    if (!drag) {
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) <= DRAG_START_PX) return;
      beginDrag();
    }
    e.preventDefault(); // 끄는 동안 글자 선택 방지
    if (ghost) ghost = { ...ghost, x: e.clientX, y: e.clientY };
    hitTest();
  }

  /** 포인터 아래 줄을 찾아 놓을 위치를 정한다 */
  function hitTest() {
    if (!drag || !treeEl) return;
    const under = document.elementFromPoint(lastPt.x, lastPt.y);
    const el = under && treeEl.contains(under) ? under.closest<HTMLElement>('[data-key], [data-drop]') : null;
    dropTarget = el ? targetFor(el) : null;
  }

  function targetFor(el: HTMLElement): string | null {
    const d = drag;
    if (!d) return null;
    if (el.dataset.drop === 'root') return 'root';
    const key = el.dataset.key ?? '';
    const id = key.slice(2);
    const r = el.getBoundingClientRect();
    // 줄 안에서 포인터 높이 비율 (0 = 맨 위, 1 = 맨 아래)
    const ratio = (lastPt.y - r.top) / r.height;
    if (key.startsWith('s:')) {
      if (d.kind !== 'session' || d.ids.includes(id)) return null;
      return `${ratio < 0.5 ? 'sb' : 'sa'}:${id}`;
    }
    if (key.startsWith('f:')) {
      if (d.kind === 'session') return d.ids.every((s) => sessionById.get(s)?.folder === id) ? null : `fi:${id}`; // 이미 든 폴더에 놓으면 순서만 맨 뒤로 바뀐다
      if (blocked.has(id)) return null; // 자기 자신·하위 폴더에는 못 놓음
      return `${ratio < 0.25 ? 'fb' : ratio > 0.75 ? 'fa' : 'fi'}:${id}`;
    }
    return null;
  }

  /** 목록 위·아래 가장자리 근처에 있으면 목록을 스크롤한다 */
  function autoScroll() {
    if (!drag) return;
    if (treeEl) {
      const r = treeEl.getBoundingClientRect();
      const { x, y } = lastPt;
      let dy = 0;
      if (y < r.top + SCROLL_EDGE_PX) dy = -(r.top + SCROLL_EDGE_PX - y);
      else if (y > r.bottom - SCROLL_EDGE_PX) dy = y - (r.bottom - SCROLL_EDGE_PX);
      if (dy && x >= r.left && x <= r.right) {
        const before = treeEl.scrollTop;
        treeEl.scrollTop += Math.max(-20, Math.min(20, Math.round(dy / 3) || Math.sign(dy)));
        if (treeEl.scrollTop !== before) hitTest();
      }
    }
    scrollRaf = requestAnimationFrame(autoScroll);
  }

  function onDragUp(e: PointerEvent) {
    if (!press || e.pointerId !== press.pointerId) return;
    const d = drag;
    const target = dropTarget;
    finishDrag();
    if (!d) return; // 움직이지 않았으면 평소 클릭으로 처리된다
    swallowClick = true;
    if (target) void drop(d, target);
  }

  function onDragKey(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    if (drag) {
      // Esc: 드래그 취소 (뒤따르는 click도 무시)
      e.preventDefault();
      e.stopPropagation();
      swallowClick = true;
    }
    finishDrag();
  }

  function cancelDrag() {
    if (drag) swallowClick = true;
    finishDrag();
  }

  function finishDrag() {
    window.removeEventListener('pointermove', onDragMove);
    window.removeEventListener('pointerup', onDragUp);
    window.removeEventListener('pointercancel', cancelDrag);
    window.removeEventListener('keydown', onDragKey, true);
    window.removeEventListener('blur', cancelDrag);
    cancelAnimationFrame(scrollRaf);
    if (press?.el.hasPointerCapture(press.pointerId)) press.el.releasePointerCapture(press.pointerId);
    press = null;
    drag = null;
    dropTarget = null;
    ghost = null;
  }

  $effect(() => finishDrag); // 사이드바가 사라질 때 리스너 정리

  async function drop(d: NonNullable<typeof drag>, target: string) {
    const [kind, id] = target === 'root' ? ['root', ''] : [target.slice(0, 2), target.slice(3)];
    const folderOf = (sid: string) => sessionById.get(sid)?.folder ?? '';
    const parentOf = (fid: string) => folderById.get(fid)?.parent ?? '';

    if (d.kind === 'session') {
      const pos = kind === 'sb' ? 'before' : 'after';
      if (d.ids.length > 1) {
        // 여러 세션: 원래 순서를 지키며 한꺼번에 옮긴다
        if (kind === 'sb' || kind === 'sa') await app.moveSessionsAt(d.ids, folderOf(id), id, pos);
        else if (kind === 'fi') await app.moveSessions(d.ids, id);
        else if (kind === 'root') await app.moveSessions(d.ids, '');
      } else {
        if (kind === 'sb' || kind === 'sa') await app.moveSession(d.id, folderOf(id), id, pos);
        else if (kind === 'fi') await app.moveSession(d.id, id);
        else if (kind === 'root') await app.moveSession(d.id, '');
      }
    } else {
      if (kind === 'fb' || kind === 'fa') await app.placeFolder(d.id, parentOf(id), id, kind === 'fb' ? 'before' : 'after');
      else if (kind === 'fi') await app.placeFolder(d.id, id);
      else if (kind === 'root') await app.placeFolder(d.id, '');
    }
  }

  // ── 키보드 ────────────────────────────────────
  /** 키보드로 메뉴를 연 직후 뒤따르는 기본 contextmenu 이벤트는 무시한다 (메뉴가 두 번 열리지 않게) */
  let kbMenuUntil = 0;

  function rowContextMenu(e: MouseEvent, row: RowRef) {
    if (performance.now() < kbMenuUntil) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    focusKey = row.key;
    openRowMenu(e, row);
  }

  function openRowMenu(e: MouseEvent, row: RowRef) {
    const s = row.kind === 'session' ? sessionById.get(row.id) : undefined;
    const f = row.kind === 'folder' ? folderById.get(row.id) : undefined;
    if (s) sessionMenu(e, s);
    else if (f) folderMenu(e, f);
  }

  /** 줄 위치에 우클릭 메뉴를 연다 (메뉴 키 / Shift+F10) */
  function menuAtRow(el: HTMLElement, row: RowRef) {
    kbMenuUntil = performance.now() + 1000;
    const r = el.getBoundingClientRect();
    openRowMenu(new MouseEvent('contextmenu', { clientX: r.left + 24, clientY: r.bottom }), row);
  }

  /**
   * idx 줄로 이동. extend = Shift(여러 개 선택 넓히기), focusOnly = Ctrl/⌘(선택은 그대로 두고 포커스만)
   */
  function goRow(idx: number, extend = false, focusOnly = false) {
    const r = rows[idx];
    if (!r) return;
    const prev = rows.find((x) => x.key === currentKey);
    if (!focusOnly) {
      if (r.kind === 'session') {
        if (extend) {
          const order = visibleOrder();
          if (!pickAnchor || !order.includes(pickAnchor)) pickAnchor = prev?.kind === 'session' ? prev.id : r.id;
          const a = order.indexOf(pickAnchor);
          const b = order.indexOf(r.id);
          const [lo, hi] = a < b ? [a, b] : [b, a];
          picked = new Set(order.slice(lo, hi + 1));
        } else {
          picked = new Set([r.id]);
          pickAnchor = r.id;
        }
      } else if (!extend) {
        picked = new Set();
      }
    }
    void focusRow(r.key);
  }

  async function deleteRow(row: Row, idx: number) {
    const s = row.kind === 'session' ? sessionById.get(row.id) : undefined;
    const f = row.kind === 'folder' ? folderById.get(row.id) : undefined;
    if (s) await (picked.size > 1 && picked.has(s.id) ? app.removeSessions(pickedSessions()) : app.removeSession(s));
    else if (f) await app.removeFolder(f);
    // 확인창이 닫히거나 줄이 지워져 포커스를 잃었으면 같은 자리의 줄로 되돌린다
    await tick();
    const lost = !document.activeElement || document.activeElement === document.body;
    if (lost) void focusRow(rows.some((r) => r.key === row.key) ? row.key : rows[Math.min(idx, rows.length - 1)]?.key);
  }

  function rowKey(e: KeyboardEvent, key: string) {
    if (e.isComposing || e.target !== e.currentTarget) return;
    const i = rows.findIndex((r) => r.key === key);
    const row = rows[i];
    if (!row) return;
    const s = row.kind === 'session' ? sessionById.get(row.id) : undefined;
    const f = row.kind === 'folder' ? folderById.get(row.id) : undefined;
    const mod = e.ctrlKey || e.metaKey;
    // 키를 누르고 있을 때 반복되는 keydown은 무시 (Enter 반복으로 같은 세션이 여러 번 열리는 것 방지).
    // 화살표·Home·End 이동만 반복을 허용합니다.
    if (e.repeat && !['ArrowDown', 'ArrowUp', 'Home', 'End', 'ArrowLeft', 'ArrowRight'].includes(e.key)) {
      if (['Enter', ' ', 'F2', 'Delete', 'ContextMenu', 'F10', 'Backspace'].includes(e.key)) {
        e.preventDefault();
        e.stopPropagation();
      }
      return;
    }
    let handled = true;
    switch (e.key) {
      case 'ArrowDown':
        goRow(i + 1, e.shiftKey, mod);
        break;
      case 'ArrowUp':
        goRow(i - 1, e.shiftKey, mod);
        break;
      case 'Home':
        goRow(0, e.shiftKey, mod);
        break;
      case 'End':
        goRow(rows.length - 1, e.shiftKey, mod);
        break;
      case 'ArrowRight':
        // 닫힌 폴더는 펼치고, 열린 폴더는 첫 번째 하위 항목으로
        if (row.kind === 'folder') {
          if (!row.open) toggle(row.id);
          else if (rows[i + 1]?.parent === row.id) goRow(i + 1);
        }
        break;
      case 'ArrowLeft':
        // 열린 폴더는 접고, 아니면 상위 폴더로
        if (row.kind === 'folder' && row.open && !q) toggle(row.id);
        else if (row.parent) goRow(rows.findIndex((r) => r.key === `f:${row.parent}`));
        break;
      case 'Enter':
        if (s) {
          if (picked.size > 1 && picked.has(s.id)) openPicked();
          else open(s);
        } else if (f) toggle(f.id);
        break;
      case ' ':
        // Space: 세션 선택 (Ctrl/⌘+Space는 선택에 넣고 빼기), 폴더는 접기·펼치기
        if (s) {
          if (mod) {
            const next = new Set(picked);
            if (next.has(s.id)) next.delete(s.id);
            else next.add(s.id);
            picked = next;
          } else picked = new Set([s.id]);
          pickAnchor = s.id;
        } else if (f) toggle(f.id);
        break;
      case 'F2':
        if (s) app.dialog = { mode: 'edit', session: { ...s } };
        else if (f) void app.renameFolder(f);
        break;
      case 'Delete':
        void deleteRow(row, i);
        break;
      case 'Backspace':
        // macOS: ⌘+Backspace로 삭제 (Finder와 같음)
        if (IS_MAC && e.metaKey) void deleteRow(row, i);
        else handled = false;
        break;
      case 'Escape':
        if (picked.size) unpick();
        else handled = false;
        break;
      case 'ContextMenu':
        menuAtRow(e.currentTarget as HTMLElement, row);
        break;
      case 'F10':
        if (e.shiftKey) menuAtRow(e.currentTarget as HTMLElement, row);
        else handled = false;
        break;
      default:
        handled = false;
    }
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  }

  /** 검색창: ↓ 첫 결과로 이동, Enter 첫 세션 열기, Esc 검색어 지우기 */
  function searchKey(e: KeyboardEvent) {
    if (e.isComposing || e.keyCode === 229) return; // 한글 조합 중
    if (e.key === 'ArrowDown' && rows.length) {
      e.preventDefault();
      void focusRow(rows[0].key);
    } else if (e.key === 'Enter' && q) {
      // 반복 입력은 무시 (Enter를 길게 눌러 같은 세션이 여러 번 열리는 것 방지)
      if (e.repeat) {
        e.preventDefault();
        return;
      }
      const first = rows.find((r) => r.kind === 'session');
      const s = first && sessionById.get(first.id);
      if (s) {
        e.preventDefault();
        void app.launch([s]);
        // 포커스를 검색창에 남겨 두면, 연결된 뒤에 친 글자(비밀번호 등)가 원격 화면이 아니라 검색창에 들어간다
        if (s.session_type === 'RDP' || s.session_type === 'VNC') (e.currentTarget as HTMLElement).blur();
      }
    } else if (e.key === 'Escape' && query) {
      e.preventDefault();
      e.stopPropagation();
      query = '';
    }
  }

  function clickFolder(e: MouseEvent, id: string) {
    if (swallowClick) {
      swallowClick = false;
      return;
    }
    if (e.detail > 1) return; // 더블클릭하면 펼쳤다가 도로 접힌다
    firstHit = '';
    focusKey = `f:${id}`;
    toggle(id);
  }

  /** 폴더를 닫으면 하위 폴더도 모두 닫아서, 다시 열 때 한 단계만 펼쳐지게 한다 */
  function toggle(id: string) {
    // 검색 중에는 모든 폴더를 펼쳐 보여 주므로 눌러도 화면이 그대로다. 보이지 않는 접힘 상태만 바뀌어 저장되지 않게 한다
    if (q) return;
    if (collapsed[id]) {
      collapsed[id] = false;
      return;
    }
    for (const d of descendants(id)) collapsed[d] = true;
  }
</script>

{#snippet sessionRow(s: Session, depth: number, flat = false)}
  {@const look = lookOf(kindOf(s.session_type), s)}
  <div
    class="row item"
    class:active={activeSid === s.id}
    class:picked={picked.has(s.id)}
    class:dragging={!!drag?.ids.includes(s.id)}
    class:drop-before={dropTarget === `sb:${s.id}`}
    class:drop-after={dropTarget === `sa:${s.id}`}
    style:padding-left="{8 + depth * 16}px"
    role="treeitem"
    aria-selected={picked.has(s.id)}
    aria-current={activeSid === s.id ? 'true' : undefined}
    tabindex={currentKey === `s:${s.id}` ? 0 : -1}
    data-key="s:{s.id}"
    title={sessionAddr(s)}
    onpointerdown={(e) => pressRow(e, 'session', s.id)}
    onclick={(e) => clickSession(e, s)}
    ondblclick={() => firstHit === s.id && open(s)}
    onkeydown={(e) => rowKey(e, `s:${s.id}`)}
    oncontextmenu={(e) => rowContextMenu(e, { key: `s:${s.id}`, kind: 'session', id: s.id })}
  >
    <span class="dot" class:connected={connectedSids.has(s.id)}></span>
    <span class="name">{s.name || s.host}</span>
    {#if flat && s.folder && app.folderPaths.get(s.folder)}<span class="path">{app.folderPaths.get(s.folder)}</span>{/if}
    {#if s.favorite && !flat}<i class="ti ti-star fav"></i>{/if}
    {#if s.tmux && s.session_type === 'SSH'}<i class="ti ti-layout-board tmux" title="tmux"></i>{/if}
    <span class="kind-tag k-{look.tone}">{look.tag}</span>
  </div>
{/snippet}

{#snippet folderNode(f: Folder, depth: number)}
  {@const open = !collapsed[f.id] || !!q}
  {#if !q || (tree.deep.get(f.id) ?? 0) > 0}
    <div
      class="row folder"
      class:dragging={drag?.id === f.id}
      class:drop-in={dropTarget === `fi:${f.id}`}
      class:drop-before={dropTarget === `fb:${f.id}`}
      class:drop-after={dropTarget === `fa:${f.id}`}
      style:padding-left="{8 + depth * 16}px"
      role="treeitem"
      aria-selected="false"
      aria-expanded={open}
      tabindex={currentKey === `f:${f.id}` ? 0 : -1}
      data-key="f:{f.id}"
      onpointerdown={(e) => pressRow(e, 'folder', f.id)}
      onclick={(e) => clickFolder(e, f.id)}
      onkeydown={(e) => rowKey(e, `f:${f.id}`)}
      oncontextmenu={(e) => rowContextMenu(e, { key: `f:${f.id}`, kind: 'folder', id: f.id })}
    >
      <i class="ti {open ? 'ti-chevron-down' : 'ti-chevron-right'} chev"></i>
      <i class="ti {open ? 'ti-folder-open' : 'ti-folder'} ficon"></i>
      <span class="name">{f.name}</span>
      <span class="count">{tree.deep.get(f.id) ?? 0}</span>
    </div>
    {#if open}
      {#each tree.childFolders.get(f.id) ?? [] as child (child.id)}
        {@render folderNode(child, depth + 1)}
      {/each}
      {#each tree.sessionsIn.get(f.id) ?? [] as s (s.id)}
        {@render sessionRow(s, depth + 1)}
      {/each}
    {/if}
  {/if}
{/snippet}

<div class="sidebar">
  <div class="head">
    <div class="search">
      <i class="ti ti-search"></i>
      <input placeholder={t('sb.search')} bind:value={query} spellcheck="false" onkeydown={searchKey} />
      {#if query}
        <button class="clear" aria-label={t('a11y.clear')} onclick={() => (query = '')}><i class="ti ti-x"></i></button>
      {/if}
    </div>
    <button class="icon-btn" title={t('sb.newSession')} aria-haspopup="menu" onclick={(e) => app.dropMenu(e, 'sb-new', app.newSessionItems(''))}>
      <i class="ti ti-plus"></i>
    </button>
    <button class="icon-btn" title={t('xfer.more')} aria-haspopup="menu" onclick={moreMenu}><i class="ti ti-dots-vertical"></i></button>
  </div>

  <div class="views">
    <div class="vtabs" role="tablist">
      <button role="tab" aria-selected={view === 'all'} class:on={view === 'all'} onclick={() => (view = 'all')}>{t('sb.tabAll')}</button>
      <button role="tab" aria-selected={view === 'fav'} class:on={view === 'fav'} onclick={() => (view = 'fav')}>
        <i class="ti ti-star"></i>{t('sb.tabFav')}
      </button>
      <button role="tab" aria-selected={view === 'recent'} class:on={view === 'recent'} onclick={() => (view = 'recent')}>
        <i class="ti ti-history"></i>{t('sb.tabRecent')}
      </button>
    </div>
    {#if view === 'all' && app.folders.length}
      <button class="icon-btn sm" title={t('sb.collapseAll')} aria-label={t('sb.collapseAll')} onclick={collapseAll}>
        <i class="ti ti-fold-up"></i>
      </button>
      <button class="icon-btn sm" title={t('sb.expandAll')} aria-label={t('sb.expandAll')} onclick={expandAll}>
        <i class="ti ti-fold-down"></i>
      </button>
    {/if}
  </div>

  {#if view !== 'all'}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
    <div class="tree" role="tree" aria-multiselectable="true" bind:this={treeEl} onpointerdowncapture={() => (down = null)} onclick={clickBlank}>
      {#each flatList as s (s.id)}
        {@render sessionRow(s, 0, true)}
      {:else}
        <p class="empty">{q ? t('sb.noMatch') : t(view === 'fav' ? 'sb.favEmpty' : 'sb.recentEmpty')}</p>
      {/each}
    </div>
  {:else}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
  <div class="tree" class:dnd={!!drag} role="tree" aria-multiselectable="true" bind:this={treeEl} onpointerdowncapture={() => (down = null)} onclick={clickBlank}>
    {#each tree.childFolders.get('') ?? [] as f (f.id)}
      {@render folderNode(f, 0)}
    {/each}

    {#each tree.sessionsIn.get('') ?? [] as s (s.id)}
      {@render sessionRow(s, 0)}
    {/each}

    <div
      class="root-drop"
      class:drop-in={dropTarget === 'root'}
      role="presentation"
      data-drop="root"
    >
      {#if app.sessions.length === 0}
        <p class="empty">{t('sb.empty')}</p>
        <button class="btn import" onclick={() => (app.importOpen = true)}><i class="ti ti-file-import"></i>{t('xfer.import')}</button>
      {:else if q && tree.total === 0}
        <p class="empty">{t('sb.noMatch')}</p>
      {/if}
    </div>
  </div>
  {/if}
</div>

{#if ghost}
  <!-- 끄는 동안 포인터를 따라다니는 이름표 (포인터 아래 줄 찾기를 가리지 않게 pointer-events: none) -->
  <div class="drag-ghost" style:left="{ghost.x + 12}px" style:top="{ghost.y + 10}px">
    <i class="ti {drag?.kind === 'folder' ? 'ti-folder' : 'ti-terminal-2'}"></i>{ghost.label}
  </div>
{/if}

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 8px 6px 6px 8px;
  }
  .search {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 6px;
    background: var(--bg-input);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 0 6px 0 8px;
    min-width: 0;
    color: var(--text-mute);
  }
  .search:focus-within {
    border-color: var(--accent);
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: none;
    background: none;
    padding: 6px 0;
  }
  .clear {
    color: var(--text-mute);
    display: flex;
  }
  .tree {
    flex: 1;
    overflow-y: auto;
    padding: 2px 6px 8px;
    display: flex;
    flex-direction: column;
  }
  .row {
    flex: none; /* 목록이 길어지면 줄이 납작해져, 폴더를 펼칠 때 누르던 줄이 밀린다 */
    display: flex;
    align-items: center;
    gap: 7px;
    height: 28px;
    padding: 0 8px;
    border-radius: var(--radius);
    color: var(--text);
    cursor: default;
    outline: none;
    border-top: 2px solid transparent;
    border-bottom: 2px solid transparent;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row {
    user-select: none;
    -webkit-user-select: none;
  }
  .row:focus-visible {
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .tree.dnd,
  .tree.dnd .row {
    cursor: grabbing;
  }
  .drag-ghost {
    position: fixed;
    z-index: 1000;
    pointer-events: none;
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 240px;
    padding: 4px 10px;
    border-radius: var(--radius);
    background: var(--bg-active);
    border: 1px solid var(--accent);
    color: var(--text-strong);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.25);
  }
  .row.picked {
    background: var(--accent-soft);
  }
  /* 지금 보는 탭의 세션은 왼쪽 막대로만 표시한다. 배경색은 고른 것(.picked)에만 쓴다: 둘 다 배경색이면 다른 것을 골라도 풀리지 않는 것처럼 보인다 */
  .row.active {
    position: relative;
  }
  .row.active::before {
    content: '';
    position: absolute;
    left: 0;
    top: 4px;
    bottom: 4px;
    width: 3px;
    border-radius: 2px;
    background: var(--accent);
  }
  .folder {
    color: var(--text-dim);
    font-weight: 500;
  }
  .folder.drop-in,
  .root-drop.drop-in {
    background: var(--accent-soft);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .row.dragging {
    opacity: 0.45;
  }
  .row.drop-after {
    border-bottom-color: var(--accent);
  }
  .row.drop-before {
    border-top-color: var(--accent);
  }
  .chev {
    font-size: 13px;
    width: 13px;
  }
  .ficon {
    font-size: 15px;
    color: var(--warn);
  }
  .tmux {
    font-size: 13px;
    color: var(--c-ssh);
    opacity: 0.8;
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .views {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 6px 4px 8px;
  }
  .vtabs {
    flex: 1;
    display: flex;
    gap: 2px;
    min-width: 0;
  }
  .vtabs button {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 3px 8px;
    border-radius: var(--radius);
    font-size: 12px;
    color: var(--text-dim);
    white-space: nowrap;
  }
  .vtabs button:hover {
    background: var(--bg-hover);
  }
  .vtabs button.on {
    background: var(--bg-active);
    color: var(--text-strong);
  }
  .icon-btn.sm {
    width: 24px;
    height: 24px;
    font-size: 14px;
  }
  .fav {
    font-size: 12px;
    color: var(--warn);
  }
  .path {
    max-width: 45%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 11px;
    color: var(--text-mute);
  }
  .count {
    font-size: 11px;
    color: var(--text-mute);
  }
  .root-drop {
    flex: 1;
    min-height: 40px;
    border-radius: var(--radius);
    margin-top: 4px;
  }
  .empty {
    color: var(--text-mute);
    text-align: center;
    margin: 24px 0 12px;
  }
  .import {
    display: flex;
    margin: 0 auto;
    height: 28px;
    font-size: 12px;
  }
</style>
