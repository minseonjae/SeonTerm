// Rust 백엔드와 주고받는 데이터 형식 (src-tauri/src/session.rs 등과 맞춰야 함)
import type { Activity } from './progstatus';

export type SessionType = 'SSH' | 'SFTP' | 'FTP' | 'S3' | 'VNC' | 'RDP' | 'AI';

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
  /** AI 세션에서 켤 도구 (AI_TOOLS의 id). 프로젝트 폴더는 host에 적는다 */
  tool?: string;
  /** AI 세션을 켤 때: ''(새 대화) | 'pick'(지난 대화에서 고르기) */
  ai_start?: string;
  /** AI 세션을 켤 때 원격 제어도 함께 켜기 */
  ai_remote?: boolean;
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
  /** 창의 닫기 단추나 메뉴로 끌 때 물어보기 (키로 끌 때는 늘 묻는다) */
  confirm_close: boolean;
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

/** 탭(작업 창) 종류: 서버 6종 + 로컬 셸 + AI 코딩 도구.
 *  AI 탭도 터미널이지만 동시 입력에는 들어가지 않는다 (서버에 칠 명령이나 비밀번호가 AI에게 가지 않게) */
export type TabKind = 'ssh' | 'local' | 'ai' | 'sftp' | 'ftp' | 's3' | 'vnc' | 'rdp';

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
  /** 터미널 안의 프로그램(Claude Code 등)이 스스로 알린 상태 */
  activity?: Activity;
  /** AI 탭인데 도구가 켜져 있지 않다. later: 앱을 켤 때 다시 연 탭이라 처음 볼 때 켠다 (여러 개가 한꺼번에 켜지면 무겁다). over: 도구가 끝나 셸만 남았다 */
  aiOff?: 'later' | 'over';
}

export type Layout = 'single' | 'cols' | 'rows' | 'grid';

export const DEFAULT_PORTS: Record<SessionType, number> = {
  SSH: 22,
  SFTP: 22,
  FTP: 21,
  S3: 443,
  VNC: 5900,
  RDP: 3389,
  AI: 0,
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
  confirm_close: true,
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

/** AI 코딩 도구. 더할 때 고칠 곳: 여기에 한 줄, 실행 방법은 Rust의 ai.rs(tool_args), 색은 app.css(--c-…, .k-…, .kc-…).
 *  원격 제어가 있는 도구면 i18n의 ai.remoteHelp도 (지금은 Claude Code에 맞춘 글이다). 나머지는 이 표를 따라 저절로 나온다.
 *  공개한 앱이므로 회사 로고는 쓰지 않는다 (상표) */
export interface AiTool {
  id: string;
  name: string;
  /** 사이드바에 보이는 종류 표시 */
  tag: string;
  icon: string;
  /** 색 이름 (app.css의 .kc-…, .k-…) */
  tone: string;
  /** 설치 안내 주소 (화면 언어마다) */
  setup: { ko: string; en: string };
  /** 휴대폰 등에서 이어 쓰는 원격 제어를 켤 때 함께 켤 수 있는가 */
  remote: boolean;
}
export const AI_TOOLS: readonly AiTool[] = [
  { id: 'claude', name: 'Claude Code', tag: 'CLAUDE', icon: 'ti-asterisk', tone: 'claude', setup: { ko: 'https://code.claude.com/docs/ko/setup', en: 'https://code.claude.com/docs/en/setup' }, remote: true },
  { id: 'codex', name: 'GPT (Codex)', tag: 'GPT', icon: 'ti-hexagon', tone: 'codex', setup: { ko: 'https://learn.chatgpt.com/ko-KR/docs/codex/cli', en: 'https://learn.chatgpt.com/docs/codex/cli' }, remote: false },
];

export function kindOf(type: SessionType): TabKind {
  return type.toLowerCase() as TabKind;
}

/** 탭·세션 종류별 아이콘 (Tabler 아이콘 이름) */
export const KIND_ICONS: Record<TabKind, string> = {
  ssh: 'ti-terminal-2',
  local: 'ti-prompt',
  ai: 'ti-sparkles',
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

/** 탭·세션의 아이콘, 색 이름, 종류 표시. AI는 도구마다 다르다 (이 버전이 모르는 도구면 공통 모양) */
export function lookOf(kind: TabKind, session?: Session | null): { icon: string; tone: string; tag: string } {
  const tool = kind === 'ai' ? AI_TOOLS.find((x) => x.id === session?.tool) : undefined;
  return tool ?? { icon: KIND_ICONS[kind], tone: kind, tag: kind.toUpperCase() };
}

/** 폴더 경로의 마지막 이름 (세션 이름의 기본값). Finder에서 만든 한글 이름은 자모로 풀려 있어 합친다 (풀린 채로 두면 검색되지 않는다) */
export const baseName = (path: string) => (path.trim().split(/[\\/]+/).filter(Boolean).pop() ?? '').normalize('NFC');

/** 검색할 때 비교하는 글: 대소문자와 한글을 적은 방식(풀린 것, 합친 것)을 가리지 않는다 */
export const folded = (text: string) => text.normalize('NFC').toLowerCase();

/** 화면에 보여 줄 접속 주소 (사용자@호스트:포트). S3는 Access Key를 드러내지 않고 저장소 주소만, AI는 프로젝트 폴더를 보여 준다 */
export function sessionAddr(s: Session, withPort = true): string {
  if (s.session_type === 'AI') return s.host;
  if (s.session_type === 'S3') return s.s3_bucket ? `${s.host}/${s.s3_bucket}` : s.host;
  const user = s.username ? s.username + '@' : '';
  return withPort ? `${user}${s.host}:${s.port}` : `${user}${s.host}`;
}
