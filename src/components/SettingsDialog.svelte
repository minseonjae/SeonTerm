<script lang="ts">
  import { getVersion } from '@tauri-apps/api/app';
  import { open } from '@tauri-apps/plugin-dialog';
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { DEFAULT_LOG_FORMAT, DEFAULT_SETTINGS, FONT_MAX, FONT_MIN, type AppSettings } from '../lib/types';
  import Modal from './Modal.svelte';
  import * as api from '../lib/api';
  import { ACTION_IDS, DEFAULT_SHORTCUTS, IS_MAC, comboFromEvent, conflicts, effectiveShortcuts, shortcutLabel, type ActionId } from '../lib/shortcuts';

  let draft = $state<AppSettings>({ ...app.settings, shortcuts: { ...(app.settings.shortcuts ?? {}) } });
  let error = $state('');

  /** 왼쪽에서 고르는 분류 */
  const PAGES = [
    { id: 'general', icon: 'ti-adjustments-horizontal', label: 'set.general' },
    { id: 'terminal', icon: 'ti-terminal-2', label: 'set.terminal' },
    { id: 'files', icon: 'ti-folders', label: 'set.files' },
    { id: 'logs', icon: 'ti-file-text', label: 'set.logging' },
    { id: 'keys', icon: 'ti-keyboard', label: 'set.shortcuts' },
    { id: 'about', icon: 'ti-info-circle', label: 'set.about' },
  ] as const;
  let page = $state<(typeof PAGES)[number]['id']>('general');
  let version = $state('');
  getVersion().then((v) => (version = v)).catch(() => {});

  /** 분류 사이를 화살표 키로 옮긴다 */
  function onNavKey(e: KeyboardEvent & { currentTarget: HTMLElement }) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const i = PAGES.findIndex((x) => x.id === page);
    page = PAGES[(i + step + PAGES.length) % PAGES.length].id;
    e.currentTarget.querySelectorAll<HTMLElement>('button')[(i + step + PAGES.length) % PAGES.length].focus();
  }

  /** 칸에 적힌 폴더를 연다 (아직 저장하지 않았어도) */
  async function openLogs(kind: 'ssh' | 'sftp') {
    try {
      await api.openLogDirectory(kind, draft[`${kind}_log_directory`]);
    } catch (e) {
      error = `${t('log.failed')}: ${e}`;
    }
  }
  // 창을 연 채 단축키·Ctrl+휠로 글자 크기를 바꾸면 그 값을 따라간다 (저장할 때 예전 크기로 되돌아가지 않게)
  $effect(() => {
    draft.font_size = app.settings.font_size;
  });
  // 셸 목록이 아직 덜 찼으면(WSL 조회 지연) 다시 읽는다
  app.loadShells();

  // ── 단축키 ──
  const table = $derived(effectiveShortcuts(draft.shortcuts));
  const bad = $derived(conflicts(table));
  let recording = $state<ActionId | null>(null);

  function recordKey(e: KeyboardEvent, id: ActionId) {
    if (IS_MAC && e.metaKey && e.code === 'KeyQ') return; // ⌘Q는 앱을 끄는 키다. 단축키로 적으면 ⌘Q로 끌 수 없게 된다
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') {
      recording = null;
      (e.target as HTMLElement).blur();
      return;
    }
    const combo = comboFromEvent(e);
    if (!combo) return; // 수정키만 누른 상태
    // 수정키 없는 일반 글자는 터미널 입력과 겹치므로 받지 않는다
    if (!/^(Ctrl|Alt)\+/.test(combo) && !/^F\d+$/.test(combo.split('+').pop()!)) return;
    draft.shortcuts[id] = combo;
    recording = null;
    (e.target as HTMLElement).blur();
  }

  function resetShortcut(id: ActionId) {
    delete draft.shortcuts[id];
    draft.shortcuts = { ...draft.shortcuts };
  }

  const fonts = [
    { label: 'JetBrains Mono', value: "'JetBrains Mono', 'D2Coding', Consolas, monospace" },
    { label: 'D2Coding', value: "'D2Coding', 'JetBrains Mono', Consolas, monospace" },
    { label: 'Consolas', value: "Consolas, 'D2Coding', monospace" },
    { label: 'Cascadia Mono', value: "'Cascadia Mono', 'D2Coding', Consolas, monospace" },
    { label: 'Menlo (macOS)', value: "Menlo, 'D2Coding', monospace" },
    { label: 'SF Mono (macOS)', value: "'SF Mono', Menlo, 'D2Coding', monospace" },
  ];
  // 예전 버전에서 저장한 글꼴 값도 목록에 보이게
  if (!fonts.some((f) => f.value === draft.font_family)) {
    fonts.unshift({ label: draft.font_family.split(',')[0].replace(/'/g, ''), value: draft.font_family });
  }

  async function browse(key: 'ssh_log_directory' | 'sftp_log_directory') {
    const dir = await open({ directory: true, multiple: false });
    if (typeof dir === 'string') draft[key] = dir;
  }

  /** 0 이상의 정수 (비우거나 잘못 넣으면 기본값) */
  function scrollbackValue(v: unknown): number {
    const n = Math.floor(Number(v));
    if (!Number.isFinite(n) || n < 0 || String(v ?? '').trim() === '') return DEFAULT_SETTINGS.scrollback;
    return Math.min(n, 4294967295);
  }

  async function save() {
    // 같은 단축키가 두 동작에 걸려 있으면 저장하지 않는다 (한쪽이 영영 동작하지 않음)
    if (bad.size) {
      page = 'keys'; // 겹친 칸과 안내가 거기 보인다
      return;
    }
    try {
      await app.saveSettings({
        ...draft,
        font_size: Math.min(FONT_MAX, Math.max(FONT_MIN, Number(draft.font_size) || DEFAULT_SETTINGS.font_size)),
        scrollback: scrollbackValue(draft.scrollback),
        ssh_log_filename_format: draft.ssh_log_filename_format.trim() || DEFAULT_LOG_FORMAT,
        sftp_log_filename_format: draft.sftp_log_filename_format.trim() || DEFAULT_LOG_FORMAT,
        // 기본값과 같은 단축키는 저장하지 않는다 (나중에 기본값이 바뀌면 따라가도록)
        shortcuts: Object.fromEntries(
          Object.entries(draft.shortcuts).filter(([k, v]) => v && v !== DEFAULT_SHORTCUTS[k as ActionId]),
        ),
      });
      app.settingsOpen = false;
    } catch (e) {
      error = String(e);
    }
  }
</script>

{#snippet logSection(kind: 'ssh' | 'sftp')}
  {@const enableKey = kind === 'ssh' ? 'enable_ssh_log' : 'enable_sftp_log'}
  {@const dirKey = kind === 'ssh' ? 'ssh_log_directory' : 'sftp_log_directory'}
  {@const fmtKey = kind === 'ssh' ? 'ssh_log_filename_format' : 'sftp_log_filename_format'}
  <div class="log">
    <label class="check">
      <input type="checkbox" bind:checked={draft[enableKey]} />
      <span>{kind === 'ssh' ? t('set.sshLog') : t('set.sftpLog')}</span>
    </label>
    {#if draft[enableKey]}
      <div class="sub">
        <label>
          <span>{t('set.dir')}</span>
          <div class="inline">
            <input bind:value={draft[dirKey]} placeholder={t('set.dirDefault')} spellcheck="false" />
            <button class="btn" onclick={() => browse(dirKey)}><i class="ti ti-folder-search"></i>{t('set.browse')}</button>
          </div>
        </label>
        <label>
          <span>{t('set.format')}</span>
          <input bind:value={draft[fmtKey]} class="mono" spellcheck="false" />
          <small>{t('set.formatHelp')}</small>
        </label>
      </div>
    {/if}
  </div>
{/snippet}

<!-- 분류를 바꿔도 창 크기와 단추 자리가 그대로이게 높이를 정해 둔다 -->
<Modal title={t('set.title')} width={720} onclose={() => (app.settingsOpen = false)}>
  <div class="split">
    <div class="nav" role="tablist" aria-orientation="vertical" aria-label={t('set.title')} tabindex="-1" onkeydown={onNavKey}>
      {#each PAGES as p (p.id)}
        <button role="tab" aria-selected={page === p.id} class:on={page === p.id} tabindex={page === p.id ? 0 : -1} onclick={() => ((page = p.id), (error = ''))}>
          <i class="ti {p.icon}"></i>{t(p.label)}
        </button>
      {/each}
    </div>
    <div class="page" role="tabpanel">
      {#if page === 'general'}
        <label>
          <span>{t('set.language')}</span>
          <select bind:value={draft.language}>
            <option value="ko">한국어</option>
            <option value="en">English</option>
          </select>
        </label>
        <div class="themes" role="radiogroup" aria-label={t('set.theme')}>
          <span>{t('set.theme')}</span>
          <div class="seg">
            {#each [['dark', 'ti-moon'], ['light', 'ti-sun'], ['system', 'ti-device-desktop']] as const as [v, icon]}
              <button class:on={draft.theme === v} role="radio" aria-checked={draft.theme === v} onclick={() => (draft.theme = v)}>
                <i class="ti {icon}"></i>{t(`set.theme_${v}`)}
              </button>
            {/each}
          </div>
        </div>
        <div class="themes" role="radiogroup" aria-label={t('set.tabPos')}>
          <span>{t('set.tabPos')}</span>
          <div class="seg">
            {#each [['top', 'ti-layout-navbar'], ['left', 'ti-layout-sidebar'], ['right', 'ti-layout-sidebar-right']] as const as [v, icon]}
              <button class:on={draft.tab_position === v} role="radio" aria-checked={draft.tab_position === v} onclick={() => (draft.tab_position = v)}>
                <i class="ti {icon}"></i>{t(`set.tabPos_${v}`)}
              </button>
            {/each}
          </div>
        </div>
        <label class="check">
          <input type="checkbox" bind:checked={draft.restore_tabs} />
          <span>{t('set.restoreTabs')}</span>
        </label>
        <label class="check">
          <input type="checkbox" bind:checked={draft.confirm_close} />
          <span>{t('set.confirmClose')}</span>
        </label>
        <small class="indent">{t('set.confirmCloseHelp', { key: IS_MAC ? '⌘Q' : 'Alt+F4' })}</small>
      {:else if page === 'terminal'}
        <div class="row">
          <label class="grow">
            <span>{t('set.font')}</span>
            <select bind:value={draft.font_family}>
              {#each fonts as f}<option value={f.value}>{f.label}</option>{/each}
            </select>
          </label>
          <label class="size">
            <span>{t('set.fontSize')}</span>
            <input type="number" min={FONT_MIN} max={FONT_MAX} bind:value={draft.font_size} />
          </label>
        </div>
        <div class="preview" style:font-family={draft.font_family} style:font-size="{draft.font_size}px">
          user@server:~$ ls -al /var/log · 한글 0O1lI
        </div>
        <small>
          {t('set.zoomHelp', {
            mod: IS_MAC ? '⌘' : 'Ctrl',
            in: shortcutLabel('zoomIn', draft.shortcuts),
            out: shortcutLabel('zoomOut', draft.shortcuts),
            reset: shortcutLabel('zoomReset', draft.shortcuts),
          })}
        </small>
        <label>
          <span>{t('set.defaultShell')}</span>
          <select bind:value={draft.default_shell}>
            <option value="">{t('shell.auto')}</option>
            {#each app.shells as sh (sh.id)}<option value={sh.id}>{app.shellLabel(sh)}</option>{/each}
            <!-- 저장된 셸이 지금은 없으면(지운 WSL 배포판 등) 그대로 보이게 -->
            {#if draft.default_shell && !app.shells.some((sh) => sh.id === draft.default_shell)}
              <option value={draft.default_shell}>{draft.default_shell}</option>
            {/if}
          </select>
        </label>
        <small>{t('set.defaultShellHelp')}</small>
        <label class="scroll">
          <span>{t('set.scrollback')}</span>
          <input type="number" min="0" step="1000" bind:value={draft.scrollback} />
        </label>
        <small>{t('set.scrollbackHelp')}</small>
        <label class="check">
          <input type="checkbox" bind:checked={draft.highlight_keywords} />
          <span>{t('set.highlight')}</span>
        </label>
        <small class="indent">
          <b class="hl-red">ERROR</b> · <b class="hl-red">FAIL</b> · <b class="hl-yellow">WARN</b> · <b class="hl-green">OK</b> · <b class="hl-green">PASS</b>
        </small>
        {#if IS_MAC}
          <label class="check">
            <input type="checkbox" bind:checked={draft.mac_option_meta} />
            <span>{t('set.macOptionMeta')}</span>
          </label>
          <small class="indent">{t('set.macOptionMetaHelp')}</small>
        {/if}
      {:else if page === 'files'}
        <label class="check">
          <input type="checkbox" bind:checked={draft.sftp_local_pane} />
          <span>{t('set.sftpLocalPane')}</span>
        </label>
        <small class="indent">{t('set.sftpLocalPaneHelp')}</small>
      {:else if page === 'logs'}
        {@render logSection('ssh')}
        {@render logSection('sftp')}
        <div class="open">
          <button class="btn" onclick={() => openLogs('ssh')}><i class="ti ti-folder-open"></i>{t('log.open')}</button>
          <!-- 두 로그의 폴더가 다를 때만 따로 보인다 -->
          {#if draft.ssh_log_directory.trim() !== draft.sftp_log_directory.trim()}
            <button class="btn" onclick={() => openLogs('sftp')}><i class="ti ti-folder-open"></i>{t('log.openSftp')}</button>
          {/if}
        </div>
      {:else if page === 'keys'}
        <small>{t('set.shortcutsHelp')}</small>
        <!-- 목록이 길어 아래에 두면 보이지 않는다 -->
        {#if bad.size}<p class="error">{t('set.keyConflict')}</p>{/if}
        <div class="keys">
          {#each ACTION_IDS as id}
            <div class="krow" class:bad={bad.has(id)}>
              <span class="kname">{t(`sc.${id}`)}</span>
              <input
                class="kinput"
                readonly
                data-shortcut-input="1"
                value={recording === id ? t('set.pressKeys') : table[id]}
                onfocus={() => (recording = id)}
                onblur={() => recording === id && (recording = null)}
                onkeydown={(e) => recordKey(e, id)}
              />
              {#if draft.shortcuts[id]}
                <button class="icon-btn" title={t('set.resetKey')} onclick={() => resetShortcut(id)}><i class="ti ti-arrow-back-up"></i></button>
              {:else}
                <span class="kpad"></span>
              {/if}
            </div>
          {/each}
        </div>
      {:else if page === 'about'}
        <div class="about">
          <span>SeonTerm {version}</span>
          <button class="btn" onclick={() => api.openNotices().catch((e) => (error = String(e)))}>
            <i class="ti ti-license"></i>{t('set.licenses')}
          </button>
        </div>
      {/if}
      {#if error}<p class="error">{error}</p>{/if}
    </div>
  </div>

  {#snippet footer()}
    <button class="btn" onclick={() => (app.settingsOpen = false)}>{t('dlg.cancel')}</button>
    <button class="btn primary" onclick={save}>{t('set.save')}</button>
  {/snippet}
</Modal>

<style>
  .split {
    display: flex;
    gap: 18px;
    height: min(440px, 100vh - 180px);
  }
  .nav {
    flex: none;
    width: 140px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding-right: 12px;
    border-right: 1px solid var(--border);
    outline: none;
  }
  .nav button {
    display: flex;
    align-items: center;
    gap: 9px;
    height: 34px;
    padding: 0 10px;
    border-radius: var(--radius);
    color: var(--text-dim);
    white-space: nowrap;
  }
  .nav i {
    font-size: 16px;
  }
  .nav button:hover {
    background: var(--bg-hover);
  }
  .nav button.on {
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .nav .on i {
    color: var(--accent);
  }
  .nav button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .page {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 2px 4px 2px 2px;
    overflow-y: auto;
  }
  /* 줄어들지 않고 스크롤되게 */
  .page > :global(*) {
    flex: none;
  }
  .open {
    display: flex;
    gap: 6px;
    margin-top: 4px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  label > span {
    font-size: 12px;
    color: var(--text-dim);
  }
  .row {
    display: flex;
    gap: 10px;
  }
  .grow {
    flex: 1;
  }
  .size {
    width: 100px;
  }
  .scroll {
    width: 200px;
  }
  .preview {
    background: var(--bg-term);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 10px 12px;
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
  }
  .check {
    flex-direction: row;
    align-items: center;
    gap: 8px;
  }
  .check span {
    color: var(--text);
    font-size: 13px;
  }
  .log {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .sub {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding-left: 23px;
  }
  .inline {
    display: flex;
    gap: 6px;
  }
  .inline input {
    flex: 1;
    min-width: 0;
  }
  .mono {
    font-family: var(--font-mono);
    font-size: 12px;
  }
  small {
    color: var(--text-mute);
    font-size: 11.5px;
  }
  .themes {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .themes > span {
    font-size: 12px;
    color: var(--text-dim);
  }
  .seg {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 6px;
  }
  .seg button {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 7px 0;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--text-dim);
  }
  .seg button.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .keys {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .krow {
    display: grid;
    grid-template-columns: 1fr 170px 26px;
    align-items: center;
    gap: 8px;
  }
  .kname {
    color: var(--text);
  }
  .kinput {
    font-family: var(--font-mono);
    font-size: 12px;
    text-align: center;
    cursor: pointer;
    padding: 5px 8px;
  }
  .kinput:focus {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .krow.bad .kinput {
    border-color: var(--danger);
  }
  .kpad {
    width: 26px;
  }
  .indent {
    padding-left: 23px;
    margin-top: -4px;
  }
  .hl-red {
    color: var(--danger);
  }
  .hl-yellow {
    color: var(--warn);
  }
  .hl-green {
    color: var(--ok);
  }
  .about {
    display: flex;
    align-items: center;
    justify-content: space-between;
    color: var(--text-dim);
  }
  .error {
    color: var(--danger);
  }
</style>
