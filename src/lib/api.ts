// Rust(Tauri) 명령 호출을 한곳에 모은 래퍼
import { Channel, invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { ChangedKey } from './hostkey';
import type { AppSettings, FileEntry, Folder, LocalEntry, LocalShell, MonitorData, RdpOptions, Session, ShellInfo } from './types';

// ── 세션 / 폴더 / 설정 ─────────────────────────────
export const getSessions = () => invoke<Session[]>('get_sessions');
export const saveSession = (session: Session) => invoke<Session>('save_session', { session });
/** 여러 세션을 한 번에 저장 (파일은 한 번만 씀) */
export const saveSessions = (sessions: Session[]) => invoke<void>('save_sessions', { sessions });
export const deleteSession = (id: string) => invoke<boolean>('delete_session', { id });
export const deleteSessions = (ids: string[]) => invoke<void>('delete_sessions', { ids });
/** sessions.json을 다 읽지 못했을 때의 안내 (한 번만) */
export const takeLoadWarning = () => invoke<string | null>('take_load_warning');
export const getFolders = () => invoke<Folder[]>('get_folders');
export const saveFolder = (folder: Folder) => invoke<Folder>('save_folder', { folder });
export const deleteFolder = (id: string) => invoke<boolean>('delete_folder', { id });
export const getSettings = () => invoke<AppSettings>('get_settings');
export const saveSettings = (settings: AppSettings) => invoke<void>('save_settings', { settings });

// ── SSH 접속 정보 (SFTP·모니터링용, Rust ssh_client::ConnectOpts) ──
export interface ConnectOpts {
  host: string;
  port: number;
  username: string;
  password: string;
  key_path: string;
  jump_host: string;
  jump_password: string;
}

export function connectOpts(s: Session, username: string, password: string): ConnectOpts {
  return {
    host: s.host,
    port: s.port,
    username,
    password,
    key_path: s.key_path ?? '',
    jump_host: s.jump_host ?? '',
    jump_password: s.jump_password ?? '',
  };
}

/** 서버 신원 확인 오류: "HOSTKEY_UNKNOWN|host|port|fingerprint|종류" / "HOSTKEY_CHANGED|..." */
export function parseHostKeyError(e: unknown): { changed: boolean; host: string; port: number; fp: string; algo: string } | null {
  const m = String(e).match(/HOSTKEY_(UNKNOWN|CHANGED)\|([^|]+)\|(\d+)\|([^|\s]+)\|(\S+)/);
  return m ? { changed: m[1] === 'CHANGED', host: m[2], port: Number(m[3]), fp: m[4], algo: m[5] } : null;
}
/** 사용자가 승인한 서버 키를 ~/.ssh/known_hosts에 등록 */
export const trustHostKey = (host: string, port: number, fingerprint: string) =>
  invoke<void>('trust_host_key', { host, port, fingerprint });

/** 저장돼 있던 서버 키 (known_hosts의 한 줄) */
export interface SavedKey {
  file: string;
  line: number;
  algo: string;
  fp: string;
}
export const hostKeySaved = (host: string, port: number) => invoke<SavedKey[]>('host_key_saved', { host, port });

// ── 바뀐 서버 키로 SSH 터미널이 멈췄을 때 (Rust host_key.rs) ──
export interface KeyRequest extends ChangedKey {
  host: string;
  port: number;
  username: string;
  jump_host: string;
}
/** 어느 서버의 키인지, 저장된 키는 무엇인지. 이 세션의 서버가 아니면 'HOSTKEY_ELSEWHERE' 오류 */
export const hostKeyInfo = (request: KeyRequest) =>
  invoke<{ server: string; jump: boolean; in_tab: boolean; fixed: boolean; old: SavedKey[]; kept: number }>('host_key_info', { request });
/** 탭 안에서 다시 접속하며 확인할 때 쓰는 임시 known_hosts와, ssh에 더 줄 인자 */
export const hostKeyTemp = (algo: string) => invoke<{ id: string; args: string[] }>('host_key_temp', { algo });
/** 서버의 키를 다시 받아(temp가 있으면 탭 안에서 받은 것으로) 확인한 지문과 같으면 바꾼다. 반환값: 지운 줄 수 */
export const hostKeyReplace = (request: KeyRequest, temp?: string) => invoke<number>('host_key_replace', { request, temp });

// ── 터미널 (로컬 셸 / 시스템 ssh) ─────────────────
export const defaultShell = () => invoke<ShellInfo>('default_shell');
/** 이 PC에 있는 로컬 셸 목록 (PowerShell·cmd·Git Bash·WSL 배포판 / $SHELL·/etc/shells) */
// incomplete: WSL 조회가 시간 안에 끝나지 않아 WSL 항목이 빠졌을 수 있다
export const listShells = () => invoke<{ shells: LocalShell[]; incomplete: boolean }>('list_shells');
/** 저장된 셸 id 하나를 실행 정보로 바꾼다 (전체 목록을 기다리지 않는다). 없으면 null */
export const resolveShell = (id: string) => invoke<LocalShell | null>('resolve_shell', { id });

/** AI 도구를 켜는 명령 (Rust ai::ai_command). spawnPty에 프로젝트 폴더(cwd)와 함께 넘긴다 */
export const aiCommand = (options: { tool: string; dir: string; start: string; remote: boolean; name: string; missing: string }) =>
  invoke<ShellInfo>('ai_command', { options });
/** 프로젝트 폴더가 있는지 확인한다. 없으면 "AI_NO_FOLDER|경로" 오류 */
export const checkProjectDir = (path: string) => invoke<void>('check_project_dir', { path });

/** PTY 실행. 출력은 onOutput으로 원본 바이트 그대로 받는다 (Tauri Channel) */
export function spawnPty(
  opts: {
    sessionId: string;
    command: string;
    args: string[];
    rows: number;
    cols: number;
    host?: string;
    username?: string;
    port?: number;
    /** AI 세션의 프로젝트 폴더 (없으면 홈 폴더) */
    cwd?: string;
  },
  onOutput: (data: Uint8Array) => void,
) {
  const output = new Channel<ArrayBuffer>();
  output.onmessage = (buf) => onOutput(new Uint8Array(buf));
  return invoke<void>('spawn_pty', { ...opts, output });
}

const encoder = new TextEncoder();
export const writePty = (sessionId: string, data: string) =>
  invoke<void>('write_pty', { sessionId, data: Array.from(encoder.encode(data)) });
export const resizePty = (sessionId: string, rows: number, cols: number) =>
  invoke<void>('resize_pty', { sessionId, rows, cols });
export const closePty = (sessionId: string) => invoke<void>('close_pty', { sessionId });
export const enableLogWriting = (sessionId: string) =>
  invoke<void>('enable_ssh_log_writing', { sessionId });

export const onPtyExit = (sessionId: string, cb: () => void): Promise<UnlistenFn> =>
  listen<void>(`pty-exit-${sessionId}`, () => cb());

// ── SFTP ───────────────────────────────────────────
/** 반환값: 시작 폴더(원격 홈 디렉터리) */
export const connectSftp = (sessionId: string, opts: ConnectOpts) => invoke<string>('connect_sftp', { sessionId, opts });

// ── FTP (파일 작업은 위의 sftp* 명령을 그대로 쓴다. Rust가 세션 종류에 따라 나눠 처리) ──
/** Rust ftp_client::FtpConnectOpts */
export interface FtpConnectOpts {
  host: string;
  port: number;
  /** 비우면 anonymous */
  username: string;
  password: string;
  /** '' / 'none' = 암호화 안 함, 'explicit' = AUTH TLS, 'implicit' = 암묵적 TLS */
  security: string;
  /** 액티브 모드 (기본은 패시브) */
  active: boolean;
}
export function ftpConnectOpts(s: Session, username: string, password: string): FtpConnectOpts {
  return { host: s.host, port: s.port, username, password, security: s.ftp_security ?? '', active: !!s.ftp_active };
}
/** 반환값: 시작 폴더 (서버의 현재 폴더) */
export const connectFtp = (sessionId: string, opts: FtpConnectOpts) => invoke<string>('connect_ftp', { sessionId, opts });
/** 사용자가 승인한 FTPS 서버 인증서 지문을 저장 (Rust가 받은 지문과 같을 때만) */
export const trustFtpCert = (host: string, port: number, fingerprint: string) =>
  invoke<void>('trust_ftp_cert', { host, port, fingerprint });
/** FTPS 인증서 확인 오류: "FTPCERT_UNKNOWN|host|port|fingerprint" / "FTPCERT_CHANGED|..." */
export function parseFtpCertError(e: unknown): { changed: boolean; host: string; port: number; fp: string } | null {
  const m = String(e).match(/FTPCERT_(UNKNOWN|CHANGED)\|([^|]+)\|(\d+)\|([0-9A-Fa-f:]+)/);
  return m ? { changed: m[1] === 'CHANGED', host: m[2], port: Number(m[3]), fp: m[4] } : null;
}
/** 서버가 SITE CHMOD를 지원하지 않음 */
export const isFtpNoChmod = (e: unknown) => String(e).includes('FTP_NO_CHMOD');

// ── S3 (파일 작업은 위의 sftp* 명령을 그대로 쓴다. Rust가 세션 종류에 따라 나눠 처리) ──
/** Rust S3ConnectOpts */
export interface S3ConnectOpts {
  access_key: string;
  secret_key: string;
  /** 비우면 us-east-1 */
  region: string;
  /** 비우면 AWS, 아니면 전체 주소 (https://minio.example.com:9000) */
  endpoint: string;
  /** 경로 방식 주소 강제 */
  path_style: boolean;
  /** 시작 버킷 (비우면 버킷 목록) */
  bucket: string;
}
export function s3ConnectOpts(s: Session, accessKey: string, secretKey: string): S3ConnectOpts {
  return {
    access_key: accessKey,
    // 붙여 넣을 때 딸려 오는 앞뒤 공백·줄바꿈 제거 (S3 Secret Key에는 공백이 없다)
    secret_key: secretKey.trim(),
    region: (s.s3_region ?? '').trim(),
    endpoint: (s.s3_endpoint ?? '').trim(),
    path_style: !!s.s3_path_style,
    bucket: (s.s3_bucket ?? '').trim(),
  };
}
/** 반환값: 시작 경로 ("/" = 버킷 목록, "/버킷/") */
export const connectS3 = (sessionId: string, opts: S3ConnectOpts) => invoke<string>('connect_s3', { sessionId, opts });
/** S3에는 권한(chmod) 개념이 없음 */
export const isS3NoChmod = (e: unknown) => String(e).includes('S3_NO_CHMOD');

export interface SftpProgress {
  session_id: string;
  transfer_id: string;
  /** 지금 전송 중인 파일 */
  name: string;
  /** 전체 바이트 기준 */
  done: number;
  total: number;
  files_done: number;
  files_total: number;
  upload: boolean;
}
export interface TransferResult {
  files: number;
  bytes: number;
  /** 읽을 수 없어서 건너뛴 항목 수 */
  skipped: number;
}
/** 같은 이름이 있어서 전송하지 않음: "SFTP_EXISTS|개수|이름들" */
export function parseExists(e: unknown): { count: number; names: string } | null {
  const m = String(e).match(/SFTP_EXISTS\|(\d+)\|(.*)$/s);
  return m ? { count: Number(m[1]), names: m[2] } : null;
}
export const onSftpProgress = (cb: (p: SftpProgress) => void) =>
  listen<SftpProgress>('sftp-progress', (e) => cb(e.payload));
/** 연결이 끊겨 다시 접속해야 하는 오류인지 (Rust sftp.rs의 접두어) */
export const isSftpLost = (e: unknown) => String(e).includes('SFTP_DISCONNECTED');
export const sftpListDir = (sessionId: string, path: string) =>
  invoke<FileEntry[]>('sftp_list_dir', { sessionId, path });
/** 원격 파일·폴더 받기. 파일 하나면 localFile(다른 이름으로 저장), 그 외 localDir 아래로 */
export const sftpDownload = (opts: {
  sessionId: string;
  transferId: string;
  items: { path: string; is_dir: boolean }[];
  localDir?: string;
  localFile?: string;
  /** false면 같은 이름이 있을 때 보내지 않고 SFTP_EXISTS 오류 */
  overwrite: boolean;
}) => invoke<TransferResult>('sftp_download', opts);
/** 로컬 파일·폴더를 원격 폴더로 올리기 (폴더는 통째로) */
export const sftpUpload = (sessionId: string, transferId: string, localPaths: string[], remoteDir: string, overwrite: boolean) =>
  invoke<TransferResult>('sftp_upload', { sessionId, transferId, localPaths, remoteDir, overwrite });
export const sftpCancel = (transferId: string) => invoke<void>('sftp_cancel', { transferId });
export const sftpChmod = (sessionId: string, path: string, mode: number) =>
  invoke<void>('sftp_chmod', { sessionId, path, mode });
export const isCancelled = (e: unknown) => String(e).includes('CANCELLED');
export const sftpDelete = (sessionId: string, path: string, isDir: boolean) =>
  invoke<void>('sftp_delete', { sessionId, path, isDir });
export const sftpMkdir = (sessionId: string, path: string) => invoke<void>('sftp_mkdir', { sessionId, path });
export const sftpRename = (sessionId: string, oldPath: string, newPath: string) =>
  invoke<void>('sftp_rename', { sessionId, oldPath, newPath });
export const disconnectSftp = (sessionId: string) => invoke<void>('disconnect_sftp', { sessionId });

// ── 내 PC 파일 (SFTP 탭 왼쪽 칸, Rust local_fs.rs) ──
// 로컬 경로는 화면에서 직접 붙이지 않고 Rust가 돌려준 전체 경로를 그대로 쓴다
export const localHome = () => invoke<string>('local_home');
export const localListDir = (path: string) => invoke<LocalEntry[]>('local_list_dir', { path });
/** 상위 폴더 (루트면 null) */
export const localParent = (path: string) => invoke<string | null>('local_parent', { path });
/** Windows: 있는 드라이브 목록 ("C:\\" 등), 그 외: ["/"] */
export const localRoots = () => invoke<string[]>('local_roots');
/** dir 아래에 새 폴더. 반환값: 만든 폴더의 전체 경로 */
export const localMkdir = (dir: string, name: string) => invoke<string>('local_mkdir', { dir, name });
/** 같은 폴더 안에서 이름 바꾸기. 반환값: 새 전체 경로 */
export const localRename = (path: string, newName: string) => invoke<string>('local_rename', { path, newName });

// ── VNC / RDP ─────────────────────────────────────
/** RDP·VNC 중계용 로컬 WebSocket 접속 정보. 주소는 wsUrl()로 만든다 (토큰이 맞아야 Rust가 받아 줌) */
export interface WsEndpoint {
  port: number;
  token: string;
}
export const wsUrl = (e: WsEndpoint) => `ws://127.0.0.1:${e.port}/${e.token}`;

export const startVncProxy = (sessionId: string, host: string, port: number) =>
  invoke<WsEndpoint>('start_vnc_proxy', { sessionId, host, port });
export const stopVncProxy = (sessionId: string) => invoke<void>('stop_vnc_proxy', { sessionId });
/** 반환값: 화면 데이터를 받을 로컬 WebSocket 접속 정보 */
export const startRdpSession = (opts: {
  targetHost: string;
  targetPort: number;
  username: string;
  password: string;
  width: number;
  height: number;
  options: RdpOptions;
}) => invoke<WsEndpoint>('start_rdp_session', opts);

// ── 서버 모니터링 (Linux /proc 기반) ──────────────
export const startMonitor = (sessionId: string, opts: ConnectOpts) => invoke<void>('start_monitor', { sessionId, opts });
export const stopMonitor = (sessionId: string) => invoke<void>('stop_monitor', { sessionId });
export const onMonitorData = (cb: (d: MonitorData) => void) =>
  listen<MonitorData>('monitor-data', (e) => cb(e.payload));
/** 모니터링이 멈춤 (끊김, Linux가 아닌 서버 등) → 상태바 값을 지운다 */
export const onMonitorStopped = (cb: (sessionId: string) => void) =>
  listen<string>('monitor-stopped', (e) => cb(e.payload));
/** 로그 파일을 만들거나 쓰지 못함 */
export const onLogError = (cb: (message: string) => void) => listen<string>('log-error', (e) => cb(e.payload));

// ── 종료 확인 (Rust quit.rs) ──────────────────────
/** 앱을 끄면 끊길 것이 있는지 미리 알린다. key: 키(⌘Q, Alt+F4)로 끌 때 물을지, click: 창의 닫기 단추나 메뉴로 끌 때 물을지 */
export const quitGuard = (key: boolean, click: boolean) => invoke<void>('quit_guard', { key, click });
/** 끄려고 해서 물어봐야 한다. key: 키로 끄려 한 것 */
export const onQuitRequest = (cb: (key: boolean) => void) => listen<boolean>('quit-request', (e) => cb(e.payload));
/** 화면이 멎어 운영체제의 창으로 물었고, 거기서 취소했다 */
export const onQuitCancel = (cb: () => void) => listen('quit-cancel', cb);
/** 묻는 창이 떴다 (알리지 않으면 화면이 멎은 것으로 보고 운영체제의 창으로 묻는다) */
export const quitSeen = () => invoke<void>('quit_seen');
export const quitApp = () => invoke<void>('quit_app');

// ── 세션 내보내기 / 불러오기 ──────────────────────
export interface ImportResult {
  added: number;
  skipped: number;
  invalid: number;
  folders_added: number;
}
/** 반환값: 내보낸 세션 수 */
export const exportSessions = (path: string, includePasswords: boolean) =>
  invoke<number>('export_sessions', { path, includePasswords });
/** 다른 앱에서 찾은 세션 (Rust import/mod.rs) */
export interface ImportItem {
  session: Session;
  folder: string[];
  /** 화면에 보일 종류. 앱에 없는 종류(Telnet 등)도 있다 */
  kind: string;
  aliases: string[];
  /** 주의할 것과 가져올 수 없는 까닭: [종류, 덧붙일 값]. 글은 i18n의 imp.n_…, imp.b_… */
  notes: [string, string][];
  blocked: [string, string] | null;
  have: boolean;
  same: string;
  checked: boolean;
}
export interface ImportSource {
  app: 'ssh' | 'putty' | 'kitty' | 'moba';
  place: string;
  items: ImportItem[];
  missing: string[];
  bad_lines: number;
  secrets: number;
}
export const importFind = () => invoke<ImportSource[]>('import_find');
export const importRead = (path: string) => invoke<ImportSource[]>('import_read', { path });
export const importAdd = (items: { session: Session; folder: string[] }[], into: string, newFolder: string) => invoke<ImportResult>('import_add', { items, into, newFolder });
export const importSessions = (path: string) => invoke<ImportResult>('import_sessions', { path });

// ── 기타 ──────────────────────────────────────────
/** dir: 설정 창에서 고쳤지만 아직 저장하지 않은 폴더 */
export const openLogDirectory = (kind: 'ssh' | 'sftp', dir?: string) => invoke<string>('open_log_directory', { kind, dir });
export const openNotices = () => invoke<void>('open_notices');
/** 링크를 기본 브라우저로 열기 (http·https만) */
export const openUrl = (url: string) => invoke<void>('open_url', { url });
/** 이 PC의 시간대를 Rust에 알린다 (로그 파일 이름·SFTP 수정 시각용, 분 단위) */
export const setUtcOffset = () => invoke<void>('set_utc_offset', { minutes: -new Date().getTimezoneOffset() });
export const trustRdpCert = (host: string, port: number, fingerprint: string) =>
  invoke<void>('trust_rdp_cert', { host, port, fingerprint });
/** RDP 인증서 확인 오류: "RDPCERT_UNKNOWN|host|port|fingerprint" / "RDPCERT_CHANGED|..." */
export function parseRdpCertError(e: unknown): { changed: boolean; host: string; port: number; fp: string } | null {
  const m = String(e).match(/RDPCERT_(UNKNOWN|CHANGED)\|([^|]+)\|(\d+)\|([0-9A-F:]+)/);
  return m ? { changed: m[1] === 'CHANGED', host: m[2], port: Number(m[3]), fp: m[4] } : null;
}

// ── 클립보드 (웹뷰 권한 창 없이 Rust에서 직접) ──────
export const clipboardRead = () => invoke<string>('clipboard_read');
export const clipboardWrite = (text: string) => invoke<void>('clipboard_write', { text });
/** 클립보드의 파일·폴더 경로 (파일을 복사한 게 아니면 빈 목록)와 클립보드 일련번호(새로 복사할 때마다 바뀜) */
export const clipboardFiles = () => invoke<{ serial: number; files: string[] }>('clipboard_files');
/** 다운로드 폴더를 RDP 원격에서 받은 항목을 고른 채로 열기 */
export const openRdpClipFolder = () => invoke<void>('open_rdp_clip_folder');

// ── 접속 전 확인 ──────────────────────────────────
/** 서버 포트에 TCP 연결이 되는지 확인 (안 되면 오류 문자열로 reject) */
export const checkTcp = (host: string, port: number, jump?: string) => invoke<void>('check_tcp', { host, port, jump });
