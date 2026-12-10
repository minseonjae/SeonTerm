// Rust 백엔드와 주고받는 데이터 형식 (src-tauri/src/session.rs 등과 맞춰야 함)

export type SessionType = 'SSH' | 'SFTP' | 'VNC' | 'RDP';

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
  fps: 40,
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
  /** 동작 이름 → 'Ctrl+Shift+N' (없으면 기본값) */
  shortcuts: Record<string, string>;
  /** 터미널 출력 최대 줄 수 */
  scrollback: number;
}

export interface FileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified: string;
  permissions: string;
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

/** 탭(작업 창) 종류: SSH 세션 4종 + 로컬 셸 */
export type TabKind = 'ssh' | 'local' | 'sftp' | 'vnc' | 'rdp';

export type TabStatus = 'connecting' | 'connected' | 'disconnected' | 'error';

export interface Tab {
  id: string;
  kind: TabKind;
  title: string;
  /** 저장 세션 또는 빠른 연결 정보 (로컬 셸은 null) */
  session: Session | null;
  status: TabStatus;
  error?: string;
  /** 동시 입력(Multi)에서 제외 */
  excluded: boolean;
}

export type Layout = 'single' | 'cols' | 'rows' | 'grid';

export const DEFAULT_PORTS: Record<SessionType, number> = {
  SSH: 22,
  SFTP: 22,
  VNC: 5900,
  RDP: 3389,
};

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
  restore_tabs: true,
  theme: 'dark',
  shortcuts: {},
  scrollback: 10000,
};

export function kindOf(type: SessionType): TabKind {
  return type.toLowerCase() as TabKind;
}
