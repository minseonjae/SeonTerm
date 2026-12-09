<script lang="ts">
  import { onMount } from 'svelte';
  import { open, save } from '@tauri-apps/plugin-dialog';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { app, type MenuItem } from '../../lib/state.svelte';
  import { t } from '../../lib/i18n';
  import * as api from '../../lib/api';
  import type { FileEntry, Tab } from '../../lib/types';
  import ConnOverlay from './ConnOverlay.svelte';
  import CredentialsForm from './CredentialsForm.svelte';
  import ChmodDialog from './ChmodDialog.svelte';

  let { tab, visible }: { tab: Tab; visible: boolean } = $props();
  // svelte-ignore state_referenced_locally
  const id = tab.id; // 탭 id는 바뀌지 않음

  // ── 상태 ─────────────────────────────────────────────
  let path = $state('/');
  let pathInput = $state('/');
  let files = $state<FileEntry[]>([]);
  let loading = $state(false);
  let selected = $state<Set<string>>(new Set());
  let anchor: string | null = null; // Shift 범위 선택 기준
  let dragging = $state(false);
  let showHidden = $state(false);
  let sortKey = $state<'name' | 'size' | 'modified' | 'permissions'>('name');
  let sortAsc = $state(true);
  let chmodTarget = $state<FileEntry | null>(null);

  interface Transfer {
    id: string;
    label: string;
    upload: boolean;
    name: string;
    done: number;
    total: number;
    files_done: number;
    files_total: number;
    status: 'running' | 'done' | 'failed' | 'cancelled';
    error?: string;
  }
  let transfers = $state<Transfer[]>([]);
  let showTransfers = $state(true);
  const running = $derived(transfers.filter((x) => x.status === 'running').length);

  // 저장된 사용자/비밀번호가 없으면 접속 전에 입력받는다
  // svelte-ignore state_referenced_locally
  // (키 파일로 접속하는 세션은 비밀번호가 없어도 바로 접속)
  let creds = $state<{ user: string; pw: string } | null>(
    tab.session?.username && (tab.session?.password || tab.session?.key_path)
      ? { user: tab.session.username, pw: tab.session.password ?? '' }
      : null,
  );

  const join = (dir: string, name: string) => (dir.endsWith('/') ? dir + name : `${dir}/${name}`);
  const parent = (p: string) => {
    const parts = p.split('/').filter(Boolean);
    parts.pop();
    return '/' + parts.join('/');
  };

  // ── 목록 정렬·필터 ───────────────────────────────────
  const view = $derived.by(() => {
    const list = showHidden ? files : files.filter((f) => !f.name.startsWith('.'));
    const dir = sortAsc ? 1 : -1;
    return [...list].sort((a, b) => {
      if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1; // 폴더 먼저
      let c = 0;
      if (sortKey === 'size') c = a.size - b.size;
      else if (sortKey === 'modified') c = a.modified.localeCompare(b.modified);
      else if (sortKey === 'permissions') c = a.permissions.localeCompare(b.permissions);
      else c = a.name.toLowerCase().localeCompare(b.name.toLowerCase());
      return c * dir || a.name.localeCompare(b.name);
    });
  });
  const selectedEntries = $derived(view.filter((f) => selected.has(f.path)));

  function sortBy(k: typeof sortKey) {
    if (sortKey === k) sortAsc = !sortAsc;
    else {
      sortKey = k;
      sortAsc = true;
    }
  }

  function size(n: number): string {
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

  const pct = (x: Transfer) => (x.total ? Math.min(100, Math.round((x.done / x.total) * 100)) : x.status === 'done' ? 100 : 0);

  // ── 연결 ─────────────────────────────────────────────
  async function connect() {
    const s = tab.session!;
    if (!creds) return;
    app.setStatus(id, 'connecting');
    try {
      const home = await api.connectSftp(id, api.connectOpts(s, creds.user, creds.pw));
      // 접속하는 사이에 탭이 닫혔으면 방금 맺은 연결을 끊는다
      if (disposed) {
        api.disconnectSftp(id).catch(() => {});
        return;
      }
      app.setStatus(id, 'connected');
      await load(home || '/');
    } catch (e) {
      if (disposed) return;
      // 처음 보는 서버 / 키가 바뀐 서버 → 지문 확인 후 승인하면 다시 접속
      if (api.parseHostKeyError(e)) {
        app.setStatus(id, 'error', t('hostkey.waiting'));
        if ((await app.confirmHostKey(e)) && !disposed) return connect();
        if (disposed) return;
        app.setStatus(id, 'error', t('hostkey.rejected'));
        return;
      }
      app.setStatus(id, 'error', String(e));
      if (/auth/i.test(String(e)) && !tab.session?.password) creds = null;
    }
  }

  function submitCreds(user: string, pw: string) {
    creds = { user, pw };
    connect();
  }

  /** 연결이 끊긴 오류면 상태를 바꿔 다시 연결 버튼을 보여주고 true */
  function handleLost(e: unknown): boolean {
    if (!api.isSftpLost(e)) return false;
    app.setStatus(id, 'error', String(e).replace(/SFTP_DISCONNECTED:\s*/, ''));
    return true;
  }

  function fail(e: unknown) {
    if (!handleLost(e)) app.toast(String(e), 'error');
  }

  async function load(p: string) {
    loading = true;
    try {
      files = await api.sftpListDir(id, p);
      path = p;
      pathInput = p;
      selected = new Set();
      anchor = null;
    } catch (e) {
      fail(e);
      pathInput = path;
    } finally {
      loading = false;
    }
  }

  // ── 선택 (클릭 / Ctrl / Shift) ───────────────────────
  function clickRow(e: MouseEvent, f: FileEntry) {
    const next = new Set(e.ctrlKey || e.metaKey ? selected : []);
    if (e.shiftKey && anchor) {
      const a = view.findIndex((x) => x.path === anchor);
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
  }

  // ── 전송 ─────────────────────────────────────────────
  function newTransfer(label: string, upload: boolean): Transfer {
    const x: Transfer = {
      id: `xfer-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      label,
      upload,
      name: '',
      done: 0,
      total: 0,
      files_done: 0,
      files_total: 0,
      status: 'running',
    };
    transfers.unshift(x);
    showTransfers = true;
    return transfers[0];
  }

  async function runTransfer(x: Transfer, job: () => Promise<api.TransferResult>, reloadAfter: boolean) {
    try {
      const r = await job();
      x.status = 'done';
      x.files_done = r.files;
      app.toast(t(x.upload ? 'sftp.uploaded' : 'sftp.downloaded', { n: r.files, name: x.label }), 'success');
    } catch (e) {
      if (api.isCancelled(e)) x.status = 'cancelled';
      else {
        x.status = 'failed';
        x.error = String(e);
        fail(e);
      }
    }
    if (reloadAfter) await load(path);
  }

  async function upload(localPaths: string[]) {
    if (!localPaths.length) return;
    const label = localPaths.length === 1 ? localPaths[0].split(/[\\/]/).pop()! : t('sftp.nItems', { n: localPaths.length });
    const x = newTransfer(label, true);
    const dir = path;
    await runTransfer(x, () => api.sftpUpload(id, x.id, localPaths, dir), true);
  }

  async function pickUpload(folder: boolean) {
    const sel = await open({ multiple: !folder, directory: folder });
    if (sel) await upload(Array.isArray(sel) ? sel : [sel]);
  }

  async function download(items: FileEntry[]) {
    if (!items.length) return;
    let localDir: string | undefined;
    let localFile: string | undefined;
    if (items.length === 1 && !items[0].is_dir) {
      localFile = (await save({ defaultPath: items[0].name })) ?? undefined;
      if (!localFile) return;
    } else {
      const d = await open({ directory: true, multiple: false });
      if (typeof d !== 'string') return;
      localDir = d;
    }
    const label = items.length === 1 ? items[0].name : t('sftp.nItems', { n: items.length });
    const x = newTransfer(label, false);
    await runTransfer(
      x,
      () => api.sftpDownload({ sessionId: id, transferId: x.id, items: items.map((f) => ({ path: f.path, is_dir: f.is_dir })), localDir, localFile }),
      false,
    );
  }

  function cancel(x: Transfer) {
    api.sftpCancel(x.id).catch(() => {});
  }

  function clearFinished() {
    transfers = transfers.filter((x) => x.status === 'running');
  }

  // ── 파일 작업 ─────────────────────────────────────────
  async function mkdir() {
    const name = await app.prompt(t('sftp.folderName'), '');
    if (!name?.trim()) return;
    try {
      await api.sftpMkdir(id, join(path, name.trim()));
      await load(path);
    } catch (e) {
      fail(e);
    }
  }

  async function rename(f: FileEntry) {
    const name = await app.prompt(t('sftp.newName'), f.name);
    if (!name?.trim() || name === f.name) return;
    try {
      await api.sftpRename(id, f.path, join(parent(f.path), name.trim()));
      await load(path);
    } catch (e) {
      fail(e);
    }
  }

  async function remove(items: FileEntry[]) {
    if (!items.length) return;
    const label = items.length === 1 ? items[0].name : t('sftp.nItems', { n: items.length });
    const hasDir = items.some((f) => f.is_dir);
    if (!(await app.confirm(t(hasDir ? 'sftp.confirmDeleteDir' : 'sftp.confirmDelete', { name: label }), true))) return;
    for (const f of items) {
      try {
        await api.sftpDelete(id, f.path, f.is_dir);
      } catch (e) {
        fail(e);
        break;
      }
    }
    await load(path);
  }

  async function chmod(mode: number) {
    const f = chmodTarget;
    chmodTarget = null;
    if (!f) return;
    try {
      await api.sftpChmod(id, f.path, mode);
      await load(path);
    } catch (e) {
      fail(e);
    }
  }

  function openEntry(f: FileEntry) {
    if (f.is_dir) load(f.path);
    else download([f]);
  }

  function fileMenu(e: MouseEvent, f: FileEntry) {
    if (!selected.has(f.path)) selected = new Set([f.path]);
    const items = selectedEntries.length ? selectedEntries : [f];
    const many = items.length > 1;
    const menu: MenuItem[] = [];
    if (!many && f.is_dir) menu.push({ label: t('sftp.open'), icon: 'ti-folder-open', action: () => load(f.path) });
    menu.push({ label: many ? t('sftp.downloadN', { n: items.length }) : t('sftp.download'), icon: 'ti-download', action: () => download(items) });
    menu.push({ divider: true });
    if (!many) {
      menu.push({ label: t('menu.rename'), icon: 'ti-edit', action: () => rename(f) });
      // 링크의 권한(lrwxrwxrwx)은 의미가 없고, 바꾸면 링크 대상에 적용되므로 메뉴를 숨긴다
      if (!f.permissions.startsWith('l')) menu.push({ label: t('sftp.chmod'), icon: 'ti-lock-cog', action: () => (chmodTarget = f) });
    }
    menu.push({ label: many ? t('sftp.deleteN', { n: items.length }) : t('menu.delete'), icon: 'ti-trash', danger: true, action: () => remove(items) });
    app.openMenu(e, menu);
  }

  function bgMenu(e: MouseEvent) {
    app.openMenu(e, [
      { label: t('sftp.newFolder'), icon: 'ti-folder-plus', action: mkdir },
      { label: t('sftp.upload'), icon: 'ti-upload', action: () => pickUpload(false) },
      { label: t('sftp.uploadFolder'), icon: 'ti-folder-up', action: () => pickUpload(true) },
      { divider: true },
      { label: showHidden ? t('sftp.hideHidden') : t('sftp.showHidden'), icon: showHidden ? 'ti-eye-off' : 'ti-eye', action: () => (showHidden = !showHidden) },
      { label: t('sftp.refresh'), icon: 'ti-refresh', action: () => load(path) },
    ]);
  }

  function onListKey(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a') {
      e.preventDefault();
      selected = new Set(view.map((f) => f.path));
    } else if (e.key === 'Delete' && selectedEntries.length) {
      remove(selectedEntries);
    } else if (e.key === 'Backspace') {
      load(parent(path));
    }
  }

  let disposed = false;

  onMount(() => {
    connect();
    let unlisten: (() => void) | undefined;
    let unlistenProgress: (() => void) | undefined;
    api
      .onSftpProgress((p) => {
        if (p.session_id !== id) return;
        const x = transfers.find((x) => x.id === p.transfer_id);
        if (!x) return;
        x.name = p.name;
        x.done = p.done;
        x.total = p.total;
        x.files_done = p.files_done;
        x.files_total = p.files_total;
      })
      // 리스너 등록을 기다리는 사이에 탭이 닫혔으면 바로 해제
      .then((u) => (disposed ? u() : (unlistenProgress = u)));
    // OS 탐색기에서 끌어다 놓기 → 업로드 (파일·폴더 모두, 이 탭이 보일 때만)
    getCurrentWebview()
      .onDragDropEvent((ev) => {
        if (!visible || app.activeId !== id || tab.status !== 'connected') return;
        const p = ev.payload;
        if (p.type === 'over' || p.type === 'enter') dragging = true;
        else if (p.type === 'leave') dragging = false;
        else if (p.type === 'drop') {
          dragging = false;
          if (p.paths?.length) upload(p.paths);
        }
      })
      .then((u) => (disposed ? u() : (unlisten = u)));
    return () => {
      disposed = true;
      unlisten?.();
      unlistenProgress?.();
      for (const x of transfers) if (x.status === 'running') api.sftpCancel(x.id).catch(() => {});
      api.disconnectSftp(id).catch(() => {});
    };
  });
</script>

{#snippet header(key: 'name' | 'size' | 'modified' | 'permissions', label: string, cls = '')}
  <button class="hcell {cls}" class:on={sortKey === key} onclick={() => sortBy(key)}>
    {label}
    {#if sortKey === key}<i class="ti {sortAsc ? 'ti-chevron-up' : 'ti-chevron-down'}"></i>{/if}
  </button>
{/snippet}

<div class="sftp">
  <div class="bar">
    <button class="icon-btn" title={t('sftp.up')} onclick={() => load(parent(path))} disabled={path === '/'}><i class="ti ti-arrow-up"></i></button>
    <button class="icon-btn" title={t('sftp.refresh')} onclick={() => load(path)}><i class="ti ti-refresh"></i></button>
    <div class="path">
      <i class="ti ti-folder"></i>
      <input bind:value={pathInput} spellcheck="false" onkeydown={(e) => e.key === 'Enter' && load(pathInput.trim() || '/')} />
    </div>
    <button class="icon-btn" class:on={showHidden} title={showHidden ? t('sftp.hideHidden') : t('sftp.showHidden')} onclick={() => (showHidden = !showHidden)}>
      <i class="ti {showHidden ? 'ti-eye' : 'ti-eye-off'}"></i>
    </button>
    <button class="btn small" onclick={mkdir}><i class="ti ti-folder-plus"></i>{t('sftp.newFolder')}</button>
    <button class="btn small" onclick={() => pickUpload(false)}><i class="ti ti-upload"></i>{t('sftp.upload')}</button>
    <button class="btn small" onclick={() => pickUpload(true)}><i class="ti ti-folder-up"></i>{t('sftp.uploadFolder')}</button>
    <button class="btn small" disabled={!selectedEntries.length} onclick={() => download(selectedEntries)}>
      <i class="ti ti-download"></i>{t('sftp.download')}{selectedEntries.length > 1 ? ` (${selectedEntries.length})` : ''}
    </button>
  </div>

  <div class="list" role="grid" tabindex="0" oncontextmenu={bgMenu} onkeydown={onListKey}>
    <div class="row head" role="row">
      {@render header('name', t('sftp.name'))}
      {@render header('size', t('sftp.size'), 'r')}
      {@render header('modified', t('sftp.modified'))}
      {@render header('permissions', t('sftp.perm'))}
    </div>
    {#if path !== '/'}
      <div class="row" role="row" tabindex="-1" ondblclick={() => load(parent(path))}>
        <span class="nm"><i class="ti ti-arrow-back-up"></i>..</span><span></span><span></span><span></span>
      </div>
    {/if}
    {#each view as f (f.path)}
      <div
        class="row"
        class:sel={selected.has(f.path)}
        class:hidden-file={f.name.startsWith('.')}
        role="row"
        tabindex="-1"
        onclick={(e) => clickRow(e, f)}
        onkeydown={(e) => e.key === 'Enter' && openEntry(f)}
        ondblclick={() => openEntry(f)}
        oncontextmenu={(e) => fileMenu(e, f)}
      >
        <span class="nm"><i class="ti {f.is_dir ? 'ti-folder dir' : 'ti-file'}"></i>{f.name}</span>
        <span class="r mono">{f.is_dir ? '' : size(f.size)}</span>
        <span class="mono dim">{f.modified}</span>
        <span class="mono dim">{f.permissions}</span>
      </div>
    {/each}
    {#if !loading && view.length === 0 && tab.status === 'connected'}
      <p class="empty">{t('sftp.empty')}</p>
    {/if}
  </div>

  {#if transfers.length}
    <div class="xfers" class:collapsed={!showTransfers}>
      <div class="xhead">
        <button class="xtoggle" onclick={() => (showTransfers = !showTransfers)}>
          <i class="ti {showTransfers ? 'ti-chevron-down' : 'ti-chevron-up'}"></i>
          {t('sftp.transfers')}
          {#if running}<span class="badge">{running}</span>{/if}
        </button>
        <span class="grow"></span>
        <button class="link" onclick={clearFinished}>{t('sftp.clearDone')}</button>
      </div>
      {#if showTransfers}
        <div class="xlist">
          {#each transfers as x (x.id)}
            <div class="xrow {x.status}">
              <i class="ti {x.upload ? 'ti-upload' : 'ti-download'}"></i>
              <span class="xname" title={x.error ?? x.name}>
                {x.label}
                {#if x.status === 'running' && x.name && x.name !== x.label}<small>· {x.name}</small>{/if}
              </span>
              <span class="bar"><span class="fill" style:width="{pct(x)}%"></span></span>
              <span class="mono xinfo">
                {#if x.status === 'running'}
                  {pct(x)}% · {size(x.done)}{x.total ? ' / ' + size(x.total) : ''}{x.files_total > 1 ? ` · ${x.files_done}/${x.files_total}` : ''}
                {:else}
                  {t(`sftp.st_${x.status}`)}
                {/if}
              </span>
              {#if x.status === 'running'}
                <button class="icon-btn" title={t('dlg.cancel')} onclick={() => cancel(x)}><i class="ti ti-x"></i></button>
              {:else}
                <span class="icon-pad"></span>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  {#if loading}
    <div class="busy"><div class="spinner small"></div></div>
  {/if}
  {#if dragging}
    <div class="drop"><i class="ti ti-upload"></i>{t('sftp.drop')}<code>{path}</code></div>
  {/if}
  {#if !creds && tab.session}
    <CredentialsForm session={tab.session} onsubmit={submitCreds} />
  {:else}
    <ConnOverlay {tab} onretry={connect} />
  {/if}
  {#if chmodTarget}
    <ChmodDialog name={chmodTarget.name} permissions={chmodTarget.permissions} onclose={() => (chmodTarget = null)} onapply={chmod} />
  {/if}
</div>

<style>
  .sftp {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
    background: var(--bg-app);
    position: relative;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 8px;
    border-bottom: 1px solid var(--border);
    flex-wrap: wrap;
  }
  .path {
    flex: 1;
    min-width: 160px;
    display: flex;
    align-items: center;
    gap: 6px;
    background: var(--bg-input);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding-left: 8px;
    color: var(--warn);
    margin: 0 4px;
  }
  .path:focus-within {
    border-color: var(--accent);
  }
  .path input {
    flex: 1;
    border: none;
    background: none;
    font-family: var(--font-mono);
    font-size: 12px;
    padding: 6px 8px 6px 0;
  }
  .icon-btn.on {
    color: var(--accent);
  }
  .btn.small {
    height: 28px;
    padding: 0 10px;
    font-size: 12px;
  }
  .btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .list {
    flex: 1;
    overflow: auto;
    outline: none;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(200px, 1fr) 90px 150px 100px;
    gap: 12px;
    align-items: center;
    height: 28px;
    padding: 0 14px;
    cursor: default;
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
  }
  .dim {
    color: var(--text-dim);
  }
  .empty {
    text-align: center;
    color: var(--text-mute);
    margin-top: 40px;
  }
  /* 전송 목록 */
  .xfers {
    border-top: 1px solid var(--border);
    background: var(--bg-bar);
    flex: none;
  }
  .xhead {
    display: flex;
    align-items: center;
    padding: 4px 10px;
  }
  .xtoggle {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-dim);
    font-size: 12px;
  }
  .badge {
    background: var(--accent);
    color: #fff;
    border-radius: 8px;
    padding: 0 6px;
    font-size: 11px;
  }
  .grow {
    flex: 1;
  }
  .link {
    color: var(--text-mute);
    font-size: 11.5px;
  }
  .link:hover {
    color: var(--text-strong);
  }
  .xlist {
    max-height: 150px;
    overflow-y: auto;
    padding: 0 6px 6px;
  }
  .xrow {
    display: grid;
    grid-template-columns: 18px minmax(120px, 1fr) 140px 210px 26px;
    align-items: center;
    gap: 8px;
    height: 28px;
    padding: 0 4px;
    font-size: 12px;
  }
  .xrow i {
    color: var(--accent);
  }
  .xname {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-strong);
  }
  .xname small {
    color: var(--text-mute);
  }
  .xinfo {
    color: var(--text-dim);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .xrow .bar {
    height: 5px;
    border-radius: 3px;
    background: var(--bg-input);
    overflow: hidden;
    padding: 0;
    border: none;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.15s;
  }
  .xrow.done .fill {
    background: var(--ok);
  }
  .xrow.failed .fill,
  .xrow.cancelled .fill {
    background: var(--danger);
  }
  .xrow.failed .xinfo {
    color: var(--danger);
  }
  .icon-pad {
    width: 26px;
  }
  .busy {
    position: absolute;
    right: 12px;
    top: 52px;
    display: flex;
    align-items: center;
    padding: 6px;
    background: var(--bg-bar);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .spinner.small {
    width: 14px;
    height: 14px;
    border-width: 2px;
  }
  .drop {
    position: absolute;
    inset: 8px;
    border: 2px dashed var(--accent);
    border-radius: var(--radius-lg);
    background: color-mix(in srgb, var(--bg-app) 90%, transparent);
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    color: var(--text-strong);
    z-index: 4;
  }
  .drop i {
    font-size: 40px;
    color: var(--accent);
  }
  .drop code {
    font-family: var(--font-mono);
    color: var(--text-dim);
  }
</style>
