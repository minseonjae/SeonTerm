<script lang="ts">
  import { app, type DialogState } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { DEFAULT_PORTS, DEFAULT_RDP, SESSION_TYPES, type RdpOptions, type Session, type SessionType } from '../lib/types';
  import Modal from './Modal.svelte';
  import { open as openFile } from '@tauri-apps/plugin-dialog';

  let { dlg }: { dlg: DialogState } = $props();

  // 대화상자가 열릴 때의 값으로 폼을 한 번만 채운다
  const init = dlg.mode === 'edit' ? dlg.session : null;
  const initType: SessionType = dlg.mode === 'edit' ? dlg.session.session_type : dlg.type;

  let type = $state<SessionType>(initType);
  let name = $state(init?.name ?? '');
  let host = $state(init?.host ?? '');
  let port = $state(init?.port ?? DEFAULT_PORTS[initType]);
  let username = $state(init?.username ?? '');
  let password = $state(init?.password ?? '');
  let folder = $state(init?.folder ?? (dlg.mode === 'new' ? dlg.folder : ''));
  let saveToList = $state(dlg.mode !== 'quick');
  let rdp = $state<RdpOptions>({ ...DEFAULT_RDP, ...(init?.rdp ?? {}) });
  let tmux = $state(init?.tmux ?? false);
  let tmuxName = $state(init?.tmux_session ?? '');
  let keyPath = $state(init?.key_path ?? '');
  let jumpHost = $state(init?.jump_host ?? '');
  let jumpPassword = $state(init?.jump_password ?? '');
  // 고급(키·점프 호스트)은 값이 있으면 펼친 상태로 시작
  let showAdvanced = $state(!!(init?.key_path || init?.jump_host));

  async function browseKey() {
    const f = await openFile({ multiple: false, directory: false });
    if (typeof f === 'string') keyPath = f;
  }

  let showPw = $state(false);
  let error = $state('');

  const title = dlg.mode === 'quick' ? t('dlg.quick') : dlg.mode === 'new' ? t('dlg.new') : t('dlg.edit');

  function pickType(next: SessionType) {
    // 포트를 직접 바꾸지 않았다면 기본 포트도 따라 바꾼다
    if (port === DEFAULT_PORTS[type]) port = DEFAULT_PORTS[next];
    type = next;
  }

  function build(): Session | null {
    if (!host.trim()) {
      error = t('dlg.hostRequired');
      return null;
    }
    return {
      id: init?.id ?? '',
      name: name.trim() || host.trim(),
      session_type: type,
      host: host.trim(),
      port: Number(port) || DEFAULT_PORTS[type],
      username: username.trim(),
      password,
      folder: saveToList ? folder : '',
      order: init?.order ?? 0,
      rdp: { ...rdp, width: Number(rdp.width) || 1600, height: Number(rdp.height) || 900 },
      tmux: type === 'SSH' && tmux,
      key_path: type === 'SSH' || type === 'SFTP' ? keyPath.trim() : '',
      jump_host: type === 'SSH' || type === 'SFTP' ? jumpHost.trim() : '',
      jump_password: type === 'SSH' || type === 'SFTP' ? jumpPassword : '',
      tmux_session: tmuxName.trim(),
      // 편집해도 즐겨찾기는 그대로 둔다
      favorite: init?.favorite ?? false,
    };
  }

  async function submit(connect: boolean) {
    const s = build();
    if (!s) return;
    try {
      let session = s;
      if (saveToList) session = await app.saveSession(s);
      else session = { ...s, id: `quick-${Date.now()}` };
      app.dialog = null;
      if (connect) app.openSession(session);
    } catch (e) {
      error = String(e);
    }
  }

  // Enter: 빠른 연결은 연결, 새로 만들기·편집은 저장만 한다 (Modal의 기본 Enter(주 버튼 = 저장 후 연결)보다 먼저 처리)
  // 버튼·링크에 포커스가 있으면 그 버튼이 눌리게 두고, 줄바꿈 칸이 생겨도 막지 않는다
  function onKeydown(e: KeyboardEvent) {
    if (e.key !== 'Enter' || e.isComposing || e.defaultPrevented) return;
    const el = e.target as HTMLElement;
    if (el.closest('button, a, textarea')) return;
    e.preventDefault();
    submit(dlg.mode === 'quick');
  }

  function focusFirst(el: HTMLInputElement) {
    setTimeout(() => el.focus(), 30);
  }
</script>

<Modal {title} width={480} onclose={() => (app.dialog = null)}>
  <div class="form" role="presentation" onkeydown={onKeydown}>
    <div class="types" role="radiogroup">
      {#each SESSION_TYPES as tp}
        <button
          class="type"
          class:on={type === tp.type}
          role="radio"
          aria-checked={type === tp.type}
          onclick={() => pickType(tp.type)}
        >
          <i class="ti {tp.icon} kc-{tp.type.toLowerCase()}"></i>{tp.type}
        </button>
      {/each}
    </div>

    <div class="row">
      <label class="grow">
        <span>{t('dlg.host')}</span>
        <input
          bind:value={host}
          use:focusFirst
          placeholder="192.168.0.10"
          spellcheck="false"
          class:invalid={!!error && !host.trim()}
          oninput={() => (error = '')}
        />
      </label>
      <label class="port">
        <span>{t('dlg.port')}</span>
        <input type="number" bind:value={port} min="1" max="65535" />
      </label>
    </div>

    <label>
      <span>{t('dlg.user')}</span>
      <input bind:value={username} placeholder={type === 'SSH' ? t('dlg.userHintSsh') : 'root'} spellcheck="false" />
    </label>

    <label>
      <span>{type === 'SSH' ? t('dlg.passwordSsh') : t('dlg.password')}</span>
      <div class="pw">
        <input type={showPw ? 'text' : 'password'} bind:value={password} autocomplete="off" />
        <button class="icon-btn" type="button" aria-label={t('a11y.showPassword')} onclick={() => (showPw = !showPw)}>
          <i class="ti {showPw ? 'ti-eye-off' : 'ti-eye'}"></i>
        </button>
      </div>
    </label>

    {#if type === 'SSH' || type === 'SFTP'}
      <button class="adv-toggle" type="button" onclick={() => (showAdvanced = !showAdvanced)}>
        <i class="ti {showAdvanced ? 'ti-chevron-down' : 'ti-chevron-right'}"></i>{t('adv.title')}
        {#if !showAdvanced && (keyPath || jumpHost)}<span class="adv-badge">{[keyPath && t('adv.keyShort'), jumpHost && t('adv.jumpShort')].filter(Boolean).join(' · ')}</span>{/if}
      </button>
      {#if showAdvanced}
        <fieldset class="opt adv">
          <label>
            <span>{t('adv.key')}</span>
            <div class="inline">
              <input bind:value={keyPath} placeholder={t('adv.keyHint')} spellcheck="false" />
              <button class="btn" type="button" onclick={browseKey}><i class="ti ti-file-search"></i>{t('set.browse')}</button>
            </div>
          </label>
          <label>
            <span>{t('adv.jump')}</span>
            <input bind:value={jumpHost} placeholder="admin@bastion.example.com:22" spellcheck="false" />
          </label>
          {#if jumpHost.trim()}
            <label>
              <span>{t('adv.jumpPassword')}</span>
              <input type="password" bind:value={jumpPassword} autocomplete="off" />
            </label>
          {/if}
          <small>{t('adv.hint')}</small>
        </fieldset>
      {/if}
    {/if}

    {#if type === 'SSH'}
      <fieldset class="opt tmuxbox">
        <legend><i class="ti ti-layout-board"></i>tmux</legend>
        <label class="check">
          <input type="checkbox" bind:checked={tmux} />
          <span>{t('tmux.enable')}</span>
        </label>
        {#if tmux}
          <label>
            <span>{t('tmux.name')}</span>
            <input bind:value={tmuxName} placeholder="seonterm" spellcheck="false" />
          </label>
        {/if}
        <small>{t('tmux.hint')}</small>
      </fieldset>
    {/if}

    {#if type === 'RDP'}
      <fieldset class="opt rdp">
        <legend><i class="ti ti-device-desktop"></i>{t('rdp.options')}</legend>
        <div class="row">
          <label class="grow">
            <span>{t('rdp.resolution')}</span>
            <select bind:value={rdp.resolution}>
              <option value="fit">{t('rdp.fit')}</option>
              <option value="1280x720">1280 × 720</option>
              <option value="1366x768">1366 × 768</option>
              <option value="1600x900">1600 × 900</option>
              <option value="1920x1080">1920 × 1080</option>
              <option value="2560x1440">2560 × 1440</option>
              <option value="custom">{t('rdp.custom')}</option>
            </select>
          </label>
          {#if rdp.resolution === 'custom'}
            <label class="num">
              <span>{t('rdp.width')}</span>
              <input type="number" min="640" max="7680" bind:value={rdp.width} />
            </label>
            <label class="num">
              <span>{t('rdp.height')}</span>
              <input type="number" min="480" max="4320" bind:value={rdp.height} />
            </label>
          {/if}
        </div>
        <label>
          <span>{t('rdp.domain')}</span>
          <input bind:value={rdp.domain} placeholder="CORP" spellcheck="false" />
        </label>
        <div class="checks">
          <label class="check"><input type="checkbox" bind:checked={rdp.wallpaper} /><span>{t('rdp.wallpaper')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={rdp.themes} /><span>{t('rdp.themes')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={rdp.animations} /><span>{t('rdp.animations')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={rdp.font_smoothing} /><span>{t('rdp.fontSmoothing')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={rdp.low_bandwidth} /><span>{t('rdp.lowBandwidth')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={rdp.remotefx} /><span>{t('rdp.remotefx')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={rdp.local_cursor} /><span>{t('rdp.localCursor')}</span></label>
          <label class="check fps">
            <span>{t('rdp.fps')}</span>
            <select bind:value={rdp.fps}>
              {#each [30, 40, 60] as n}<option value={n}>{n}</option>{/each}
            </select>
          </label>
        </div>
        <small>{t('rdp.perfHint')} {t('rdp.codecHint')}</small>
      </fieldset>
    {/if}

    {#if dlg.mode === 'quick'}
      <label class="check">
        <input type="checkbox" bind:checked={saveToList} />
        <span>{t('dlg.saveToList')}</span>
      </label>
    {/if}

    {#if saveToList}
      <div class="row">
        <label class="grow">
          <span>{t('dlg.name')}</span>
          <input bind:value={name} placeholder={host || t('dlg.namePlaceholder')} />
        </label>
        <label class="grow">
          <span>{t('dlg.folder')}</span>
          <select bind:value={folder}>
            <option value="">{t('sb.root')}</option>
            {#each app.folderOptions as f (f.id)}
              <option value={f.id}>{f.label}</option>
            {/each}
          </select>
        </label>
      </div>
    {/if}

    {#if error}<p class="error">{error}</p>{/if}
  </div>

  {#snippet footer()}
    <button class="btn" onclick={() => (app.dialog = null)}>{t('dlg.cancel')}</button>
    {#if dlg.mode === 'quick'}
      <button class="btn primary" onclick={() => submit(true)}><i class="ti ti-plug-connected"></i>{t('dlg.connect')}</button>
    {:else}
      <button class="btn" onclick={() => submit(false)}>{t('dlg.save')}</button>
      <button class="btn primary" onclick={() => submit(true)}><i class="ti ti-plug-connected"></i>{t('dlg.saveConnect')}</button>
    {/if}
  {/snippet}
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .types {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 6px;
    margin-bottom: 4px;
  }
  .type {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    padding: 10px 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--text-dim);
    font-size: 12px;
  }
  .type i {
    font-size: 22px;
  }
  .type:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .type:hover {
    background: var(--bg-hover);
  }
  .type.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--text-strong);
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
    min-width: 0;
  }
  .port {
    width: 96px;
  }
  .pw {
    display: flex;
    align-items: center;
    position: relative;
  }
  .pw input {
    flex: 1;
    padding-right: 34px;
  }
  .pw .icon-btn {
    position: absolute;
    right: 4px;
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
  .opt {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 10px 12px 12px;
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  legend {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 6px;
    font-size: 12px;
    color: var(--c-rdp);
  }
  .num {
    width: 90px;
  }
  .checks {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .check.fps select {
    width: auto;
    padding: 2px 6px;
  }
  .adv-toggle {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-dim);
    font-size: 12.5px;
    align-self: flex-start;
  }
  .adv-toggle:hover {
    color: var(--text-strong);
  }
  .adv-badge {
    font-size: 11px;
    color: var(--accent);
    background: var(--accent-soft);
    border-radius: 4px;
    padding: 0 6px;
  }
  .inline {
    display: flex;
    gap: 6px;
  }
  .inline input {
    flex: 1;
    min-width: 0;
  }
  .tmuxbox legend {
    color: var(--c-ssh);
  }
  .opt small {
    color: var(--text-mute);
    font-size: 11.5px;
  }
  .invalid {
    border-color: var(--danger) !important;
  }
  .error {
    margin: 0;
    color: var(--danger);
    font-size: 12.5px;
  }
</style>
