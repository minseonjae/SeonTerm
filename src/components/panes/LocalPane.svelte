<script lang="ts">
  // SFTP 탭 왼쪽 "내 PC" 칸: 로컬 폴더 탐색, 새 폴더, 이름 바꾸기, 서버로 올리기
  // 로컬 경로는 Rust(local_fs.rs)가 만든 전체 경로를 그대로 쓴다 (Windows 역슬래시·드라이브 문자 대응)
  // 삭제는 휴지통 없이 지워져 위험하므로 일부러 넣지 않았다
  import { onMount } from 'svelte';
  import { app, type MenuItem } from '../../lib/state.svelte';
  import { t } from '../../lib/i18n';
  import * as api from '../../lib/api';
  import type { LocalEntry } from '../../lib/types';
  import FileList from './FileList.svelte';
  import PaneBar from './PaneBar.svelte';

  let {
    canSend,
    dropActive = false,
    onsend,
    onpress,
  }: {
    /** 서버로 올릴 수 있는 상태 (연결됨) */
    canSend: boolean;
    /** 서버 칸에서 끌어 온 항목을 놓을 수 있게 강조 */
    dropActive?: boolean;
    /** 고른 로컬 경로들을 서버의 현재 폴더로 올리기 */
    onsend: (paths: string[]) => void;
    /** 행을 누름: 끌기를 시작하면 부모가 pick()으로 끌 항목 수를 받는다 */
    onpress: (e: PointerEvent, pick: () => number) => void;
  } = $props();

  let path = $state('');
  let pathInput = $state('');
  let parentPath = $state<string | null>(null);
  let files = $state.raw<LocalEntry[]>([]); // 통째로만 바꾼다
  let selected = $state<Set<string>>(new Set());
  let showHidden = $state(false);
  let loading = $state(false);
  let roots = $state<string[]>([]);
  let fileList: FileList<LocalEntry>;

  const visibleFiles = $derived(showHidden ? files : files.filter((f) => !f.hidden));
  const selectedEntries = $derived(visibleFiles.filter((f) => selected.has(f.path)));
  /** Windows처럼 루트가 여러 개(드라이브)일 때만 드라이브 선택을 보여 준다 */
  const multiRoot = $derived(roots.length > 0 && roots[0] !== '/');
  const currentRoot = $derived(roots.find((r) => path.toUpperCase().startsWith(r.toUpperCase())) ?? '');

  // 목록 요청 순번: 늦게 도착한 예전 응답이 나중 요청의 결과를 덮어쓰지 않게 한다
  let loadSeq = 0;
  /** 보고 있거나 여는 중인 폴더 (까닭은 SftpPane과 같다) */
  let going = '';
  async function load(p: string): Promise<boolean> {
    // Windows에서 "C:"만 입력하면 드라이브 루트 "C:\\"로 바꾼다.
    // 그대로 두면 받기 대상이 "C:이름"(드라이브 기준 상대 경로)이 되어 엉뚱한 폴더에 저장된다
    if (/^[A-Za-z]:$/.test(p)) p += '\\';
    const seq = ++loadSeq;
    going = p;
    loading = true;
    try {
      const [list, par] = await Promise.all([api.localListDir(p), api.localParent(p)]);
      if (seq !== loadSeq) return false;
      const same = p === path;
      files = list;
      path = p;
      pathInput = p;
      parentPath = par;
      if (same) {
        // 같은 폴더를 새로 고칠 때는 아직 있는 항목의 선택을 유지한다
        const still = new Set(list.map((f) => f.path));
        selected = new Set([...selected].filter((x) => still.has(x)));
      } else selected = new Set();
      return true;
    } catch (e) {
      if (seq !== loadSeq) return false;
      app.toast(String(e), 'error');
      pathInput = going = path;
      return false;
    } finally {
      if (seq === loadSeq) loading = false;
    }
  }

  /** 지금 폴더 다시 읽기 (받기가 끝난 뒤 부모가 부름) */
  export function reload() {
    if (going) load(going);
  }
  /** 지금 보고 있는 로컬 폴더 (받기 대상) */
  export function currentPath(): string {
    return path;
  }
  /** 고른 항목의 전체 경로 */
  export function selectedPaths(): string[] {
    return selectedEntries.map((f) => f.path);
  }

  async function goHome() {
    try {
      await load(await api.localHome());
    } catch (e) {
      app.toast(String(e), 'error');
    }
  }

  function up() {
    if (parentPath) load(parentPath);
  }

  function open(f: LocalEntry) {
    // 파일을 두 번 눌러도 아무것도 하지 않는다 (올리기는 버튼·메뉴·끌기로만)
    if (f.is_dir) load(f.path);
  }

  function send(items: LocalEntry[]) {
    if (canSend) onsend(items.map((f) => f.path));
  }

  async function mkdir() {
    if (!path) return;
    const name = await app.prompt(t('sftp.folderName'), '');
    if (!name?.trim()) return;
    try {
      await api.localMkdir(path, name.trim());
      await load(going);
    } catch (e) {
      app.toast(String(e), 'error');
    }
  }

  async function rename(f: LocalEntry) {
    const name = await app.prompt(t('sftp.newName'), f.name);
    if (!name?.trim() || name === f.name) return;
    try {
      await api.localRename(f.path, name.trim());
      await load(going);
    } catch (e) {
      app.toast(String(e), 'error');
    }
  }

  function fileMenu(e: MouseEvent, f: LocalEntry, items: LocalEntry[]) {
    const many = items.length > 1;
    const menu: MenuItem[] = [];
    if (!many && f.is_dir) menu.push({ label: t('sftp.open'), icon: 'ti-folder-open', action: () => load(f.path) });
    if (canSend)
      menu.push({ label: many ? t('sftp.toRemoteN', { n: items.length }) : t('sftp.toRemote'), icon: 'ti-upload', action: () => send(items) });
    if (!many) {
      if (menu.length) menu.push({ divider: true });
      menu.push({ label: t('menu.rename'), icon: 'ti-edit', action: () => rename(f) });
    }
    if (menu.length) app.openMenu(e, menu);
    else bgMenu(e); // 연결되지 않았을 때 여러 개를 골랐으면 넣을 것이 없다
  }

  function bgMenu(e: MouseEvent) {
    app.openMenu(e, [
      { label: t('sftp.newFolder'), icon: 'ti-folder-plus', action: mkdir },
      { divider: true },
      { label: showHidden ? t('sftp.hideHidden') : t('sftp.showHidden'), icon: showHidden ? 'ti-eye-off' : 'ti-eye', action: () => (showHidden = !showHidden) },
      { label: t('sftp.refresh'), icon: 'ti-refresh', action: () => load(path) },
    ]);
  }

  /** 끌기 시작: 누른 행이 선택에 없으면 그 행만 고른다 */
  function press(e: PointerEvent, f: LocalEntry) {
    onpress(e, () => {
      if (!selected.has(f.path)) fileList.pickOne(f);
      return selectedEntries.length;
    });
  }

  onMount(() => {
    api
      .localRoots()
      .then((r) => (roots = r))
      .catch(() => {});
    goHome();
  });
</script>

<div class="pane">
  <PaneBar bind:pathInput bind:showHidden {loading} ongo={(p) => p && load(p)}>
    {#snippet lead()}
      <span class="title"><i class="ti ti-device-desktop"></i>{t('sftp.localPane')}</span>
      {#if multiRoot}
        <select class="drive" title={t('sftp.drive')} value={currentRoot} onchange={async (e) => {
            const sel = e.currentTarget;
            // 드라이브를 읽지 못하면 선택 상자를 지금 드라이브로 되돌린다
            if (!(await load(sel.value))) sel.value = currentRoot;
          }}>
          {#if !currentRoot}<option value="" disabled></option>{/if}
          {#each roots as r}<option value={r}>{r.replace(/\\$/, '')}</option>{/each}
        </select>
      {/if}
      <button class="icon-btn" title={t('sftp.up')} onclick={up} disabled={!parentPath}><i class="ti ti-arrow-up"></i></button>
      <button class="icon-btn" title={t('sftp.home')} onclick={goHome}><i class="ti ti-home"></i></button>
      <button class="icon-btn" title={t('sftp.refresh')} onclick={() => load(path)} disabled={!path}><i class="ti ti-refresh"></i></button>
    {/snippet}
    {#snippet tail()}
      <button class="icon-btn" title={t('sftp.newFolder')} onclick={mkdir} disabled={!path}><i class="ti ti-folder-plus"></i></button>
      <button class="btn small" disabled={!canSend || !selectedEntries.length} title={t('sftp.toRemote')} onclick={() => send(selectedEntries)}>
        {t('sftp.sendRight')}{selectedEntries.length > 1 ? ` (${selectedEntries.length})` : ''}<i class="ti ti-arrow-right"></i>
      </button>
    {/snippet}
  </PaneBar>

  <FileList
    bind:this={fileList}
    entries={visibleFiles}
    bind:selected
    folder={path}
    showUp={!!parentPath}
    compact
    showEmpty={!loading && !!path}
    {dropActive}
    onopen={open}
    onup={up}
    onrefresh={() => load(path)}
    onrename={rename}
    onmenu={fileMenu}
    onbgmenu={bgMenu}
    onpress={press}
  />
</div>

<style>
  .pane {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .drive {
    height: 28px;
    padding: 0 4px;
    font-size: 12px;
  }
</style>
