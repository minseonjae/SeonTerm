<script lang="ts">
  import { app, localStore, type MenuItem } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import type { Folder, Session } from '../lib/types';

  let query = $state('');
  // 닫아 둔 폴더 (앱을 다시 켜도 유지)
  let collapsed = $state<Record<string, boolean>>(loadCollapsed());

  function loadCollapsed(): Record<string, boolean> {
    try {
      const ids: unknown = JSON.parse(localStore.get('collapsed') ?? '[]');
      return Array.isArray(ids) ? Object.fromEntries(ids.filter((x) => typeof x === 'string').map((id) => [id, true])) : {};
    } catch {
      return {};
    }
  }

  $effect(() => {
    // 폴더 목록을 불러온 뒤에는 지워진 폴더 id를 빼고 저장한다
    const exists = new Set(app.folders.map((f) => f.id));
    const ids = Object.keys(collapsed).filter((id) => collapsed[id] && (!exists.size || exists.has(id)));
    localStore.set('collapsed', JSON.stringify(ids));
  });
  // 드래그 중인 항목과 놓을 위치
  //  dropTarget: 'sb:<세션>'(앞) 'sa:<세션>'(뒤) 'fb:<폴더>'(앞) 'fa:<폴더>'(뒤) 'fi:<폴더>'(안) 'root'
  let drag = $state<{ kind: 'session' | 'folder'; id: string } | null>(null);
  let dropTarget = $state<string | null>(null);

  // 보기: 전체(폴더 트리) / 즐겨찾기 / 최근 접속
  type View = 'all' | 'fav' | 'recent';
  let view = $state<View>((['all', 'fav', 'recent'] as const).find((v) => v === localStore.get('sbView')) ?? 'all');
  $effect(() => localStore.set('sbView', view));

  /** 검색: 세션 이름·호스트, 또는 세션이 들어 있는 폴더(상위 폴더 포함)의 이름 */
  function matcher(q: string): (s: Session) => boolean {
    const byId = new Map(app.folders.map((f) => [f.id, f]));
    const hit = new Map<string, boolean>();
    const folderHit = (id: string, depth = 0): boolean => {
      if (!id || depth > 50) return false;
      if (hit.has(id)) return hit.get(id)!;
      const f = byId.get(id);
      const r = !!f && (f.name.toLowerCase().includes(q) || folderHit(f.parent ?? '', depth + 1));
      hit.set(id, r);
      return r;
    };
    return (s) => s.name.toLowerCase().includes(q) || s.host.toLowerCase().includes(q) || folderHit(s.folder ?? '');
  }

  // 트리 구조: 상위 폴더가 없어진 폴더·세션은 최상위로 본다
  const tree = $derived.by(() => {
    const q = query.trim().toLowerCase();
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
    const q = query.trim().toLowerCase();
    const ok = q ? matcher(q) : () => true;
    if (view === 'fav') return app.sessions.filter((s) => s.favorite && ok(s));
    if (view === 'recent') {
      const byId = new Map(app.sessions.map((s) => [s.id, s]));
      return app.recent.map((id) => byId.get(id)).filter((s): s is Session => !!s && ok(s));
    }
    return [];
  });

  /** "상위 / 하위" 폴더 경로 (즐겨찾기·최근 보기에서 세션 옆에 표시) */
  function folderPath(id: string): string {
    const names: string[] = [];
    for (let cur = id, i = 0; cur && i < 50; i++) {
      const f = app.folders.find((x) => x.id === cur);
      if (!f) break;
      names.unshift(f.name);
      cur = f.parent ?? '';
    }
    return names.join(' / ');
  }

  const collapseAll = () => (collapsed = Object.fromEntries(app.folders.map((f) => [f.id, true])));
  const expandAll = () => (collapsed = {});

  /** folderId와 그 하위 폴더 id 전부 (폴더를 자기 안으로 옮기는 것 방지) */
  function descendants(folderId: string): Set<string> {
    const out = new Set<string>([folderId]);
    let grew = true;
    while (grew) {
      grew = false;
      for (const f of app.folders) {
        if (f.parent && out.has(f.parent) && !out.has(f.id)) {
          out.add(f.id);
          grew = true;
        }
      }
    }
    return out;
  }

  /** "폴더로 이동…" 메뉴 항목. 누르면 폴더 고르기 창을 연다 (current = null이면 현재 위치 표시 없음) */
  function moveItem(name: string, exclude: string[], current: string | null, pick: (to: string) => void): MenuItem {
    return {
      label: t('menu.move'),
      icon: 'ti-folder-symlink',
      action: () => (app.movePick = { title: t('move.title', { name }), exclude, current: current ?? '\0', pick }),
    };
  }

  // ── 여러 세션 선택 (클릭 / Ctrl+클릭 / Shift+클릭) ──────────
  let picked = $state<Set<string>>(new Set());
  let pickAnchor: string | null = null;

  /** 지금 화면에 보이는 순서대로 세션 id (펼친 폴더 기준) */
  function visibleOrder(): string[] {
    if (view !== 'all') return flatList.map((s) => s.id);
    const out: string[] = [];
    const walk = (fid: string) => {
      for (const f of tree.childFolders.get(fid) ?? []) if (!collapsed[f.id] || query) walk(f.id);
      for (const s of tree.sessionsIn.get(fid) ?? []) out.push(s.id);
    };
    walk('');
    return out;
  }

  function clickSession(e: MouseEvent, s: Session) {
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

  function openPicked() {
    for (const s of pickedSessions()) app.openSession(s);
  }

  function pickedMenu(e: MouseEvent) {
    const list = pickedSessions();
    const items: MenuItem[] = [
      { label: t('sb.connectN', { n: list.length }), icon: 'ti-plug-connected', action: openPicked },
      { divider: true },
    ];
    const same = list.every((s) => (s.folder ?? '') === (list[0].folder ?? ''));
    items.push(
      moveItem(t('move.nSessions', { n: list.length }), [], same ? (list[0].folder ?? '') : null, (to) =>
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
      { label: t('menu.connect'), icon: 'ti-plug-connected', action: () => app.openSession(s) },
      { label: t('menu.edit'), icon: 'ti-edit', action: () => (app.dialog = { mode: 'edit', session: { ...s } }) },
      {
        label: t('menu.duplicate'),
        icon: 'ti-copy',
        action: () => app.saveSession({ ...s, id: '', name: `${s.name} (copy)`, order: 0, favorite: false }),
      },
      {
        label: t(s.favorite ? 'menu.favRemove' : 'menu.favAdd'),
        icon: s.favorite ? 'ti-star-off' : 'ti-star',
        action: () => app.saveSession({ ...s, favorite: !s.favorite }),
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
      { label: t('menu.newHere'), icon: 'ti-plus', action: () => (app.dialog = { mode: 'new', type: 'SSH', folder: f.id }) },
      { label: t('menu.newSubfolder'), icon: 'ti-folder-plus', action: () => app.createFolder(f.id) },
      { label: t('bulk.menu'), icon: 'ti-list-numbers', action: () => (app.bulkOpen = { folder: f.id }) },
      { label: t('menu.rename'), icon: 'ti-edit', action: () => app.renameFolder(f) },
      { divider: true },
    ];
    items.push(moveItem(f.name, [...blocked], f.parent ?? '', (to) => app.moveFolder(f, to)));
    items.push({ divider: true }, { label: t('menu.delete'), icon: 'ti-trash', danger: true, action: () => app.removeFolder(f) });
    app.openMenu(e, items);
  }

  function moreMenu(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    app.menu = {
      x: r.left,
      y: r.bottom + 4,
      items: [
        { label: t('sb.newFolder'), icon: 'ti-folder-plus', action: () => app.createFolder('') },
        { label: t('bulk.menu'), icon: 'ti-list-numbers', action: () => (app.bulkOpen = { folder: '' }) },
        { divider: true },
        { label: t('xfer.import'), icon: 'ti-file-import', action: () => app.importSessions() },
        { label: t('xfer.export'), icon: 'ti-file-export', action: () => app.exportSessions(false) },
        { label: t('xfer.exportPw'), icon: 'ti-lock-open', action: () => app.exportSessions(true) },
      ],
    };
  }

  function startDrag(e: DragEvent, kind: 'session' | 'folder', id: string) {
    e.stopPropagation();
    if (view !== 'all') return e.preventDefault();
    drag = { kind, id };
    e.dataTransfer?.setData('text/plain', id);
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
  }

  /** 행 안에서 마우스 높이 비율 (0 = 맨 위, 1 = 맨 아래) */
  const ratio = (e: DragEvent) => {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return (e.clientY - r.top) / r.height;
  };

  function accept(e: DragEvent, target: string) {
    e.preventDefault();
    e.stopPropagation();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
    dropTarget = target;
  }

  function overSession(e: DragEvent, s: Session) {
    if (drag?.kind !== 'session' || drag.id === s.id) return;
    accept(e, `${ratio(e) < 0.5 ? 'sb' : 'sa'}:${s.id}`);
  }

  function overFolder(e: DragEvent, f: Folder) {
    if (!drag) return;
    if (drag.kind === 'session') return accept(e, `fi:${f.id}`);
    if (descendants(drag.id).has(f.id)) return; // 자기 자신·하위 폴더에는 못 놓음
    const r = ratio(e);
    accept(e, `${r < 0.25 ? 'fb' : r > 0.75 ? 'fa' : 'fi'}:${f.id}`);
  }

  function overRoot(e: DragEvent) {
    if (drag) accept(e, 'root');
  }

  async function drop(e: DragEvent) {
    e.preventDefault();
    e.stopPropagation();
    const d = drag;
    const target = dropTarget;
    drag = null;
    dropTarget = null;
    if (!d || !target) return;
    const [kind, id] = target === 'root' ? ['root', ''] : [target.slice(0, 2), target.slice(3)];
    const folderOf = (sid: string) => app.sessions.find((s) => s.id === sid)?.folder ?? '';
    const parentOf = (fid: string) => app.folders.find((f) => f.id === fid)?.parent ?? '';

    if (d.kind === 'session') {
      if (kind === 'sb' || kind === 'sa') await app.moveSession(d.id, folderOf(id), id, kind === 'sb' ? 'before' : 'after');
      else if (kind === 'fi') await app.moveSession(d.id, id);
      else if (kind === 'root') await app.moveSession(d.id, '');
    } else {
      if (kind === 'fb' || kind === 'fa') await app.placeFolder(d.id, parentOf(id), id, kind === 'fb' ? 'before' : 'after');
      else if (kind === 'fi') await app.placeFolder(d.id, id);
      else if (kind === 'root') await app.placeFolder(d.id, '');
    }
  }

  function endDrag() {
    drag = null;
    dropTarget = null;
  }

  function leave(e: DragEvent, target: string) {
    // 행 안의 자식 요소로 옮겨갈 때는 무시
    if ((e.currentTarget as HTMLElement).contains(e.relatedTarget as Node)) return;
    if (dropTarget?.endsWith(target)) dropTarget = null;
  }

  /** 폴더를 닫으면 하위 폴더도 모두 닫아서, 다시 열 때 한 단계만 펼쳐지게 한다 */
  function toggle(id: string) {
    if (collapsed[id]) {
      collapsed[id] = false;
      return;
    }
    for (const d of descendants(id)) collapsed[d] = true;
  }
</script>

{#snippet sessionRow(s: Session, depth: number, flat = false)}
  <div
    class="row item"
    class:active={app.activeTab?.session?.id === s.id}
    class:picked={picked.has(s.id)}
    class:dragging={drag?.id === s.id}
    class:drop-before={dropTarget === `sb:${s.id}`}
    class:drop-after={dropTarget === `sa:${s.id}`}
    style:padding-left="{8 + depth * 16}px"
    role="treeitem"
    aria-selected={app.activeTab?.session?.id === s.id}
    tabindex="0"
    draggable={!flat}
    title="{s.username ? s.username + '@' : ''}{s.host}:{s.port}"
    onclick={(e) => clickSession(e, s)}
    ondblclick={() => app.openSession(s)}
    onkeydown={(e) => e.key === 'Enter' && (picked.size > 1 && picked.has(s.id) ? openPicked() : app.openSession(s))}
    oncontextmenu={(e) => sessionMenu(e, s)}
    ondragstart={(e) => startDrag(e, 'session', s.id)}
    ondragend={endDrag}
    ondragover={(e) => overSession(e, s)}
    ondragleave={(e) => leave(e, s.id)}
    ondrop={drop}
  >
    <span class="dot" class:connected={app.isConnected(s.id)}></span>
    <span class="name">{s.name || s.host}</span>
    {#if flat && s.folder && folderPath(s.folder)}<span class="path">{folderPath(s.folder)}</span>{/if}
    {#if s.favorite && !flat}<i class="ti ti-star fav"></i>{/if}
    {#if s.tmux && s.session_type === 'SSH'}<i class="ti ti-layout-board tmux" title="tmux"></i>{/if}
    <span class="kind-tag k-{s.session_type.toLowerCase()}">{s.session_type}</span>
  </div>
{/snippet}

{#snippet folderNode(f: Folder, depth: number)}
  {@const open = !collapsed[f.id] || !!query}
  {#if !query || (tree.deep.get(f.id) ?? 0) > 0}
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
      tabindex="0"
      draggable={!query}
      onclick={() => toggle(f.id)}
      onkeydown={(e) => e.key === 'Enter' && toggle(f.id)}
      oncontextmenu={(e) => folderMenu(e, f)}
      ondragstart={(e) => startDrag(e, 'folder', f.id)}
      ondragend={endDrag}
      ondragover={(e) => overFolder(e, f)}
      ondragleave={(e) => leave(e, f.id)}
      ondrop={drop}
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
      <input placeholder={t('sb.search')} bind:value={query} spellcheck="false" />
      {#if query}
        <button class="clear" aria-label="clear" onclick={() => (query = '')}><i class="ti ti-x"></i></button>
      {/if}
    </div>
    <button class="icon-btn" title={t('sb.newSession')} onclick={() => (app.dialog = { mode: 'new', type: 'SSH', folder: '' })}>
      <i class="ti ti-plus"></i>
    </button>
    <button class="icon-btn" title={t('xfer.more')} onclick={moreMenu}><i class="ti ti-dots-vertical"></i></button>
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
    <div class="tree" role="tree">
      {#each flatList as s (s.id)}
        {@render sessionRow(s, 0, true)}
      {:else}
        <p class="empty">{query ? t('sb.noMatch') : t(view === 'fav' ? 'sb.favEmpty' : 'sb.recentEmpty')}</p>
      {/each}
    </div>
  {:else}
  <div class="tree" role="tree">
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
      ondragover={overRoot}
      ondragleave={() => dropTarget === 'root' && (dropTarget = null)}
      ondrop={drop}
    >
      {#if app.sessions.length === 0}
        <p class="empty">{t('sb.empty')}</p>
        <button class="btn import" onclick={() => app.importSessions()}><i class="ti ti-file-import"></i>{t('xfer.import')}</button>
      {:else if query && tree.total === 0}
        <p class="empty">{t('sb.noMatch')}</p>
      {/if}
    </div>
  </div>
  {/if}
</div>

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
  .row:focus-visible {
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .row.picked {
    background: var(--accent-soft);
  }
  .row.active {
    background: var(--bg-active);
    color: var(--text-strong);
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
