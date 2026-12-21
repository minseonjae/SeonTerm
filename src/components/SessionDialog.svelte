<script lang="ts">
  import { app, type DialogState } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { DEFAULT_PORTS, DEFAULT_RDP, FTPS_IMPLICIT_PORT, SESSION_TYPES, type PortForward, type RdpOptions, type Session, type SessionType } from '../lib/types';
  import Modal from './Modal.svelte';
  import { open as openFile } from '@tauri-apps/plugin-dialog';
  import { checkForward, cleanHost } from '../lib/forward';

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
  // FTP: 암호화 방식 ('none' / 'explicit' / 'implicit')과 액티브 모드
  let ftpSecurity = $state(init?.ftp_security || 'none');
  let ftpActive = $state(init?.ftp_active ?? false);
  // S3: 리전·엔드포인트·경로 방식·시작 버킷 (Access Key = username, Secret Key = password)
  let s3Region = $state(init?.s3_region ?? '');
  let s3Endpoint = $state(init?.s3_endpoint ?? '');
  let s3PathStyle = $state(init?.s3_path_style ?? false);
  let s3Bucket = $state(init?.s3_bucket ?? '');
  // 경로 방식을 직접 고르기 전까지는 엔드포인트를 입력하면 켜고, 비우면 끈다
  // (엔드포인트가 이미 있는 저장된 S3 세션만 저장된 값을 그대로 둔다. AWS용으로 저장된 세션에 엔드포인트를 처음 넣으면 자동으로 켠다)
  let pathStyleTouched = init?.session_type === 'S3' && !!init.s3_endpoint;
  /** 자주 쓰는 리전 (직접 입력도 가능. auto = Cloudflare R2) */
  const S3_REGIONS = [
    'us-east-1', 'us-east-2', 'us-west-1', 'us-west-2', 'ca-central-1', 'sa-east-1',
    'eu-west-1', 'eu-west-2', 'eu-central-1', 'ap-northeast-1', 'ap-northeast-2', 'ap-northeast-3',
    'ap-southeast-1', 'ap-southeast-2', 'ap-south-1', 'auto',
  ];

  /** 엔드포인트 주소를 해석한다. 비어 있으면 AWS(null), 잘못된 주소면 'bad' */
  function parseEndpoint(v: string): URL | null | 'bad' {
    const raw = v.trim();
    if (!raw) return null;
    try {
      const u = new URL(raw);
      // Rust는 scheme·호스트·포트만 쓰므로 경로·쿼리·계정 정보가 있으면 조용히 버려지지 않게 거부한다
      const ok =
        (u.protocol === 'https:' || u.protocol === 'http:') &&
        !!u.hostname &&
        u.pathname === '/' &&
        !u.search &&
        !u.hash &&
        !u.username &&
        !u.password;
      return ok ? u : 'bad';
    } catch {
      return 'bad';
    }
  }
  /** 사이드바·탭에 보여 줄 S3 호스트 (실제 접속은 Rust가 엔드포인트·리전으로 한다) */
  const s3Display = $derived.by(() => {
    const u = parseEndpoint(s3Endpoint);
    return u && u !== 'bad' ? u.host : 's3.amazonaws.com';
  });
  const s3Plain = $derived(/^\s*http:\/\//i.test(s3Endpoint));

  function onEndpointInput() {
    error = '';
    if (!pathStyleTouched) s3PathStyle = !!s3Endpoint.trim();
  }
  // SSH 포트 포워딩 목록 (포트 칸은 비울 수 있게 null 허용)
  type FwdRow = { kind: PortForward['kind']; bind: string; port: number | null; dest_host: string; dest_port: number | null };
  let forwards = $state<FwdRow[]>((init?.forwards ?? []).map((f) => ({ ...f, dest_port: f.kind === 'D' ? null : f.dest_port })));
  // 검사에 걸린 포워딩 줄 (-1 = 없음)
  let fwdErrRow = $state(-1);

  function addForward() {
    forwards.push({ kind: 'L', bind: '', port: null, dest_host: '', dest_port: null });
  }

  function removeForward(i: number) {
    forwards.splice(i, 1);
    fwdErrRow = -1;
    error = '';
  }

  /** 포워딩 목록을 다듬고 검사한다. 문제가 있으면 error를 채우고 null */
  function buildForwards(): PortForward[] | null {
    const out: PortForward[] = [];
    for (const [i, r] of forwards.entries()) {
      const isD = r.kind === 'D';
      const f: PortForward = {
        kind: r.kind,
        bind: cleanHost(r.bind),
        port: Number(r.port ?? 0),
        dest_host: isD ? '' : cleanHost(r.dest_host),
        dest_port: isD ? 0 : Number(r.dest_port ?? 0),
      };
      const bad = checkForward(f);
      if (bad) {
        fwdErrRow = i;
        showFwd = true; // 접혀 있으면 문제 있는 줄이 보이게 펼친다
        error = t(bad === 'port' ? 'fwd.errPort' : bad === 'dest' ? 'fwd.errDest' : 'fwd.errValue', { n: i + 1 });
        return null;
      }
      out.push(f);
    }
    return out;
  }

  // 고급(키·점프 호스트)은 값이 있으면 펼친 상태로 시작
  let showAdvanced = $state(!!(init?.key_path || init?.jump_host));
  // tmux·포트 포워딩도 접었다 펼 수 있다 (기본은 접힘, 값이 있으면 펼친 상태로 시작)
  let showTmux = $state(!!init?.tmux);
  let showFwd = $state(!!init?.forwards?.length);

  async function browseKey() {
    const f = await openFile({ multiple: false, directory: false });
    if (typeof f === 'string') keyPath = f;
  }

  let showPw = $state(false);
  let error = $state('');

  const title = dlg.mode === 'quick' ? t('dlg.quick') : dlg.mode === 'new' ? t('dlg.new') : t('dlg.edit');

  /** 종류별 기본 포트 (암묵적 FTPS는 990) */
  const defaultPort = (tp: SessionType, sec = ftpSecurity) => (tp === 'FTP' && sec === 'implicit' ? FTPS_IMPLICIT_PORT : DEFAULT_PORTS[tp]);

  function pickType(next: SessionType) {
    // 저장된 S3 세션을 다른 종류로 바꾸면 표시용으로만 채워 둔 호스트·포트(엔드포인트 호스트)를 비운다
    if (type === 'S3' && next !== 'S3' && init?.session_type === 'S3') {
      if (host === init.host) host = '';
      if (port === init.port) port = defaultPort(next);
    }
    // 포트를 직접 바꾸지 않았다면 기본 포트도 따라 바꾼다
    if (port === defaultPort(type)) port = defaultPort(next);
    type = next;
  }

  /** FTP 암호화 방식을 바꾸면 기본 포트도 따라 바꾼다 (21 ↔ 990, 직접 고친 포트는 그대로) */
  function pickSecurity(next: string) {
    if (port === defaultPort('FTP', ftpSecurity)) port = defaultPort('FTP', next);
    ftpSecurity = next;
  }

  // 숫자 칸을 비우면 null(또는 빈 문자열)이 된다. 비운 칸은 기본값으로 채우고, 적은 값만 범위를 검사한다
  const blank = (v: unknown) => v == null || v === '';
  const inRange = (v: unknown, min: number, max: number) => Number.isInteger(Number(v)) && Number(v) >= min && Number(v) <= max;
  /** 포트 칸에 1~65535 정수가 아닌 값이 적혀 있는가 (S3는 포트 칸이 없다) */
  const portBad = () => type !== 'S3' && !blank(port) && !inRange(port, 1, 65535);
  // RDP 해상도 직접 입력: Rust(rdp_client.rs)가 받는 범위와 같다 (너비 640~7680, 높이 480~4320)
  const rdpCustom = () => type === 'RDP' && rdp.resolution === 'custom';
  const widthBad = () => rdpCustom() && !blank(rdp.width) && !inRange(rdp.width, 640, 7680);
  const heightBad = () => rdpCustom() && !blank(rdp.height) && !inRange(rdp.height, 480, 4320);
  /** 저장할 해상도 값. 직접 입력이 아닐 때 쓰이지 않는 값이 저장 형식(0~65535 정수)을 벗어나 있으면 기본값으로 바꾼다 */
  const rdpSize = (v: unknown, def: number) => (inRange(v, 0, 65535) ? Number(v) || def : def);

  function build(): Session | null {
    const isS3 = type === 'S3';
    // S3는 호스트 대신 엔드포인트(비우면 AWS)를 쓴다. host·port는 화면 표시용으로만 채운다
    let s3Url: URL | null = null;
    if (isS3) {
      const u = parseEndpoint(s3Endpoint);
      if (u === 'bad') {
        error = t('s3.badEndpoint');
        return null;
      }
      s3Url = u;
    } else if (!host.trim()) {
      error = t('dlg.hostRequired');
      return null;
    }
    if (portBad()) {
      error = t('dlg.badPort');
      return null;
    }
    if (widthBad() || heightBad()) {
      error = t('rdp.badSize');
      return null;
    }
    fwdErrRow = -1;
    const fwds = type === 'SSH' ? buildForwards() : [];
    if (!fwds) return null;
    const s3Port = s3Url ? Number(s3Url.port) || (s3Url.protocol === 'http:' ? 80 : 443) : DEFAULT_PORTS.S3;
    const shownHost = isS3 ? s3Display : host.trim();
    return {
      id: init?.id ?? '',
      name: name.trim() || (isS3 && s3Bucket.trim()) || shownHost,
      session_type: type,
      host: shownHost,
      port: isS3 ? s3Port : Number(port) || defaultPort(type),
      username: username.trim(),
      password,
      folder: saveToList ? folder : '',
      order: init?.order ?? 0,
      rdp: { ...rdp, width: rdpSize(rdp.width, 1600), height: rdpSize(rdp.height, 900) },
      tmux: type === 'SSH' && tmux,
      key_path: type === 'SSH' || type === 'SFTP' ? keyPath.trim() : '',
      jump_host: type === 'SSH' || type === 'SFTP' ? jumpHost.trim() : '',
      // 점프 호스트를 지웠으면 쓰이지 않는 점프 비밀번호도 남기지 않는다
      jump_password: (type === 'SSH' || type === 'SFTP') && jumpHost.trim() ? jumpPassword : '',
      tmux_session: tmuxName.trim(),
      ftp_security: ftpSecurity,
      ftp_active: ftpActive,
      s3_region: isS3 ? s3Region.trim() : '',
      s3_endpoint: isS3 && s3Url ? s3Endpoint.trim().replace(/\/+$/, '') : '',
      s3_path_style: isS3 && s3PathStyle,
      s3_bucket: isS3 ? s3Bucket.trim().replace(/^\/+|\/+$/g, '') : '',
      forwards: fwds,
      // 편집해도 즐겨찾기는 그대로 둔다
      favorite: init?.favorite ?? false,
    };
  }

  // 저장이 끝나기 전에 다시 눌러(Enter를 길게 누르거나 버튼을 두 번 눌러) 같은 세션이 여러 개 생기지 않게 한다
  let saving = false;
  async function submit(connect: boolean) {
    if (saving) return;
    const s = build();
    if (!s) return;
    saving = true;
    try {
      let session = s;
      if (saveToList) session = await app.saveSession(s);
      else session = { ...s, id: `quick-${Date.now()}` };
      app.dialog = null;
      if (connect) app.openSession(session);
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  // Enter: 빠른 연결은 연결, 새로 만들기·편집은 저장만 한다 (Modal의 기본 Enter(주 버튼 = 저장 후 연결)보다 먼저 처리)
  // 버튼·링크에 포커스가 있으면 그 버튼이 눌리게 두고, 줄바꿈 칸이 생겨도 막지 않는다
  function onKeydown(e: KeyboardEvent) {
    if (e.key !== 'Enter' || e.isComposing || e.defaultPrevented) return;
    const el = e.target as HTMLElement;
    if (el.closest('button, a, textarea')) return;
    e.preventDefault();
    if (e.repeat) return;
    submit(dlg.mode === 'quick');
  }

  function focusFirst(el: HTMLInputElement) {
    setTimeout(() => el.focus(), 30);
  }
</script>

<!-- 포트 포워딩 줄이 있으면 한 줄에 들어가도록 조금 넓힌다 -->
<Modal {title} width={type === 'SSH' && showFwd && forwards.length ? 580 : 480} onclose={() => (app.dialog = null)}>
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

    {#if type !== 'S3'}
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
        <input type="number" bind:value={port} min="1" max="65535" class:invalid={!!error && portBad()} oninput={() => (error = '')} />
      </label>
    </div>
    {/if}

    <label>
      <span>{type === 'S3' ? t('s3.accessKey') : t('dlg.user')}</span>
      {#if type === 'S3'}
        <input bind:value={username} use:focusFirst placeholder="AKIA…" spellcheck="false" autocomplete="off" />
      {:else}
        <input bind:value={username} placeholder={type === 'SSH' ? t('dlg.userHintSsh') : type === 'FTP' ? t('ftp.userHint') : 'root'} spellcheck="false" />
      {/if}
    </label>

    <label>
      <span>{type === 'SSH' ? t('dlg.passwordSsh') : type === 'S3' ? t('s3.secretKey') : t('dlg.password')}</span>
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
        <fieldset class="opt">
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

    {#if type === 'FTP'}
      <fieldset class="opt ftpbox">
        <legend><i class="ti ti-world-upload"></i>{t('ftp.options')}</legend>
        <label>
          <span>{t('ftp.security')}</span>
          <select value={ftpSecurity} onchange={(e) => pickSecurity(e.currentTarget.value)}>
            <option value="none">{t('ftp.secNone')}</option>
            <option value="explicit">{t('ftp.secExplicit')}</option>
            <option value="implicit">{t('ftp.secImplicit')}</option>
          </select>
        </label>
        {#if ftpSecurity === 'none'}
          <p class="warn"><i class="ti ti-alert-triangle"></i>{t('ftp.plainWarn')}</p>
        {/if}
        <label class="check">
          <input type="checkbox" bind:checked={ftpActive} />
          <span>{t('ftp.active')}</span>
        </label>
        <small>{t('ftp.activeHint')}</small>
      </fieldset>
    {/if}

    {#if type === 'S3'}
      <fieldset class="opt s3box">
        <legend><i class="ti ti-bucket"></i>{t('s3.options')}</legend>
        <div class="row">
          <label class="grow">
            <span>{t('s3.region')}</span>
            <input bind:value={s3Region} list="s3-regions" placeholder="us-east-1" spellcheck="false" />
            <datalist id="s3-regions">
              {#each S3_REGIONS as r}<option value={r}></option>{/each}
            </datalist>
          </label>
          <label class="grow">
            <span>{t('s3.bucket')}</span>
            <input bind:value={s3Bucket} placeholder="my-bucket" spellcheck="false" title={t('s3.bucketHint')} />
          </label>
        </div>
        <small>{t('s3.bucketHint')}</small>
        <label>
          <span>{t('s3.endpoint')}</span>
          <input
            bind:value={s3Endpoint}
            placeholder={t('s3.endpointPh')}
            spellcheck="false"
            class:invalid={!!error && parseEndpoint(s3Endpoint) === 'bad'}
            oninput={onEndpointInput}
          />
        </label>
        <small>{t('s3.endpointHelp')}</small>
        {#if s3Plain}
          <p class="warn"><i class="ti ti-alert-triangle"></i>{t('s3.plainWarn')}</p>
        {/if}
        <label class="check">
          <input type="checkbox" bind:checked={s3PathStyle} onchange={() => (pathStyleTouched = true)} />
          <span>{t('s3.pathStyle')}</span>
        </label>
        <small>{t('s3.pathStyleHint')}</small>
      </fieldset>
    {/if}

    {#if type === 'SSH'}
      <button class="adv-toggle" type="button" onclick={() => (showTmux = !showTmux)}>
        <i class="ti {showTmux ? 'ti-chevron-down' : 'ti-chevron-right'}"></i>tmux
        {#if !showTmux && tmux}<span class="adv-badge">{tmuxName.trim() || t('tmux.on')}</span>{/if}
      </button>
    {/if}
    {#if type === 'SSH' && showTmux}
      <fieldset class="opt">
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

    {#if type === 'SSH'}
      <button class="adv-toggle" type="button" onclick={() => (showFwd = !showFwd)}>
        <i class="ti {showFwd ? 'ti-chevron-down' : 'ti-chevron-right'}"></i>{t('fwd.title')}
        {#if !showFwd && forwards.length}<span class="adv-badge">{t('fwd.count', { n: forwards.length })}</span>{/if}
      </button>
    {/if}
    {#if type === 'SSH' && showFwd}
      <fieldset class="opt">
        {#each forwards as f, i}
          <div
            class="fwd"
            class:invalid-row={fwdErrRow === i}
            role="group"
            oninput={() => {
              error = '';
              fwdErrRow = -1;
            }}
          >
            <select bind:value={f.kind} aria-label={t('fwd.kind')}>
              <option value="L">{t('fwd.kindL')}</option>
              <option value="R">{t('fwd.kindR')}</option>
              <option value="D">{t('fwd.kindD')}</option>
            </select>
            <input class="f-bind" bind:value={f.bind} placeholder="127.0.0.1" spellcheck="false" title={t('fwd.bind')} aria-label={t('fwd.bind')} />
            <input class="f-port" type="number" min="1" max="65535" bind:value={f.port} placeholder={t('fwd.port')} title={t('fwd.port')} aria-label={t('fwd.port')} />
            {#if f.kind !== 'D'}
              <span class="arrow">→</span>
              <input class="f-host" bind:value={f.dest_host} placeholder={t('fwd.destHost')} spellcheck="false" title={t('fwd.destHost')} aria-label={t('fwd.destHost')} />
              <input class="f-port" type="number" min="1" max="65535" bind:value={f.dest_port} placeholder={t('fwd.port')} title={t('fwd.destPort')} aria-label={t('fwd.destPort')} />
            {:else}
              <span class="grow"></span>
            {/if}
            <button class="icon-btn" type="button" title={t('fwd.remove')} aria-label={t('fwd.remove')} onclick={() => removeForward(i)}>
              <i class="ti ti-trash"></i>
            </button>
          </div>
        {/each}
        <button class="btn add-fwd" type="button" onclick={addForward}><i class="ti ti-plus"></i>{t('fwd.add')}</button>
        <small>{t('fwd.hint')}</small>
      </fieldset>
    {/if}

    {#if type === 'RDP'}
      <fieldset class="opt">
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
              <input type="number" min="640" max="7680" bind:value={rdp.width} class:invalid={!!error && widthBad()} oninput={() => (error = '')} />
            </label>
            <label class="num">
              <span>{t('rdp.height')}</span>
              <input type="number" min="480" max="4320" bind:value={rdp.height} class:invalid={!!error && heightBad()} oninput={() => (error = '')} />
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
          <input bind:value={name} placeholder={(type === 'S3' ? s3Bucket.trim() || s3Display : host) || t('dlg.namePlaceholder')} />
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
    grid-template-columns: repeat(6, 1fr);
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
  .fwd {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .fwd select {
    width: 118px;
    flex: none;
  }
  .fwd input {
    min-width: 0;
  }
  .f-bind {
    width: 92px;
    flex: none;
  }
  .f-port {
    width: 68px;
    flex: none;
  }
  .f-host {
    flex: 1;
  }
  .fwd .arrow {
    color: var(--text-mute);
    flex: none;
  }
  .invalid-row input,
  .invalid-row select {
    border-color: var(--danger) !important;
  }
  .add-fwd {
    align-self: flex-start;
  }
  .ftpbox legend {
    color: var(--c-ftp);
  }
  .s3box legend {
    color: var(--c-s3);
  }
  .warn {
    margin: 0;
    display: flex;
    align-items: flex-start;
    gap: 6px;
    color: var(--warn);
    font-size: 12px;
  }
  .warn i {
    margin-top: 1px;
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
