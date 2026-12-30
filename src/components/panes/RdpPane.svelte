<script lang="ts">
  // RDP 화면. Rust(IronRDP)가 화면 조각을 WebSocket으로 보내고, 여기서 canvas에 그린다.
  //  - 첫 메시지: JSON {"type":"init","width","height"}
  //  - 이후: 바이너리 "FRME" + x,y,w,h,totalW,totalH(u16 LE) + RGBA 픽셀
  //  - 입력: JSON {type:'mouse'|'mouse_down'|'mouse_up'|'wheel'|'key'|'release_all', ...}
  //  - 끊김 사유: JSON {"type":"closed","message"}
  import { onMount } from 'svelte';
  import { app } from '../../lib/state.svelte';
  import { canTakeFocus } from '../Modal.svelte';
  import { t } from '../../lib/i18n';
  import * as api from '../../lib/api';
  import { DEFAULT_RDP, type RdpOptions, type Tab } from '../../lib/types';
  import ConnOverlay from './ConnOverlay.svelte';
  import CredentialsForm from './CredentialsForm.svelte';
  import { formatSize } from './FileList.svelte';
  import { IS_MAC } from '../../lib/shortcuts';

  let { tab, visible }: { tab: Tab; visible: boolean } = $props();
  // svelte-ignore state_referenced_locally
  const id = tab.id; // 탭 id는 바뀌지 않음
  let box: HTMLDivElement;
  let canvas: HTMLCanvasElement;
  let ctx: CanvasRenderingContext2D;
  let ws: WebSocket | null = null;
  let desktopW = 0;
  let desktopH = 0;
  let closedReason = $state<string | null>(null);
  let serverReason = '';
  let failed = false;
  let disposed = false;

  // 저장된 사용자/비밀번호가 없으면 접속 전에 입력받는다 (RDP는 NLA 인증에 비밀번호가 필요)
  // svelte-ignore state_referenced_locally
  let creds = $state<{ user: string; pw: string } | null>(
    tab.session?.username && tab.session?.password ? { user: tab.session.username, pw: tab.session.password } : null,
  );

  /** 접속 해상도: '창 크기에 맞춤'이면 지금 보이는 영역 크기.
   *  숨은 탭(앱 시작 때 복원된 탭 등)은 크기가 0이므로 탭 화면 전체(.workspace) 크기를 쓴다 */
  function resolution(o: RdpOptions): { width: number; height: number } {
    if (o.resolution === 'fit') {
      const area = box?.clientWidth ? box : document.querySelector<HTMLElement>('.workspace');
      const w = area?.clientWidth || 1600;
      const h = area?.clientHeight || 900;
      return { width: Math.max(800, w), height: Math.max(600, h) };
    }
    if (o.resolution === 'custom') return { width: o.width, height: o.height };
    const [w, h] = o.resolution.split('x').map(Number);
    return { width: w || 1600, height: h || 900 };
  }

  function submitCreds(user: string, pw: string) {
    creds = { user, pw };
    connect();
  }

  async function connect() {
    const s = tab.session!;
    if (!creds) return;
    closedReason = null;
    serverReason = '';
    failed = false;
    // 새 연결: 이전 연결의 받기 안내·클립보드 기억은 버린다 (새 연결에 내 PC 클립보드를 다시 알리게)
    clip = null;
    pendingOffer = null;
    lastClip = '';
    app.setStatus(id, 'connecting');
    // 이전 연결을 먼저 떼어 놓고 닫는다 (닫힘 이벤트가 새 접속의 상태를 "끊김"으로 덮어쓰지 않게)
    const prev = ws;
    ws = null;
    prev?.close();
    const options = { ...DEFAULT_RDP, ...(s.rdp ?? {}) };
    try {
      const endpoint = await api.startRdpSession({
        targetHost: s.host,
        targetPort: s.port,
        username: creds.user,
        password: creds.pw,
        ...resolution(options),
        options,
      });
      // 세션을 여는 사이에 탭이 닫혔으면 화면 연결을 하지 않는다 (Rust 쪽은 30초 뒤 스스로 정리됨)
      if (disposed) return;
      await new Promise<void>((resolve, reject) => {
        const sock = new WebSocket(api.wsUrl(endpoint));
        sock.binaryType = 'arraybuffer';
        ws = sock;
        let opened = false;
        sock.onopen = () => {
          opened = true;
          resolve();
        };
        sock.onmessage = onMessage;
        sock.onerror = () => {
          if (!opened) reject(new Error(t('rdp.bridgeFailed')));
        };
        sock.onclose = (ev) => {
          if (ws !== sock || failed) return;
          const reason = serverReason || ev.reason || t('rdp.closed');
          // 끊기면 Rust가 받던 파일을 지우므로 받기 안내도 내린다
          clip = null;
          pendingOffer = null;
          if (tab.status === 'connected') {
            app.setStatus(id, 'disconnected');
            closedReason = reason;
          } else if (opened) {
            app.setStatus(id, 'error', reason);
          }
        };
      });
    } catch (e: any) {
      if (disposed) return;
      app.setStatus(id, 'error', e?.message ?? String(e));
    }
  }

  function onMessage(ev: MessageEvent) {
    if (typeof ev.data === 'string') {
      try {
        const msg = JSON.parse(ev.data);
        if (msg.type === 'init') {
          desktopW = canvas.width = msg.width;
          desktopH = canvas.height = msg.height;
          app.setStatus(id, 'connected');
          // 포커스는 아래 $effect가 준다 (보고 있는 탭이고, 입력칸·대화상자를 쓰는 중이 아닐 때만)
        } else if (msg.type === 'closed') {
          // 서버가 끊은 이유 (다른 사용자 로그인, 로그오프 등) → 닫힐 때 표시
          serverReason = msg.message ?? '';
        } else if (msg.type === 'cursor') {
          // 서버가 기본 커서 / 숨김을 알림 (커서를 내 PC에서 그릴 때)
          cursorCss = msg.kind === 'none' ? 'none' : 'default';
        } else if (msg.type === 'clipboard') {
          // 원격에서 복사한 텍스트 → 내 PC 클립보드
          lastClip = msg.text ?? '';
          api.clipboardWrite(lastClip).catch(() => {});
        } else if (msg.type.startsWith('clip_')) {
          onClipMessage(msg);
        } else if (msg.type === 'error') {
          // Rust에서 보낸 접속 실패 사유 (인증서 확인 필요, 인증 실패, 포트 막힘 등)
          failed = true;
          const cert = api.parseRdpCertError(msg.message);
          if (cert) {
            app.setStatus(id, 'error', t('hostkey.waiting'));
            confirmCert(cert);
            return;
          }
          app.setStatus(id, 'error', msg.message);
          if (/credssp|logon|auth|password|denied/i.test(msg.message) && !tab.session?.password) creds = null;
        }
      } catch {
        /* JSON 아님 */
      }
      return;
    }
    const buf = ev.data as ArrayBuffer;
    if (buf.byteLength < 12) return;
    const v = new DataView(buf);
    if (v.getUint32(0, false) === 0x43555253) return setCursor(v, buf); // "CURS"
    if (buf.byteLength < 16 || v.getUint32(0, false) !== 0x46524d45) return; // "FRME"
    const x = v.getUint16(4, true);
    const y = v.getUint16(6, true);
    const w = v.getUint16(8, true);
    const h = v.getUint16(10, true);
    // 본문이 헤더에 적힌 크기보다 짧으면 버린다 (ImageData를 만들 때 예외가 나지 않게)
    if (!w || !h || buf.byteLength < 16 + w * h * 4) return;
    ctx.putImageData(new ImageData(new Uint8ClampedArray(buf, 16, w * h * 4), w, h), x, y);
    if (tab.status !== 'connected') app.setStatus(id, 'connected');
  }

  // 원격 커서 모양 (커서를 내 PC에서 그릴 때 서버가 보내 줌)
  let cursorCss = $state('default');
  const cursorCanvas = document.createElement('canvas');

  /** "CURS" + w,h,hotspotX,hotspotY(u16 LE) + RGBA → CSS 커서 */
  function setCursor(v: DataView, buf: ArrayBuffer) {
    const w = v.getUint16(4, true);
    const h = v.getUint16(6, true);
    const hx = v.getUint16(8, true);
    const hy = v.getUint16(10, true);
    // 웹뷰가 받아 주는 커서 크기는 128px까지
    if (!w || !h || w > 128 || h > 128 || buf.byteLength < 12 + w * h * 4) {
      cursorCss = 'default';
      return;
    }
    cursorCanvas.width = w;
    cursorCanvas.height = h;
    cursorCanvas.getContext('2d')!.putImageData(new ImageData(new Uint8ClampedArray(buf, 12, w * h * 4), w, h), 0, 0);
    cursorCss = `url(${cursorCanvas.toDataURL('image/png')}) ${Math.min(hx, w - 1)} ${Math.min(hy, h - 1)}, default`;
  }

  /** 처음 보는 / 바뀐 RDP 서버 인증서 → 지문 확인 후 승인하면 다시 접속 (비밀번호는 승인 후에만 전송) */
  async function confirmCert(c: { changed: boolean; host: string; port: number; fp: string }) {
    const msg = t(c.changed ? 'rdpcert.changed' : 'rdpcert.unknown', { host: `${c.host}:${c.port}`, fp: c.fp });
    if (!(await app.confirm(msg, c.changed, t(c.changed ? 'hostkey.replace' : 'hostkey.trust')))) {
      app.setStatus(id, 'error', t('hostkey.rejected'));
      return;
    }
    try {
      await api.trustRdpCert(c.host, c.port, c.fp);
      // 확인창을 기다리는 사이 탭이 닫혔으면 다시 접속하지 않는다 (비밀번호 전송 방지)
      if (disposed) return;
      connect();
    } catch (e) {
      app.setStatus(id, 'error', String(e));
    }
  }

  // ── 클립보드 (텍스트·파일) ──────────────────────────
  // RDP 화면에 들어올 때 내 PC 클립보드를 원격에 알려 둔다 → 원격에서 Ctrl+V 하면 이 내용이 붙는다.
  // 파일을 복사해 두었으면 파일 목록을 알린다 (Rust가 클립보드를 직접 다시 읽어 목록을 만든다)
  let lastClip = '';
  /** 클립보드를 읽는 중 (포커스와 마우스 진입이 겹쳐도 한 번만 읽는다) */
  let syncing = false;
  async function syncLocalClipboard() {
    if (tab.status !== 'connected' || syncing) return;
    syncing = true;
    try {
      const { serial, files } = await api.clipboardFiles().catch(() => ({ serial: 0, files: [] as string[] }));
      if (files.length) {
        // 일련번호까지 본다: 받은 파일을 고쳐 다시 복사하면 경로는 같지만 새로 알려야 한다
        const key = `F:${serial}:${files.join('\n')}`;
        if (key !== lastClip) {
          lastClip = key;
          send({ type: 'clipboard_files' });
        }
        return;
      }
      const text = await api.clipboardRead();
      if (text && text !== lastClip) {
        lastClip = text;
        send({ type: 'clipboard', text });
      }
    } catch {
      /* 클립보드를 읽을 수 없음 */
    } finally {
      syncing = false;
    }
  }

  // ── 파일 받기 안내 (원격에서 파일을 복사했을 때) ────────
  type ClipState =
    | { kind: 'offer'; count: number; total: number; unknown: boolean; names: string[] }
    | { kind: 'progress'; done: number; total: number; filesDone: number; filesTotal: number }
    | { kind: 'done'; count: number; pasteable: boolean; missed: string }
    | { kind: 'error'; message: string };
  let clip = $state<ClipState | null>(null);
  /** 받는 중에 원격이 새로 복사한 목록 → 받기가 끝나면 보여 준다 */
  let pendingOffer: ClipState | null = null;

  /** Rust가 보낸 오류 코드 → 문구 */
  function clipError(code: string): string {
    const [head, ...rest] = String(code).split('|');
    const arg = rest.join('|');
    switch (head) {
      case 'RDP_CLIP_TOO_MANY':
        return t('rdpclip.tooMany');
      case 'RDP_CLIP_UNSUPPORTED':
        return t('rdpclip.unsupported');
      case 'RDP_CLIP_NOTHING':
        return t('rdpclip.nothing');
      case 'RDP_CLIP_REMOTE_FAILED':
        return t('rdpclip.remoteFailed', { name: arg });
      case 'RDP_CLIP_BAD_SIZE':
        return t('rdpclip.badSize');
      case 'RDP_CLIP_TOO_LARGE':
        return t('rdpclip.tooLarge');
      case 'RDP_CLIP_NO_FOLDER':
        return t(IS_MAC ? 'rdpclip.noFolderMac' : 'rdpclip.noFolder', { e: arg });
      default:
        return t('rdpclip.failed', { e: code });
    }
  }

  function onClipMessage(msg: any) {
    switch (msg.type) {
      case 'clip_files': {
        const offer: ClipState = { kind: 'offer', count: msg.count, total: msg.total, unknown: !!msg.unknown, names: msg.names ?? [] };
        // 받는 중이면 진행 표시를 그대로 두고, 끝난 뒤에 보여 준다 (받기는 복사했던 때의 목록으로 계속됨)
        if (clip?.kind === 'progress') pendingOffer = offer;
        else {
          clip = offer;
          pendingOffer = null;
        }
        break;
      }
      case 'clip_files_gone':
        pendingOffer = null;
        if (clip?.kind === 'offer') clip = null;
        break;
      case 'clip_progress':
        clip = { kind: 'progress', done: msg.done, total: msg.total, filesDone: msg.files_done, filesTotal: msg.files_total };
        break;
      case 'clip_done': {
        const more = msg.missed > msg.missed_names.length ? ' …' : '';
        const missed = msg.missed ? t('rdpclip.missed', { n: msg.missed, names: msg.missed_names.join(', ') + more }) : '';
        // serial이 없으면 클립보드에는 올리지 않은 것 (받는 중에 새로 복사한 내용이 있음 등). 파일은 다운로드 폴더에 있다.
        // 올렸으면 내 PC 클립보드의 글자가 받은 파일로 바뀐 것이므로, 그 글자를 다시 복사했을 때 새로 알리게 잊는다
        if (msg.serial != null) lastClip = '';
        // 받는 중에 원격이 새로 복사한 목록이 있으면 그것을 보여 준다. 저장하지 못한 것이 있으면 그 안내가 먼저다
        if (pendingOffer && !missed) closeClip();
        else if (msg.count) clip = { kind: 'done', count: msg.count, pasteable: msg.serial != null, missed };
        else clip = { kind: 'error', message: missed };
        break;
      }
      case 'clip_failed':
        clip = { kind: 'error', message: clipError(msg.message) };
        break;
      case 'clip_cancelled':
        // 취소 직전에 이미 끝났거나 실패했으면 그 안내를 남긴다
        if (clip?.kind === 'progress') closeClip();
        break;
    }
  }

  /** 안내를 닫는다. 받는 중에 원격이 새로 복사한 목록이 있으면 이어서 보여 준다 */
  function closeClip() {
    clip = pendingOffer;
    pendingOffer = null;
  }

  function fetchClipFiles() {
    if (clip?.kind !== 'offer') return;
    clip = { kind: 'progress', done: 0, total: clip.total, filesDone: 0, filesTotal: clip.count };
    send({ type: 'clipboard_fetch' });
  }

  // ── 전체 화면 / 특수 키 ───────────────────────────
  let isFull = $state(false);
  async function toggleFull() {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await box.requestFullscreen();
    } catch {
      /* 전체 화면 불가 */
    }
    canvas.focus();
  }

  /** 여러 키를 순서대로 누르고 거꾸로 뗀다 (예: Ctrl+Alt+Del) */
  function sendCombo(codes: string[]) {
    for (const code of codes) send({ type: 'key', code, key: '', down: true });
    for (const code of [...codes].reverse()) send({ type: 'key', code, key: '', down: false });
    canvas.focus();
  }

  function send(obj: object) {
    if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(obj));
  }

  /** e.button 번호(0 왼쪽, 1 가운데, 2 오른쪽, 3 뒤로, 4 앞으로)에 해당하는 e.buttons 비트 */
  const BUTTON_BITS = [1, 4, 2, 8, 16];

  function pos(e: MouseEvent) {
    const r = canvas.getBoundingClientRect();
    // canvas는 비율 유지(contain)로 축소되므로 실제 그려진 영역 기준으로 환산
    const scale = Math.min(r.width / desktopW, r.height / desktopH) || 1;
    const offX = (r.width - desktopW * scale) / 2;
    const offY = (r.height - desktopH * scale) / 2;
    return {
      x: Math.max(0, Math.min(desktopW - 1, Math.round((e.clientX - r.left - offX) / scale))),
      y: Math.max(0, Math.min(desktopH - 1, Math.round((e.clientY - r.top - offY) / scale))),
    };
  }

  /** 마우스 입력을 원격 좌표와 함께 보낸다. 화면 크기를 아직 모르면(init 전) 좌표를 계산할 수 없으므로 보내지 않는다 */
  function sendMouse(e: MouseEvent, msg: object) {
    if (!desktopW || !desktopH) return;
    send({ ...msg, ...pos(e) });
  }

  function onKey(e: KeyboardEvent, down: boolean) {
    // 연결된 동안에만 키를 원격으로 보낸다. 끊겼거나 접속 중이면 삼키지 않고 앱으로 넘긴다 (탭 닫기 단축키 등이 듣게)
    if (tab.status !== 'connected') return;
    e.preventDefault();
    e.stopPropagation();
    send({ type: 'key', code: e.code, down });
  }

  // 휠: Windows 단위(한 칸 = 120, 위로 굴리면 +)로 바꿔 보낸다. 터치패드의 작은 값은 모았다가 보낸다
  let wheelAcc = 0;
  function onWheel(e: WheelEvent) {
    e.preventDefault();
    const px = e.deltaMode === 1 ? e.deltaY * 40 : e.deltaMode === 2 ? e.deltaY * 800 : e.deltaY;
    wheelAcc += -px * 1.2;
    if (Math.abs(wheelAcc) < 12) return;
    const delta = Math.max(-1200, Math.min(1200, Math.round(wheelAcc)));
    wheelAcc = 0;
    sendMouse(e, { type: 'wheel', delta });
  }

  /** 화면을 벗어나면(Alt+Tab, 다른 탭 클릭 등) 눌려 있던 키·버튼을 모두 뗀다 → 원격에 Alt 등이 눌린 채 남지 않게 */
  function releaseAll() {
    send({ type: 'release_all' });
  }

  onMount(() => {
    ctx = canvas.getContext('2d')!;
    ctx.fillStyle = '#000';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    connect();
    app.moving.set(id, () =>
      clip?.kind === 'progress'
        ? [{ upload: false, label: t('sftp.nItems', { n: clip.filesTotal }), percent: clip.total ? Math.min(100, Math.round((clip.done / clip.total) * 100)) : 0 }]
        : [],
    );
    return () => {
      disposed = true;
      app.moving.delete(id);
      const s = ws;
      ws = null;
      // 맺는 중에 닫으면 WebKit(macOS)이 로컬 연결을 놓지 않아, Rust가 탭이 닫힌 줄 모르고 RDP 접속을 계속 붙든다
      // → 맺어진 뒤에 닫는다
      if (s?.readyState === WebSocket.CONNECTING) s.onopen = () => s.close();
      else s?.close();
    };
  });

  $effect(() => {
    // 접속을 기다리며 검색창·대화상자에 치던 글자가 원격 PC로 넘어가지 않게, 입력 중이면 포커스를 빼앗지 않는다
    if (visible && app.activeId === id && tab.status === 'connected') {
      requestAnimationFrame(() => {
        if (canTakeFocus()) canvas.focus();
      });
    }
  });

  // 연결되면 탭 줄에 RDP 도구 버튼 등록 (이 탭을 선택했을 때만 보임)
  $effect(() => {
    if (tab.status !== 'connected') {
      delete app.paneActions[id];
      return;
    }
    app.paneActions[id] = [
      { id: 'cad', label: 'Ctrl+Alt+Del', icon: 'ti-keyboard', title: t('rdp.cad'), run: () => sendCombo(['ControlLeft', 'AltLeft', 'Delete']) },
      { id: 'win', label: 'Win', icon: 'ti-brand-windows', title: t('rdp.win'), run: () => sendCombo(['MetaLeft']) },
      {
        id: 'full',
        label: isFull ? t('rdp.exitFullscreen') : t('rdp.fullscreen'),
        icon: isFull ? 'ti-arrows-minimize' : 'ti-arrows-maximize',
        title: t('rdp.fullscreenHint'),
        run: toggleFull,
      },
    ];
  });
  onMount(() => {
    // 창의 다른 곳을 누른 뒤 친 키를 이 화면으로 (연결된 뒤에만)
    app.registerFocus(id, () => {
      if (tab.status === 'connected') canvas.focus();
    });
    return () => {
      delete app.paneActions[id];
      app.unregisterFocus(id);
    };
  });

  // 전체 화면 상태 (Esc로 빠져나온 경우도 반영)
  $effect(() => {
    const onFs = () => (isFull = document.fullscreenElement === box);
    document.addEventListener('fullscreenchange', onFs);
    return () => document.removeEventListener('fullscreenchange', onFs);
  });
</script>

<div class="rdp" bind:this={box}>
  <canvas
    bind:this={canvas}
    width="1600"
    height="900"
    tabindex="0"
    style:cursor={cursorCss}
    onfocus={syncLocalClipboard}
    onmouseenter={syncLocalClipboard}
    data-remote-input={tab.status === 'connected' ? '' : undefined}
    onpointermove={(e) => {
      // 버튼을 누른 채 다른 버튼을 누르거나 떼면 pointerdown/up이 아니라 pointermove로 온다 (e.button이 -1이 아님).
      // 이를 놓치면 원격에 버튼이 눌린 채 남는다
      if (e.button >= 0 && e.button < BUTTON_BITS.length) {
        sendMouse(e, { type: e.buttons & BUTTON_BITS[e.button] ? 'mouse_down' : 'mouse_up', button: e.button });
      } else sendMouse(e, { type: 'mouse' });
    }}
    onpointerdown={(e) => {
      canvas.focus();
      // 화면 밖에서 버튼을 떼도 떼는 신호가 가도록 포인터를 붙잡는다
      canvas.setPointerCapture(e.pointerId);
      sendMouse(e, { type: 'mouse_down', button: e.button });
    }}
    onpointerup={(e) => sendMouse(e, { type: 'mouse_up', button: e.button })}
    onwheel={onWheel}
    onblur={releaseAll}
    oncontextmenu={(e) => e.preventDefault()}
    onkeydown={(e) => onKey(e, true)}
    onkeyup={(e) => onKey(e, false)}
  ></canvas>
  {#if clip && tab.status === 'connected'}
    <div class="clipbar" class:error={clip.kind === 'error'} role="status">
      {#if clip.kind === 'offer'}
        <i class="ti ti-files"></i>
        <span class="msg" title={clip.names.join('\n')}
          >{t('rdpclip.offer', {
            count: clip.count,
            size: formatSize(clip.total) + (clip.unknown ? `, ${t('rdpclip.sizeUnknown')}` : ''),
          })}</span
        >
        <button class="btn primary" title={t('rdpclip.fetchTip')} onclick={fetchClipFiles}><i class="ti ti-download"></i>{t('rdpclip.fetch')}</button>
        <button class="icon-btn" aria-label={t('dlg.cancel')} title={t('dlg.cancel')} onclick={() => (clip = null)}><i class="ti ti-x"></i></button>
      {:else if clip.kind === 'progress'}
        <i class="ti ti-download"></i>
        <span class="msg"
          >{t('rdpclip.receiving', {
            files: `${clip.filesDone}/${clip.filesTotal}`,
            bytes: `${formatSize(clip.done)} / ${formatSize(clip.total)}`,
          })}</span
        >
        <progress max={clip.total || 1} value={clip.done}></progress>
        <button class="btn" onclick={() => send({ type: 'clipboard_cancel' })}>{t('dlg.cancel')}</button>
      {:else if clip.kind === 'done'}
        <i class="ti ti-circle-check"></i>
        <span class="msg"
          >{t('rdpclip.done', { count: clip.count })}{clip.pasteable ? ` ${t('rdpclip.pasteable', { app: IS_MAC ? 'Finder' : t('rdpclip.explorer') })}` : ''}{#if clip.missed}<br />{clip.missed}{/if}</span
        >
        <button class="btn" onclick={() => api.openRdpClipFolder().catch((e) => app.toast(String(e), 'error'))}
          ><i class="ti ti-folder-open"></i>{t('rdpclip.openFolder')}</button
        >
        <button class="icon-btn" aria-label={t('ok')} title={t('ok')} onclick={closeClip}><i class="ti ti-x"></i></button>
      {:else}
        <i class="ti ti-alert-triangle"></i>
        <span class="msg">{clip.message}</span>
        <button class="icon-btn" aria-label={t('ok')} title={t('ok')} onclick={closeClip}><i class="ti ti-x"></i></button>
      {/if}
    </div>
  {/if}
  {#if closedReason}
    <div class="closed">
      <span>{closedReason}</span>
      <button class="btn" onclick={connect}><i class="ti ti-refresh"></i>{t('conn.retry')}</button>
    </div>
  {/if}
  {#if !creds && tab.session}
    <CredentialsForm session={tab.session} onsubmit={submitCreds} />
  {:else}
    <ConnOverlay {tab} onretry={connect} />
  {/if}
</div>

<style>
  .rdp {
    flex: 1;
    min-width: 0;
    min-height: 0;
    position: relative;
    background: #0b0b0f;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  canvas {
    width: 100%;
    height: 100%;
    object-fit: contain;
    outline: none;
    cursor: default;
  }
  /* 파일 받기 안내 (원격 화면 위쪽 가운데) */
  .clipbar {
    position: absolute;
    top: 10px;
    left: 50%;
    transform: translateX(-50%);
    max-width: calc(100% - 40px);
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px 8px 14px;
    background: var(--bg-bar);
    color: var(--text-strong);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: 0 6px 24px rgba(0, 0, 0, 0.35);
    z-index: 3;
    font-size: 13px;
  }
  .clipbar.error {
    border-color: var(--danger);
  }
  .clipbar .msg {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .clipbar progress {
    width: 120px;
    flex: none;
  }
  .clipbar .btn {
    flex: none;
  }
  .closed {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    background: rgba(0, 0, 0, 0.75);
    color: var(--text-strong);
    z-index: 4;
  }
</style>
