// Rust 백엔드와 주고받는 데이터 형식 (src-tauri/src/session.rs 등과 맞춰야 함)

export type SessionType = 'SSH' | 'SFTP' | 'FTP' | 'S3' | 'VNC' | 'RDP';

export interface Session {
  id: string;
  name: string;
  session_type: SessionType;
  host: string;
  port: number;
  username: string;
  password: string;
  folder: string;
  order: number;
  /** RDP 전용 설정 (예전 세션에는 없을 수 있음) */
  rdp?: RdpOptions;
  /** SSH: 서버의 tmux 세션에 붙기 */
  tmux?: boolean;
  /** tmux 세션 이름 (비우면 seonterm) */
  tmux_session?: string;
  /** 개인 키 파일 경로 (SSH·SFTP) */
  key_path?: string;
  /** 점프 호스트 "user@host:port" (SSH·SFTP) */
  jump_host?: string;
  /** 점프 호스트 비밀번호 (SFTP·모니터링용) */
  jump_password?: string;
  /** 사이드바 즐겨찾기 */
  favorite?: boolean;
  /** FTP 암호화: '' 또는 'none' = 암호화 안 함, 'explicit' = 명시적 FTPS(AUTH TLS), 'implicit' = 암묵적 FTPS */
  ftp_security?: string;
  /** FTP 액티브 모드 (기본은 패시브) */
  ftp_active?: boolean;
  /** S3 리전 (비우면 us-east-1). S3 세션은 username = Access Key ID, password = Secret Access Key */
  s3_region?: string;
  /** S3 호환 저장소 주소 (예: https://minio.example.com:9000). 비우면 AWS (https://s3.<리전>.amazonaws.com) */
  s3_endpoint?: string;
  /** 경로 방식 주소(https://호스트/버킷/키) 강제. 직접 입력한 주소는 기본으로 켠다 */
  s3_path_style?: boolean;
  /** 접속하면 바로 열 버킷 (선택, 버킷 목록 권한이 없는 키에 필요) */
  s3_bucket?: string;
  /** SSH 포트 포워딩 (접속할 때 -L / -R / -D 로 적용, 예전 세션에는 없을 수 있음) */
  forwards?: PortForward[];
}

/** SSH 포트 포워딩 하나 (src-tauri/src/session.rs의 PortForward와 맞춤) */
export interface PortForward {
  /** 'L' = 로컬, 'R' = 원격, 'D' = 동적 SOCKS */
  kind: 'L' | 'R' | 'D';
  /** 묶을 주소 ('' = 기본값, 보통 localhost) */
  bind: string;
  /** 듣는 포트 */
  port: number;
  /** 목적지 호스트 (D는 '') */
  dest_host: string;
  /** 목적지 포트 (D는 0) */
  dest_port: number;
}

export interface RdpOptions {
  /** 'fit' = 창 크기에 맞춤, 'custom' = 직접 입력, 그 외 '1920x1080' 형식 */
  resolution: string;
  width: number;
  height: number;
  domain: string;
  wallpaper: boolean;
  themes: boolean;
  animations: boolean;
  font_smoothing: boolean;
  /** 느린 회선용 손실 압축 */
  low_bandwidth?: boolean;
  /** 초당 최대 화면 수 (30 / 40 / 60) */
  fps?: number;
  /** RemoteFX 코덱으로 받기 */
  remotefx?: boolean;
  /** 마우스 커서를 내 PC에서 그리기 */
  local_cursor?: boolean;
}

export const DEFAULT_RDP: RdpOptions = {
  resolution: 'fit',
  width: 1600,
  height: 900,
  domain: '',
  wallpaper: false,
  themes: true,
  animations: false,
  font_smoothing: true,
  low_bandwidth: false,
  fps: 30,
  remotefx: false,
  local_cursor: true,
};

export interface Folder {
  id: string;
  name: string;
  /** 상위 폴더 id ('' = 최상위) */
  parent?: string;
  /** 같은 상위 폴더 안에서의 순서 (0 = 이름순으로 뒤에) */
  order?: number;
}

export interface AppSettings {
  font_family: string;
  font_size: number;
  enable_ssh_log: boolean;
  ssh_log_directory: string;
  enable_sftp_log: boolean;
  sftp_log_directory: string;
  ssh_log_filename_format: string;
  sftp_log_filename_format: string;
  language: string;
  /** 터미널 키워드 색 강조 */
  highlight_keywords: boolean;
  /** 다음 실행 때 탭 복원 */
  restore_tabs: boolean;
  /** 'dark' | 'light' | 'system' */
  theme: string;
  /** 탭 위치: 'top' | 'left' | 'right' */
  tab_position: string;
  /** 동작 이름 → 'Ctrl+Shift+N' (없으면 기본값) */
  shortcuts: Record<string, string>;
  /** 터미널 출력 최대 줄 수 */
  scrollback: number;
  /** macOS: Option 키를 Meta(ESC 접두)로 보내기 */
  mac_option_meta: boolean;
  /** SFTP 탭에서 왼쪽에 내 PC 파일 함께 보기 */
  sftp_local_pane: boolean;
  /** 로컬 터미널 기본 셸 id (LocalShell.id). 빈 문자열이면 OS 기본 셸 */
  default_shell: string;
}

export interface FileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified: string;
  permissions: string;
}

/** 내 PC 파일 (Rust local_fs.rs의 LocalEntry) */
export interface LocalEntry {
  name: string;
  /** 전체 경로 (Rust가 만들어 준 그대로 사용) */
  path: string;
  is_dir: boolean;
  size: number;
  modified: string;
  /** 점으로 시작하거나 Windows 숨김 속성 */
  hidden: boolean;
}

export interface MonitorData {
  session_id: string;
  cpu_percent: number;
  mem_percent: number;
  disk_percent: number;
  net_rx_speed: number;
  net_tx_speed: number;
  load_avg: string;
  uptime: string;
}

export interface ShellInfo {
  command: string;
  args: string[];
  name: string;
}

/** 이 PC에서 고를 수 있는 로컬 셸 (Rust shells::list_shells) */
export interface LocalShell extends ShellInfo {
  /** 설정·탭 복원에 저장하는 값 (예: 'pwsh', 'wsl:Ubuntu', 'default', '/bin/bash') */
  id: string;
}

/** 탭(작업 창) 종류: 세션 6종 + 로컬 셸 */
export type TabKind = 'ssh' | 'local' | 'sftp' | 'ftp' | 's3' | 'vnc' | 'rdp';

export type TabStatus = 'connecting' | 'connected' | 'disconnected' | 'error';

export interface Tab {
  id: string;
  kind: TabKind;
  /** 세션·셸 이름으로 정한 제목. 화면에 보일 때는 tabName */
  title: string;
  /** 사용자가 붙인 이름 */
  name?: string;
  /** 저장 세션 또는 빠른 연결 정보 (로컬 셸은 null) */
  session: Session | null;
  status: TabStatus;
  error?: string;
  /** 동시 입력(Multi)에서 제외 */
  excluded: boolean;
  /** 로그인하면서 지금 묻고 있는 것 ('password', 'id', 'yes/no' 등). 묻고 있지 않으면 빈 문자열 */
  asking: string;
  /** 이번 접속에서 로그인 질문이 나왔고 아직 로그인을 마치지 못했는가 */
  asked: boolean;
  /** 접속이 끊긴 시각. 끊긴 상태가 아니면 없음 */
  endedAt?: number;
  /** 동시 입력에 들어온 때(로그인, 📡로 다시 넣기 등)의 줄 번호. 그 번호까지의 줄은 받지 않는다 (명령의 뒷부분만 실행되지 않게) */
  joinedNo: number;
  /** 로컬 셸 탭이 실행하는 셸 id (빈 문자열·없음이면 OS 기본 셸) */
  shell?: string;
}

export type Layout = 'single' | 'cols' | 'rows' | 'grid';

export const DEFAULT_PORTS: Record<SessionType, number> = {
  SSH: 22,
  SFTP: 22,
  FTP: 21,
  S3: 443,
  VNC: 5900,
  RDP: 3389,
};

/** 암묵적 FTPS 기본 포트 (암호화 방식을 바꿀 때 21 ↔ 990으로 따라 바꾼다) */
export const FTPS_IMPLICIT_PORT = 990;

export const DEFAULT_LOG_FORMAT = '{T}_{A}_{U}_{Y}-{M}-{D}_{H}-{m}-{s}';

/** 터미널 글자 크기 범위 */
export const FONT_MIN = 8;
export const FONT_MAX = 32;

export const DEFAULT_SETTINGS: AppSettings = {
  font_family: "'JetBrains Mono', 'D2Coding', Consolas, monospace",
  font_size: 14,
  enable_ssh_log: false,
  ssh_log_directory: '',
  enable_sftp_log: false,
  sftp_log_directory: '',
  ssh_log_filename_format: DEFAULT_LOG_FORMAT,
  sftp_log_filename_format: DEFAULT_LOG_FORMAT,
  language: 'ko',
  highlight_keywords: false,
  restore_tabs: false,
  theme: 'dark',
  tab_position: 'top',
  shortcuts: {},
  scrollback: 10000,
  mac_option_meta: false,
  sftp_local_pane: true,
  default_shell: '',
};

/** 화면에 보일 탭 이름 */
export function tabName(tab: Tab): string {
  return tab.name || tab.title;
}

/** 탭 이름으로 쓸 글: 제어 문자와 글 방향을 뒤집는 표시를 빼고 앞뒤 공백을 자른다 (60자까지) */
export function cleanTabName(text: string): string {
  const clean = text.normalize('NFC').replace(/[\p{Cc}\u200e\u200f\u202a-\u202e\u2066-\u2069]+/gu, ' ');
  return [...clean.trim()].slice(0, 60).join('').trim();
}

export function kindOf(type: SessionType): TabKind {
  return type.toLowerCase() as TabKind;
}

/** 탭·세션 종류별 아이콘 (Tabler 아이콘 이름) */
export const KIND_ICONS: Record<TabKind, string> = {
  ssh: 'ti-terminal-2',
  local: 'ti-prompt',
  sftp: 'ti-folders',
  ftp: 'ti-world-upload',
  s3: 'ti-bucket',
  rdp: 'ti-device-desktop',
  vnc: 'ti-screen-share',
};

/** 세션 종류 고르기 버튼의 순서와 아이콘 (도구 모음·세션 창·일괄 생성 창에서 같이 쓴다) */
export const SESSION_TYPES: readonly { type: SessionType; icon: string }[] = (['SSH', 'SFTP', 'FTP', 'S3', 'RDP', 'VNC'] as const).map(
  (type) => ({ type, icon: KIND_ICONS[kindOf(type)] }),
);

/** 화면에 보여 줄 접속 주소 (사용자@호스트:포트). S3는 Access Key를 드러내지 않고 저장소 주소만 보여 준다 */
export function sessionAddr(s: Session, withPort = true): string {
  if (s.session_type === 'S3') return s.s3_bucket ? `${s.host}/${s.s3_bucket}` : s.host;
  const user = s.username ? s.username + '@' : '';
  return withPort ? `${user}${s.host}:${s.port}` : `${user}${s.host}`;
}
