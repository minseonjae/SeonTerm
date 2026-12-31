<script lang="ts" module>
  /** 목록에 보여 줄 항목 (원격 FileEntry, 로컬 LocalEntry 모두 맞음) */
  export interface ListItem {
    name: string;
    path: string;
    is_dir: boolean;
    size: number;
    modified: string;
    permissions?: string;
    hidden?: boolean;
  }

  export function formatSize(n: number): string {
    if (n < 1024) return `${n} B`;
    const u = ['KB', 'MB', 'GB', 'TB'];
    let v = n / 1024;
    let i = 0;
    while (v >= 1024 && i < u.length - 1) {
      v /= 1024;
      i++;
    }
    return `${v.toFixed(v < 10 ? 1 : 0)} ${u[i]}`;
  }
</script>

<script lang="ts" generics="T extends ListItem">
  // SFTP 탭의 파일 목록 (서버 칸·내 PC 칸 공용): 머리글 정렬, 행, 선택(Ctrl/Shift), 키보드 이동
  // 목록 내용·폴더 이동·파일 작업은 부모가 맡고, 여기서는 보여 주고 입력을 알려 주기만 한다
  import { t } from '../../lib/i18n';
  import { IS_MAC } from '../../lib/shortcuts';

  type SortKey = 'name' | 'size' | 'modified' | 'permissions';

  let {
    entries,
    folder,
    selected = $bindable(),
    showUp,
    showPerm = false,
    compact = false,
    showEmpty,
    dropActive = false,
    onopen,
    onup,
    onrefresh,
    onrename,
    ondelete,
    onmenu,
    onbgmenu,
    onpress,
  }: {
    /** 보여 줄 항목 (숨김 파일 거르기는 부모가 함) */
    entries: T[];
    /** 보고 있는 폴더. 바뀌면 맨 위부터 보여 준다 */
    folder: string;
    selected: Set<string>;
    /** ".." 줄 보이기 (루트가 아닐 때) */
    showUp: boolean;
    /** 권한 열 (서버 칸만) */
    showPerm?: boolean;
    /** 좁은 칸용 (이름 열 최소 폭을 줄임) */
    compact?: boolean;
    /** 빈 폴더 안내 보이기 */
    showEmpty: boolean;
    /** 칸 사이 끌어 놓기 대상으로 강조 */
    dropActive?: boolean;
    onopen: (f: T) => void;
    onup: () => void;
    onrefresh: () => void;
    onrename: (f: T) => void;
    /** 없으면 Delete 키가 아무것도 하지 않음 */
    ondelete?: (items: T[]) => void;
    onmenu: (e: MouseEvent, f: T, items: T[]) => void;
    onbgmenu: (e: MouseEvent) => void;
    /** 행을 누름 (칸 사이 끌기 시작 판단용) */
    onpress?: (e: PointerEvent, f: T) => void;
  } = $props();

  let sortKey = $state<SortKey>('name');
  let sortAsc = $state(true);
  let anchor: string | null = null; // Shift 범위 선택 기준
  let lastKeyPath: string | null = null;
  let listEl: HTMLDivElement;

  // 그대로 두면 앞 폴더에서 내려 둔 자리가 남아, 새로 연 폴더의 가운데나 끝이 보인다.
  // 숨은 탭의 목록은 스크롤할 수 없고 다시 보일 때 앞의 자리가 되살아나므로, 보이게 된 뒤에 올린다
  $effect(() => {
    if (!folder) return;
    const ro = new ResizeObserver(() => {
      if (!listEl.clientHeight) return;
      listEl.scrollTop = 0;
      ro.disconnect();
    });
    ro.observe(listEl);
    return () => ro.disconnect();
  });

  // 비교기는 한 번만 만들어 재사용한다. 옵션 없는 기본 Collator라 localeCompare와 순서가 같다
  const collator = new Intl.Collator();

  const view = $derived.by(() => {
    const dir = sortAsc ? 1 : -1;
    // 이름 정렬에 쓰는 소문자 이름은 비교할 때마다 만들지 않고 항목마다 한 번만 만든다
    const lower = new Map<T, string>();
    if (sortKey === 'name') for (const f of entries) lower.set(f, f.name.toLowerCase());
    return [...entries].sort((a, b) => {
      if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1; // 폴더 먼저
      let c = 0;
      if (sortKey === 'size') c = a.size - b.size;
      else if (sortKey === 'modified') c = collator.compare(a.modified, b.modified);
      else if (sortKey === 'permissions') c = collator.compare(a.permissions ?? '', b.permissions ?? '');
      else c = collator.compare(lower.get(a)!, lower.get(b)!);
      return c * dir || collator.compare(a.name, b.name);
    });
  });
  const selectedEntries = $derived(view.filter((f) => selected.has(f.path)));
  const isHidden = (f: T) => f.hidden ?? f.name.startsWith('.');

  function sortBy(k: SortKey) {
    if (sortKey === k) sortAsc = !sortAsc;
    else {
      sortKey = k;
      sortAsc = true;
    }
  }

  // ── 선택 (클릭 / Ctrl / Shift) ───────────────────────
  /** 이 줄만 고른다. Shift로 넓힐 기준도 옮긴다 (끌기를 시작할 때 부모도 부른다) */
  export function pickOne(f: T) {
    selected = new Set([f.path]);
    anchor = lastKeyPath = f.path;
  }

  function clickRow(e: MouseEvent, f: T) {
    const next = new Set(e.ctrlKey || e.metaKey ? selected : []);
    const a = anchor ? view.findIndex((x) => x.path === anchor) : -1;
    if (e.shiftKey && a !== -1) {
      const b = view.findIndex((x) => x.path === f.path);
      const [lo, hi] = a < b ? [a, b] : [b, a];
      for (const x of view.slice(lo, hi + 1)) next.add(x.path);
    } else if ((e.ctrlKey || e.metaKey) && next.has(f.path)) {
      next.delete(f.path);
    } else {
      next.add(f.path);
      anchor = f.path;
    }
    selected = next;
    lastKeyPath = f.path; // 이어서 누른 Shift+화살표가 전에 방향키로 간 줄이 아니라 누른 줄에서 넓어지게
  }

  /** 방향키로 선택 이동 (Shift면 범위 선택) */
  function moveCursor(step: number, extend: boolean) {
    if (!view.length) return;
    const cur = view.findIndex((f) => f.path === lastKeyPath); // 마지막으로 간 줄 (Shift로 고른 뒤라면 범위의 끝)
    const from = cur === -1 ? view.findIndex((f) => selected.has(f.path)) : cur;
    // 고른 것이 없으면 목록 바깥에서 들어온다 (↓·End는 맨 위에서, ↑·Home은 맨 아래에서)
    const next = Math.max(0, Math.min(view.length - 1, (from === -1 && step < 0 ? view.length : from) + step));
    const f = view[next];
    const a = anchor ? view.findIndex((x) => x.path === anchor) : -1;
    if (extend && a !== -1) {
      const [lo, hi] = a < next ? [a, next] : [next, a];
      selected = new Set(view.slice(lo, hi + 1).map((x) => x.path));
    } else {
      selected = new Set([f.path]);
      anchor = f.path;
    }
    lastKeyPath = f.path;
    showRow(f);
  }

  /** 줄을 보이는 곳까지 스크롤하고 그 요소를 돌려준다 */
  function showRow(f: T) {
    const el = listEl.querySelector<HTMLElement>(`[data-path="${CSS.escape(f.path)}"]`);
    el?.scrollIntoView({ block: 'nearest' });
    return el;
  }

  /** 메뉴 키·Shift+F10: 고른 줄 아래에 그 줄의 메뉴를 연다. 맡겨 두면 포커스를 가진 목록이 contextmenu를 받아 빈 곳의 메뉴가 뜬다 */
  function menuByKey() {
    const f = selectedEntries.find((x) => x.path === lastKeyPath) ?? selectedEntries[0];
    const r = ((f && showRow(f)) || listEl).getBoundingClientRect();
    const at = new MouseEvent('contextmenu', { clientX: r.left + 24, clientY: f ? r.bottom : r.top + 28 });
    if (f) rowMenu(at, f);
    else onbgmenu(at);
  }

  function onListKey(e: KeyboardEvent) {
    // 정렬 머리글에서 친 Enter는 그 단추가 처리하게 둔다. 다른 키는 목록이 받는다 (Windows에서는 누른 머리글에 포커스가 남는다)
    if (e.key === 'Enter' && (e.target as HTMLElement).closest('button')) return;
    const mod = e.ctrlKey || e.metaKey;
    const one = selectedEntries.length === 1 ? selectedEntries[0] : null;
    let handled = true;
    if (mod && e.key.toLowerCase() === 'a') selected = new Set(view.map((f) => f.path));
    else if (e.key === 'ArrowDown') moveCursor(1, e.shiftKey);
    else if (e.key === 'ArrowUp' && (e.altKey || (IS_MAC && e.metaKey))) onup();
    else if (e.key === 'ArrowUp') moveCursor(-1, e.shiftKey);
    else if (e.key === 'Home') moveCursor(-view.length, e.shiftKey);
    else if (e.key === 'End') moveCursor(view.length, e.shiftKey);
    else if (e.key === 'Enter' && one) {
      if (!e.repeat) onopen(one); // 누르고 있으면 같은 파일을 여러 번 받는다
    }
    else if (e.key === 'F2' && one) onrename(one);
    else if (e.key === 'F5') onrefresh();
    else if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
      if (!e.repeat) menuByKey();
    }
    // 삭제: Delete 키, Mac은 ⌘+delete(Finder와 같음). Mac 키보드의 delete 키만 누르면 상위 폴더
    else if (e.key === 'Delete' || (mod && e.key === 'Backspace')) {
      if (ondelete && selectedEntries.length) ondelete(selectedEntries);
    } else if (e.key === 'Backspace' && !mod) onup();
    else handled = false;
    if (handled) e.preventDefault();
  }

  function rowMenu(e: MouseEvent, f: T) {
    if (!selected.has(f.path)) pickOne(f);
    onmenu(e, f, selectedEntries);
  }
</script>

{#snippet header(key: SortKey, label: string, cls = '')}
  <button class="hcell {cls}" class:on={sortKey === key} onclick={() => sortBy(key)}>
    {label}
    {#if sortKey === key}<i class="ti {sortAsc ? 'ti-chevron-up' : 'ti-chevron-down'}"></i>{/if}
  </button>
{/snippet}

<div
  class="list"
  class:perm={showPerm}
  class:compact
  class:drop-on={dropActive}
  role="grid"
  tabindex="0"
  bind:this={listEl}
  oncontextmenu={onbgmenu}
  onkeydown={onListKey}
>
  <div class="row head" role="row">
    {@render header('name', t('sftp.name'))}
    {@render header('size', t('sftp.size'), 'r')}
    {@render header('modified', t('sftp.modified'))}
    {#if showPerm}{@render header('permissions', t('sftp.perm'))}{/if}
  </div>
  <!-- 줄에는 tabindex를 두지 않는다. 누른 줄이 포커스를 가지면 폴더를 열거나 지워 그 줄이 없어질 때 포커스도 사라져 화살표·Enter·Delete가 듣지 않는다 -->
  {#if showUp}
    <!-- svelte-ignore a11y_interactive_supports_focus -->
    <div class="row" role="row" ondblclick={onup}>
      <span class="nm"><i class="ti ti-arrow-back-up"></i>..</span><span></span><span></span>{#if showPerm}<span></span>{/if}
    </div>
  {/if}
  <!-- 경로를 열쇠로 쓰지 않는다. UTF-8이 아닌 이름은 깨진 글자로 와서 서로 같아질 수 있는데, 경로가 겹치면 Svelte가 오류를 내고 앞 폴더의 목록이 그대로 남는다 -->
  {#each view as f}
    <!-- 키보드 조작(Enter/F2/Delete 등)은 목록 전체에서 선택 기준으로 처리한다. 행마다 받으면 포커스된 행과 선택이 어긋난다 -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
    <div
      class="row"
      class:sel={selected.has(f.path)}
      class:hidden-file={isHidden(f)}
      role="row"
      data-path={f.path}
      onpointerdown={(e) => onpress?.(e, f)}
      onclick={(e) => clickRow(e, f)}
      ondblclick={() => onopen(f)}
      oncontextmenu={(e) => rowMenu(e, f)}
    >
      <span class="nm" title={f.name}><i class="ti {f.is_dir ? 'ti-folder dir' : 'ti-file'}"></i>{f.name}</span>
      <span class="r mono">{f.is_dir ? '' : formatSize(f.size)}</span>
      <span class="mono dim">{f.modified}</span>
      {#if showPerm}<span class="mono dim">{f.permissions ?? ''}</span>{/if}
    </div>
  {/each}
  {#if showEmpty && view.length === 0}
    <p class="empty">{t('sftp.empty')}</p>
  {/if}
</div>

<style>
  .list {
    flex: 1;
    overflow: auto;
    outline: none;
    min-height: 0;
    scroll-padding-top: 28px; /* 고정된 머리글(.head)의 높이. 없으면 ↑로 올라간 줄이 머리글에 가린다 */
    /* 끌기 중에 글자가 선택되지 않게 */
    user-select: none;
    -webkit-user-select: none;
  }
  .list:focus-visible {
    box-shadow: inset 0 0 0 1px var(--accent-soft);
  }
  .list.drop-on {
    box-shadow: inset 0 0 0 2px var(--accent);
    background: color-mix(in srgb, var(--accent-soft) 40%, transparent);
  }
  .row {
    display: grid;
    grid-template-columns: minmax(160px, 1fr) 80px 130px;
    gap: 12px;
    align-items: center;
    height: 28px;
    padding: 0 14px;
    cursor: default;
  }
  .perm .row {
    grid-template-columns: minmax(200px, 1fr) 90px 150px 100px;
  }
  .compact .row {
    grid-template-columns: minmax(120px, 1fr) 72px 122px;
    gap: 10px;
    padding: 0 10px;
  }
  .compact.perm .row {
    grid-template-columns: minmax(120px, 1fr) 72px 122px 88px;
  }
  .row:not(.head):hover {
    background: var(--bg-hover);
  }
  .row.sel {
    background: var(--accent-soft);
  }
  .row.hidden-file .nm {
    opacity: 0.6;
  }
  .head {
    position: sticky;
    top: 0;
    background: var(--bg-bar);
    border-bottom: 1px solid var(--border);
    z-index: 1;
  }
  .hcell {
    display: flex;
    align-items: center;
    gap: 4px;
    color: var(--text-mute);
    font-size: 11.5px;
    text-align: left;
    white-space: nowrap;
  }
  .hcell.r {
    justify-content: flex-end;
  }
  .hcell.on,
  .hcell:hover {
    color: var(--text-strong);
  }
  .nm {
    display: flex;
    align-items: center;
    gap: 8px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    color: var(--text-strong);
  }
  .nm i {
    font-size: 16px;
    color: var(--text-dim);
  }
  .nm i.dir {
    color: var(--warn);
  }
  .r {
    text-align: right;
  }
  .mono {
    font-family: var(--font-mono);
    font-size: 11.5px;
    white-space: nowrap;
  }
  .dim {
    color: var(--text-dim);
  }
  .empty {
    text-align: center;
    color: var(--text-mute);
    margin-top: 40px;
  }
</style>
