<script lang="ts">
  import { onMount } from 'svelte';
  import { open, save } from '@tauri-apps/plugin-dialog';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { app, localStore, type MenuItem } from '../../lib/state.svelte';
  import { t } from '../../lib/i18n';
  import * as api from '../../lib/api';
  import type { FileEntry, Tab } from '../../lib/types';
  import ConnOverlay from './ConnOverlay.svelte';
  import CredentialsForm from './CredentialsForm.svelte';
  import ChmodDialog from './ChmodDialog.svelte';
  import FileList, { formatSize as size } from './FileList.svelte';
  import LocalPane from './LocalPane.svelte';
  import { modalOpen } from '../Modal.svelte';

  let { tab, visible }: { tab: Tab; visible: boolean } = $props();
  // svelte-ignore state_referenced_locally
  const id = tab.id; // 탭 id는 바뀌지 않음
  // 이 화면은 SFTP·FTP·S3 탭이 같이 쓴다. 파일 작업 명령은 같고 접속만 다르다 (Rust가 세션 종류에 따라 나눠 처리)
  // svelte-ignore state_referenced_locally
  const isFtp = tab.kind === 'ftp'; // 탭 종류는 바뀌지 않음
  // svelte-ignore state_referenced_locally
  const isS3 = tab.kind === 's3';

  // ── 상태 ─────────────────────────────────────────────
  let path = $state('/');
  let pathInput = $state('/');
  let files = $state.raw<FileEntry[]>([]); // 통째로만 바꾼다 (파일이 수천 개여도 하나하나 감싸지 않게)
  let loading = $state(false);
  let selected = $state<Set<string>>(new Set());
  let dragging = $state(false);
  let showHidden = $state(false);
  let chmodTarget = $state<FileEntry | null>(null);
  let root: HTMLDivElement;
  /** 서버 칸 (OS 파일 놓기·칸 사이 끌기의 대상 판정) */
  let remoteEl: HTMLDivElement;
  /** 한 번이라도 목록을 불러왔는지 (다시 연결하면 보던 폴더로 돌아가기 위해) */
  let loadedOnce = false;

  // ── 내 PC 칸 (설정으로 켜고 끔, 모든 SFTP 탭이 같이 따름) ──
  const split = $derived(app.settings.sftp_local_pane !== false);
  let localPane: LocalPane | undefined = $state();
  let localEl: HTMLDivElement | undefined = $state();
  let panesEl: HTMLDivElement;
  const clampRatio = (v: number) => Math.min(0.8, Math.max(0.2, Number.isFinite(v) ? v : 0.5));
  /** 내 PC 칸 너비 비율 (0.2 ~ 0.8) */
  let ratio = $state(clampRatio(Number(localStore.get('sftpSplit')) || 0.5));

  function toggleLocal() {
    app.saveSettings({ ...app.settings, sftp_local_pane: !split }).catch((e) => app.toast(String(e), 'error'));
  }

  /** 가운데 경계선 끌어서 두 칸 너비 조절 (놓으면 저장) */
  function splitDown(e: PointerEvent) {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const box = panesEl.getBoundingClientRect();
    const move = (ev: PointerEvent) => (ratio = clampRatio((ev.clientX - box.left) / box.width));
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      localStore.set('sftpSplit', String(ratio));
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  }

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
  // (키 파일로 접속하는 세션은 비밀번호가 없어도 바로 접속, FTP는 사용자를 비우면 anonymous로 바로 접속,
  //  S3는 Access Key(사용자)와 Secret Key(비밀번호)가 둘 다 있어야 바로 접속)
  function initialCreds(s = tab.session): { user: string; pw: string } | null {
    if (!s) return null;
    if (isS3) return s.username && s.password ? { user: s.username, pw: s.password } : null;
    if (isFtp) return !s.username || s.password ? { user: s.username, pw: s.password ?? '' } : null;
    return s.username && (s.password || s.key_path) ? { user: s.username, pw: s.password ?? '' } : null;
  }
  let creds = $state<{ user: string; pw: string } | null>(initialCreds());

  const join = (dir: string, name: string) => (dir.endsWith('/') ? dir + name : `${dir}/${name}`);
  const parent = (p: string) => {
    const parts = p.split('/').filter(Boolean);
    parts.pop();
    return '/' + parts.join('/');
  };

  // ── 목록 필터 (정렬·선택·키보드는 FileList) ───────────
  const visibleFiles = $derived(showHidden ? files : files.filter((f) => !f.name.startsWith('.')));
  const selectedEntries = $derived(visibleFiles.filter((f) => selected.has(f.path)));

  const pct = (x: Transfer) => (x.total ? Math.min(100, Math.round((x.done / x.total) * 100)) : x.status === 'done' ? 100 : 0);

  // ── 연결 ─────────────────────────────────────────────
  async function connect() {
    // FTP·S3는 다시 연결할 때 세션 편집 내용(암호화 방식·리전·엔드포인트 등)을 반영한다
    const s = isFtp || isS3 ? (app.refreshSession(id) ?? tab.session!) : tab.session!;
    // 세션에 저장된 계정(또는 사용자 비움 = anonymous)이 있으면 고친 사용자·비밀번호도 반영한다
    // (직접 입력해서 접속한 경우에는 저장된 값이 없으므로 입력한 값을 그대로 쓴다)
    if (isFtp || isS3) creds = initialCreds(s) ?? creds;
    if (!creds) return;
    app.setStatus(id, 'connecting');
    try {
      const home = isFtp
        ? await api.connectFtp(id, api.ftpConnectOpts(s, creds.user, creds.pw))
        : isS3
          ? await api.connectS3(id, api.s3ConnectOpts(s, creds.user, creds.pw))
          : await api.connectSftp(id, api.connectOpts(s, creds.user, creds.pw));
      // 접속하는 사이에 탭이 닫혔으면 방금 맺은 연결을 끊는다
      if (disposed) {
        api.disconnectSftp(id).catch(() => {});
        return;
      }
      app.setStatus(id, 'connected');
      // 끊겼다가 다시 연결하면 보던 폴더로 돌아간다 (없어졌으면 홈으로)
      if (!(loadedOnce && path !== home && (await load(path)))) await load(home || '/');
    } catch (e) {
      if (disposed) return;
      // 처음 보는 서버 / 키가 바뀐 서버 → 지문 확인 후 승인하면 다시 접속
      if (api.parseHostKeyError(e)) {
        app.setStatus(id, 'error', t('hostkey.waiting'));
        if ((await app.confirmHostKey(e, tab.session)) && !disposed) return connect();
        if (disposed) return;
        app.setStatus(id, 'error', t('hostkey.rejected'));
        return;
      }
      // FTPS: 처음 보는 / 바뀐 서버 인증서 → 지문 확인 후 승인하면 다시 접속 (비밀번호는 승인 후에만 전송)
      const cert = isFtp ? api.parseFtpCertError(e) : null;
      if (cert) {
        app.setStatus(id, 'error', t('hostkey.waiting'));
        if ((await confirmFtpCert(cert)) && !disposed) return connect();
        return;
      }
      app.setStatus(id, 'error', String(e));
      // FTP 로그인 실패는 530 응답으로 온다 ("AUTH TLS" 미지원 오류를 로그인 실패로 보지 않게 auth는 빼고 본다)
      // S3는 키가 없거나 틀리면 InvalidAccessKeyId / SignatureDoesNotMatch 오류가 온다
      const authFail = isFtp
        ? /\b530\b|login|password/i
        : isS3
          ? /InvalidAccessKeyId|SignatureDoesNotMatch|InvalidClientTokenId/i
          : /auth/i;
      if (authFail.test(String(e)) && !tab.session?.password) creds = null;
    }
  }

  /**
   * FTPS 서버 인증서 승인. true = 저장 완료(다시 접속하면 됨)
   * setStatus: 접속 중이면 거절·실패를 탭 상태로 보여 준다. 전송 중(제어 연결은 살아 있음)이면 false로 탭 상태를 건드리지 않는다
   */
  async function confirmFtpCert(c: { changed: boolean; host: string; port: number; fp: string }, setStatus = true): Promise<boolean> {
    const msg = t(c.changed ? 'ftpcert.changed' : 'ftpcert.unknown', { host: `${c.host}:${c.port}`, fp: c.fp });
    if (!(await app.confirm(msg, c.changed, t(c.changed ? 'hostkey.replace' : 'hostkey.trust')))) {
      if (setStatus && !disposed) app.setStatus(id, 'error', t('hostkey.rejected'));
      return false;
    }
    try {
      await api.trustFtpCert(c.host, c.port, c.fp);
      return true;
    } catch (e) {
      if (disposed) return false;
      if (setStatus) app.setStatus(id, 'error', String(e));
      else app.toast(String(e), 'error');
      return false;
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

  // 목록 요청 순번: 늦게 도착한 예전 응답이 나중 요청의 결과를 덮어쓰지 않게 마지막 요청만 반영한다
  let loadSeq = 0;
  /** 보고 있거나 여는 중인 폴더. 전송이 끝나 새로 고칠 때 쓴다 (path로 하면 그사이 여는 폴더가 취소된다) */
  let going = '/';
  async function load(p: string): Promise<boolean> {
    const seq = ++loadSeq;
    going = p;
    loading = true;
    try {
      const list = await api.sftpListDir(id, p);
      if (seq !== loadSeq) return false;
      const same = p === path;
      files = list;
      path = p;
      pathInput = p;
      loadedOnce = true;
      // 같은 폴더를 새로 고칠 때는 아직 있는 항목의 선택을 유지한다 (전송이 끝나도 고른 것이 풀리지 않게)
      if (same) {
        const still = new Set(list.map((f) => f.path));
        selected = new Set([...selected].filter((x) => still.has(x)));
      } else {
        selected = new Set();
      }
      return true;
    } catch (e) {
      if (seq !== loadSeq) return false;
      fail(e);
      pathInput = going = path;
      return false;
    } finally {
      if (seq === loadSeq) loading = false;
    }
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

  /**
   * job(overwrite): 같은 이름이 있으면 먼저 SFTP_EXISTS 오류가 오고, 사용자가 덮어쓰기를 고르면 다시 보낸다
   * after: 끝난 뒤(성공·실패·취소 모두) 목록 새로 고침 등
   */
  async function runTransfer(x: Transfer, job: (overwrite: boolean) => Promise<api.TransferResult>, after?: () => unknown) {
    try {
      let r: api.TransferResult;
      let overwrite = false;
      for (;;) {
        try {
          r = await job(overwrite);
          break;
        } catch (e) {
          // 목록을 만드는 사이에 탭을 닫았으면 묻지 않는다
          if (disposed) {
            x.status = 'cancelled';
            return;
          }
          // FTPS: 전송마다 새 연결을 맺으므로, 그 사이 서버 인증서가 바뀌면 여기서 처음 알게 된다
          // → 접속할 때처럼 지문을 확인받고, 승인하면 같은 전송을 다시 시작한다
          const cert = isFtp ? api.parseFtpCertError(e) : null;
          if (cert) {
            if (await confirmFtpCert(cert, false)) continue;
            x.status = 'failed';
            x.error = t('hostkey.rejected');
            return;
          }
          const ex = overwrite ? null : api.parseExists(e);
          if (!ex) throw e;
          if (!(await app.confirm(t('sftp.overwrite', { n: ex.count, names: ex.names }), true, t('sftp.overwriteOk')))) {
            x.status = 'cancelled';
            return;
          }
          overwrite = true;
        }
      }
      x.status = 'done';
      x.files_done = r.files;
      app.toast(t(x.upload ? 'sftp.uploaded' : 'sftp.downloaded', { n: r.files, name: x.label }), 'success');
      if (r.skipped) app.toast(t('sftp.skippedItems', { n: r.skipped }), 'error');
    } catch (e) {
      if (api.isCancelled(e)) x.status = 'cancelled';
      else {
        x.status = 'failed';
        x.error = String(e);
        fail(e);
      }
    } finally {
      if (after && !disposed) await after();
    }
  }

  async function upload(localPaths: string[]) {
    if (!localPaths.length) return;
    const label = localPaths.length === 1 ? localPaths[0].split(/[\\/]/).pop()! : t('sftp.nItems', { n: localPaths.length });
    const x = newTransfer(label, true);
    const dir = path;
    await runTransfer(x, (overwrite) => api.sftpUpload(id, x.id, localPaths, dir, overwrite), () => load(going));
  }

  async function pickUpload(folder: boolean) {
    const sel = await open({ multiple: !folder, directory: folder });
    if (sel) await upload(Array.isArray(sel) ? sel : [sel]);
  }

  /**
   * 원격 항목 받기.
   * toLocal: 내 PC 칸이 보이면 그 칸의 현재 폴더로 바로 받는다 (저장 창 없이).
   * 아니면 예전처럼 파일 하나는 저장 창, 그 외는 폴더 선택 창.
   */
  async function download(items: FileEntry[], toLocal = split) {
    if (!items.length) return;
    let localDir: string | undefined;
    let localFile: string | undefined;
    const here = toLocal ? localPane?.currentPath() : '';
    if (here) localDir = here;
    else if (items.length === 1 && !items[0].is_dir) {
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
      (overwrite) =>
        api.sftpDownload({ sessionId: id, transferId: x.id, items: items.map((f) => ({ path: f.path, is_dir: f.is_dir })), localDir, localFile, overwrite }),
      here ? () => localPane?.reload() : undefined,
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
    // S3 맨 위("/")는 버킷 목록이므로 새 폴더 = 새 버킷
    const name = await app.prompt(isS3 && path === '/' ? t('s3.bucketName') : t('sftp.folderName'), '');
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
      // FTP 서버가 SITE CHMOD를 지원하지 않음 (Windows IIS 등)
      if (api.isFtpNoChmod(e)) app.toast(t('ftp.noChmod'), 'error');
      // S3에는 권한 개념이 없다 (목록의 권한이 비어 있어 메뉴도 숨기지만 혹시 오면 알려 준다)
      else if (api.isS3NoChmod(e)) app.toast(t('s3.noChmod'), 'error');
      else fail(e);
    }
  }

  function openEntry(f: FileEntry) {
    if (f.is_dir) load(f.path);
    else download([f]);
  }

  function fileMenu(e: MouseEvent, f: FileEntry, items: FileEntry[]) {
    const many = items.length > 1;
    const menu: MenuItem[] = [];
    if (!many && f.is_dir) menu.push({ label: t('sftp.open'), icon: 'ti-folder-open', action: () => load(f.path) });
    if (split) {
      // 내 PC 칸이 보이면 그 폴더로 바로 받기 + 다른 위치를 고르는 받기
      menu.push({ label: many ? t('sftp.toLocalN', { n: items.length }) : t('sftp.toLocal'), icon: 'ti-download', action: () => download(items, true) });
      menu.push({ label: t('sftp.downloadAs'), icon: 'ti-folder-down', action: () => download(items, false) });
    } else {
      menu.push({ label: many ? t('sftp.downloadN', { n: items.length }) : t('sftp.download'), icon: 'ti-download', action: () => download(items) });
    }
    menu.push({ divider: true });
    if (!many) {
      menu.push({ label: t('menu.rename'), icon: 'ti-edit', action: () => rename(f) });
      // 링크의 권한(lrwxrwxrwx)은 의미가 없고, 바꾸면 링크 대상에 적용되므로 메뉴를 숨긴다
      // 권한 정보가 없는 항목(FTP의 DOS 형식 LIST, UNIX.mode 없는 MLSD)은 현재 권한을 모르므로
      // 000에서 시작해 기존 권한을 모두 지워 버리지 않게 메뉴를 숨긴다
      if (!isS3 && f.permissions && !f.permissions.startsWith('l')) menu.push({ label: t('sftp.chmod'), icon: 'ti-lock-cog', action: () => (chmodTarget = f) });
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

  // ── 칸 사이 끌어 놓기 (포인터 이벤트) ─────────────────
  // HTML5 끌어 놓기는 Tauri의 OS 파일 놓기 처리와 겹쳐 Windows에서 불안정하므로 직접 구현한다
  type Side = 'local' | 'remote';
  let press: { src: Side; x: number; y: number; pick: () => number } | null = null;
  let drag = $state<{ src: Side; n: number; x: number; y: number; over: Side | null } | null>(null);

  function startPress(e: PointerEvent, src: Side, pick: () => number) {
    if (e.button !== 0 || !split) return;
    endPress();
    press = { src, x: e.clientX, y: e.clientY, pick };
    window.addEventListener('pointermove', dragMove);
    window.addEventListener('pointerup', dragUp);
    window.addEventListener('pointercancel', endPress);
    // 창 밖에서 버튼을 놓으면 pointerup이 오지 않으므로 창이 포커스를 잃으면 끌기를 취소한다
    window.addEventListener('blur', endPress);
    window.addEventListener('keydown', dragKey, true);
  }

  function endPress() {
    press = null;
    drag = null;
    window.removeEventListener('pointermove', dragMove);
    window.removeEventListener('pointerup', dragUp);
    window.removeEventListener('pointercancel', endPress);
    window.removeEventListener('blur', endPress);
    window.removeEventListener('keydown', dragKey, true);
  }

  const within = (el: HTMLElement | undefined, x: number, y: number) => {
    if (!el) return false;
    const r = el.getBoundingClientRect();
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  };

  /** 놓을 수 있는 반대쪽 칸 (서버 쪽은 연결돼 있을 때만) */
  function targetAt(src: Side, x: number, y: number): Side | null {
    if (src === 'remote' && split && within(localEl, x, y)) return 'local';
    if (src === 'local' && tab.status === 'connected' && within(remoteEl, x, y)) return 'remote';
    return null;
  }

  function dragMove(e: PointerEvent) {
    if (!press) return;
    // 왼쪽 버튼이 이미 떼어져 있으면(창 밖에서 놓음) 끌기를 취소한다. 다음 클릭이 전송을 일으키지 않게
    if ((e.buttons & 1) === 0) return endPress();
    if (!drag) {
      // 5px 넘게 움직여야 끌기로 본다 (그냥 누르면 클릭으로 선택)
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < 5) return;
      const n = press.pick();
      if (!n) return endPress();
      drag = { src: press.src, n, x: e.clientX, y: e.clientY, over: null };
    }
    drag.x = e.clientX;
    drag.y = e.clientY;
    drag.over = targetAt(drag.src, e.clientX, e.clientY);
  }

  function dragUp() {
    const d = drag;
    endPress();
    if (!d) return;
    // 끌기를 마친 자리에서 이어지는 클릭이 선택을 바꾸지 않게 한 번 막는다
    const stop = (ev: Event) => {
      ev.stopPropagation();
      ev.preventDefault();
    };
    window.addEventListener('click', stop, true);
    setTimeout(() => window.removeEventListener('click', stop, true), 100);
    if (d.over === 'remote') upload(localPane?.selectedPaths() ?? []);
    else if (d.over === 'local') download(selectedEntries, true);
  }

  function dragKey(e: KeyboardEvent) {
    if (e.key !== 'Escape' || !drag) return;
    e.preventDefault();
    e.stopPropagation();
    endPress();
  }

  /** 서버 칸 행을 누름: 끌기를 시작하면 누른 행이 선택에 없을 때 그 행만 고른다 */
  function pressRemote(e: PointerEvent, f: FileEntry) {
    startPress(e, 'remote', () => {
      if (tab.status !== 'connected') return 0;
      if (!selected.has(f.path)) selected = new Set([f.path]);
      return selectedEntries.length;
    });
  }

  let disposed = false;

  onMount(() => {
    connect();
    app.moving.set(id, () => transfers.filter((x) => x.status === 'running').map((x) => ({ upload: x.upload, label: x.label, percent: pct(x) })));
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
    // 놓은 위치가 이 SFTP 칸의 서버 쪽일 때만 받는다 (내 PC 칸, 분할 화면의 다른 칸, 사이드바에 놓으면 무시)
    const inside = (pos: { x: number; y: number }) =>
      within(split ? remoteEl : root, pos.x / window.devicePixelRatio, pos.y / window.devicePixelRatio);
    getCurrentWebview()
      .onDragDropEvent((ev) => {
        const p = ev.payload;
        if (p.type === 'leave') {
          dragging = false;
          return;
        }
        const ok = visible && tab.status === 'connected' && !modalOpen() && inside(p.position);
        if (p.type === 'over' || p.type === 'enter') dragging = ok;
        else if (p.type === 'drop') {
          dragging = false;
          if (ok && p.paths?.length) upload(p.paths);
        }
      })
      .then((u) => (disposed ? u() : (unlisten = u)));
    return () => {
      disposed = true;
      app.moving.delete(id);
      endPress();
      unlisten?.();
      unlistenProgress?.();
      for (const x of transfers) if (x.status === 'running') api.sftpCancel(x.id).catch(() => {});
      api.disconnectSftp(id).catch(() => {});
    };
  });
</script>

<div class="sftp" class:moving={!!drag} bind:this={root}>
  <div class="panes" bind:this={panesEl}>
    {#if split}
      <div class="side local" style:width="{ratio * 100}%" bind:this={localEl}>
        <LocalPane
          bind:this={localPane}
          canSend={tab.status === 'connected'}
          dropActive={drag?.over === 'local'}
          onsend={upload}
          onpress={(e, pick) => startPress(e, 'local', pick)}
        />
      </div>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="splitter" onpointerdown={splitDown}></div>
    {/if}

    <div class="side remote" bind:this={remoteEl}>
      <div class="bar">
        <button class="icon-btn" class:on={split} title={split ? t('sftp.hideLocal') : t('sftp.showLocal')} onclick={toggleLocal}>
          <i class="ti ti-layout-sidebar"></i>
        </button>
        {#if split}<span class="title"><i class="ti {isS3 ? 'ti-bucket' : 'ti-server'}"></i>{t('sftp.remotePane')}</span>{/if}
        <button class="icon-btn" title={t('sftp.up')} onclick={() => load(parent(path))} disabled={path === '/'}><i class="ti ti-arrow-up"></i></button>
        <button class="icon-btn" title={t('sftp.refresh')} onclick={() => load(path)}><i class="ti ti-refresh"></i></button>
        <div class="path">
          <i class="ti ti-folder"></i>
          <input bind:value={pathInput} spellcheck="false" onkeydown={(e) => e.key === 'Enter' && !e.isComposing && load(pathInput.trim() || '/')} />
        </div>
        <button class="icon-btn" class:on={showHidden} title={showHidden ? t('sftp.hideHidden') : t('sftp.showHidden')} onclick={() => (showHidden = !showHidden)}>
          <i class="ti {showHidden ? 'ti-eye' : 'ti-eye-off'}"></i>
        </button>
        {#if split}
          <button class="icon-btn" title={t('sftp.newFolder')} onclick={mkdir}><i class="ti ti-folder-plus"></i></button>
          <button class="btn small" disabled={!selectedEntries.length} title={t('sftp.toLocal')} onclick={() => download(selectedEntries, true)}>
            <i class="ti ti-arrow-left"></i>{t('sftp.recvLeft')}{selectedEntries.length > 1 ? ` (${selectedEntries.length})` : ''}
          </button>
        {:else}
          <button class="btn small" onclick={mkdir}><i class="ti ti-folder-plus"></i>{t('sftp.newFolder')}</button>
          <button class="btn small" onclick={() => pickUpload(false)}><i class="ti ti-upload"></i>{t('sftp.upload')}</button>
          <button class="btn small" onclick={() => pickUpload(true)}><i class="ti ti-folder-up"></i>{t('sftp.uploadFolder')}</button>
          <button class="btn small" disabled={!selectedEntries.length} onclick={() => download(selectedEntries)}>
            <i class="ti ti-download"></i>{t('sftp.download')}{selectedEntries.length > 1 ? ` (${selectedEntries.length})` : ''}
          </button>
        {/if}
      </div>

      <FileList
        entries={visibleFiles}
        bind:selected
        showUp={path !== '/'}
        showPerm={!isS3}
        compact={split}
        showEmpty={!loading && tab.status === 'connected'}
        dropActive={drag?.over === 'remote'}
        onopen={openEntry}
        onup={() => load(parent(path))}
        onrefresh={() => load(path)}
        onrename={rename}
        ondelete={remove}
        onmenu={fileMenu}
        onbgmenu={bgMenu}
        onpress={pressRemote}
      />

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
    </div>
  </div>

  {#if transfers.length}
    <div class="xfers">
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
              <span class="xinfo">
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

  {#if chmodTarget}
    <ChmodDialog name={chmodTarget.name} permissions={chmodTarget.permissions} onclose={() => (chmodTarget = null)} onapply={chmod} />
  {/if}
  {#if drag}
    <div class="ghost" style:left="{drag.x + 14}px" style:top="{drag.y + 12}px">
      <i class="ti {drag.src === 'local' ? 'ti-upload' : 'ti-download'}"></i>{t('sftp.nItems', { n: drag.n })}
    </div>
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
    min-width: 120px;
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
    min-width: 0;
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
  /* 두 칸 (왼쪽 내 PC, 오른쪽 서버) */
  .panes {
    flex: 1;
    display: flex;
    min-height: 0;
  }
  .side {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    position: relative;
  }
  .side.local {
    flex: none;
  }
  .side.remote {
    flex: 1;
  }
  .splitter {
    flex: none;
    width: 5px;
    cursor: col-resize;
    background: var(--border);
    background-clip: content-box;
    padding: 0 2px;
    margin: 0 -2px;
    z-index: 2;
    touch-action: none;
  }
  .splitter:hover {
    background-color: var(--accent);
    padding: 0 1px;
  }
  .title {
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 12px;
    color: var(--text-dim);
    margin-right: 4px;
    white-space: nowrap;
  }
  .icon-btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .sftp.moving,
  .sftp.moving :global(*) {
    cursor: grabbing !important;
  }
  /* 칸 사이 끌기 중 마우스를 따라다니는 표시 */
  .ghost {
    position: fixed;
    z-index: 1000;
    pointer-events: none;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 10px;
    font-size: 12px;
    color: var(--text-strong);
    background: var(--bg-bar);
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    box-shadow: 0 4px 14px rgba(0, 0, 0, 0.25);
    white-space: nowrap;
  }
  .ghost i {
    color: var(--accent);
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
