// 앱 전체 상태 (Svelte 5 runes). 컴포넌트는 `app`을 import해서 읽고 메서드로 바꾼다.
import { SvelteMap } from 'svelte/reactivity';
import { open as openFile, save as saveFile } from '@tauri-apps/plugin-dialog';
import * as api from './api';
import { cleanHost } from './forward';
import { t } from './i18n';
import type { Activity } from './progstatus';
import type { ActionId } from './shortcuts';
import {
  AI_TOOLS,
  DEFAULT_SETTINGS,
  FONT_MAX,
  FONT_MIN,
  KIND_ICONS,
  SESSION_TYPES,
  baseName,
  cleanTabName,
  kindOf,
  type AppSettings,
  type Folder,
  type Layout,
  type LocalShell,
  type MonitorData,
  type Session,
  type SessionType,
  type Tab,
  type TabKind,
} from './types';

export type DialogState =
  | { mode: 'quick'; type: SessionType }
  | { mode: 'new'; type: SessionType; folder: string; tool?: string }
  | { mode: 'edit'; session: Session };

export interface MenuItem {
  label?: string;
  icon?: string;
  danger?: boolean;
  divider?: boolean;
  /** 고를 수 없는 작은 제목 */
  head?: string;
  /** 오른쪽에 흐리게 붙는 설명 */
  sub?: string;
  /** 아이콘 색 이름 (app.css의 .kc-…) */
  tone?: string;
  action?: () => void;
}

export interface PaneAction {
  id: string;
  label: string;
  icon: string;
  title?: string;
  run: () => void;
}

export interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'success' | 'error';
}

/** 탭에서 지금 주고받는 파일 (종료할 때 보여 준다) */
export interface Moving {
  upload: boolean;
  label: string;
  percent: number;
}

/** 서버의 신원 키가 바뀌었을 때 확인창에 보여 줄 것 */
export interface KeyAsk {
  /** 세션 이름 등 사용자가 아는 이름. 없으면 server만 보인다 */
  name: string;
  /** known_hosts에 적힌 이름 */
  server: string;
  jump: boolean;
  algo: string;
  fp: string;
  old: api.SavedKey[];
  /** 그대로 두는 예전 줄 수 */
  kept: number;
  /** 탭 안에서 다시 접속하며 확인하는가 */
  inTab: boolean;
}

interface AskState {
  kind: 'confirm' | 'prompt';
  message: string;
  value: string;
  danger: boolean;
  /** 확인 버튼 문구 (없으면 위험=삭제, 아니면 확인) */
  okLabel?: string;
  title?: string;
  /** 확인과 취소 사이에 놓는 다른 답 */
  alt?: string;
  key?: KeyAsk;
  resolve: (v: string | null) => void;
}

/** 터미널 탭이 등록하는 입력 처리기 (동시 입력 시 다른 탭에서도 호출됨).
 *  fromSelf: 이 탭에서 직접 친 입력인지 (false면 동시입력으로 다른 탭에서 온 것) */
type InputHandler = (data: string, fromSelf: boolean) => void;

/** 로그인한 터미널에서 커서가 있는 줄의 상태:
 *  empty 빈 프롬프트 · wait 프롬프트를 기다리는 중(명령이 실행 중이거나, Enter를 쳤는데 서버가 멀어 화면이 아직 그대로)
 *  secret sudo 등이 비밀번호를 물음 · asks 답이나 이어지는 줄을 기다림("[Y/n] ", "> ") · busy 그 밖(치던 글자가 있거나 프로그램을 쓰는 중) */
export type CursorState = 'empty' | 'wait' | 'secret' | 'asks' | 'busy';
interface CursorLine {
  /** 커서 앞의 글자 */
  text: () => string;
  state: () => CursorState;
  /** 무엇을 묻는지 ('password', 'new password' 등). state가 secret일 때만 쓴다 */
  secret: () => string;
  /** 이 터미널에서 하던 것이 있는가: 묻는 것에 답하는 중이거나 vim·less·htop 등을 쓰는 중. 셸에 명령을 치는 것은 아니다 */
  engaged: () => boolean;
  /** 프롬프트에서 쉬고 있는 것이 틀림없는가 */
  idle: () => boolean;
  /** 찾기 막대를 연다 (단축키) */
  find: () => void;
}

/** 조합하는 글자가 들어갈 탭과, 그때까지 보는 탭이 바뀐 횟수 (AppStore.aimInput) */
export interface InputAim {
  to: string;
  turn: number;
}

/** 마우스를 쓰는 화면(tmux, htop 등)에서 누르거나 휠을 굴린 것. 친 글자가 아니다 */
export const MOUSE_REPORT = /^\x1b\[</;
/** 글자로 시작하는 입력 (Enter·방향키·Ctrl 조합 등이 아님). 붙여넣은 것은 맨 앞에 표시(ESC[200~)나 줄바꿈이 있을 수 있다 */
export const TEXT_INPUT = /^(?:\x1b\[200~)?[\r\t]*[^\x00-\x1f\x7f]/;
/** 지난 명령을 불러오는 키: 위·아래 화살표, Ctrl+P·N·R */
const HISTORY_KEY = /^(?:\x1b[[O][AB]|[\x10\x0e\x12])$/;
/** 실행 중인 것을 멈추는 키: Ctrl+C, Ctrl+Z, Ctrl+\ */
const STOP_KEY = /^[\x03\x1a\x1c]$/;
/** 줄을 끝내는 키: Enter, Ctrl+J, Ctrl+C */
export const LINE_END = /[\r\n\x03]$/;
/** AI 도구에 보내는 줄바꿈 (Shift+Enter). Enter(\r)는 쓰던 글을 보낸다 */
export const SOFT_ENTER = '\x1b\r';
const ERASE = /^[\x7f\b]$/;
/** 치던 줄에 남은 글자 수. 지난 명령을 불러오거나 자동 완성을 한 뒤에는 알 수 없으므로 Infinity */
export function typedLength(len: number, data: string): number {
  if (ERASE.test(data)) return Math.max(0, len - 1);
  return TEXT_INPUT.test(data) ? len + data.length : Infinity;
}

/** localStorage 래퍼 (막혀 있어도 앱이 멈추지 않게) */
export const localStore = {
  get(key: string): string | null {
    try {
      return localStorage.getItem(`seonterm.${key}`);
    } catch {
      return null;
    }
  },
  set(key: string, value: string) {
    try {
      localStorage.setItem(`seonterm.${key}`, value);
    } catch {
      /* 저장 불가 */
    }
  },
  /** JSON 문자열 배열 읽기 (없거나 깨졌으면 빈 배열) */
  getList(key: string): string[] {
    try {
      const v: unknown = JSON.parse(this.get(key) ?? '[]');
      return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
    } catch {
      return [];
    }
  },
};

const RECENT_MAX = 15;

let tabSeq = 0;
let toastSeq = 0;

class AppStore {
  // 통째로만 바꾼다. raw가 아니면 세션이 많을 때 읽을 때마다 하나하나 감싸느라 느리다
  sessions = $state.raw<Session[]>([]);
  folders = $state.raw<Folder[]>([]);
  settings = $state<AppSettings>({ ...DEFAULT_SETTINGS });

  tabs = $state<Tab[]>([]);
  private active = $state<string | null>(null);
  /** 사용자가 직접 누른(고른) 탭. 비밀번호를 묻는 탭이 있는데도 로그인한 탭을 눌렀으면, 동시 입력은 로그인한 탭들에 친다 */
  private picked = $state<string | null>(null);
  /** 탭을 누른 뒤에 새로 묻기 시작한 탭이 있는가 */
  private askedAfterPick = $state(false);
  /** 동시 입력에서 뺀 탭을 눌러 보는 동안, 그 전에 보던 탭 */
  private home: string | null = null;
  /** 보고 있는 탭. 여기에 바로 넣는 것은 앱이 옮긴 것이고, 사용자가 누른 것은 activate()로 넣는다 */
  get activeId(): string | null {
    return this.active;
  }
  set activeId(id: string | null) {
    this.active = id;
    this.typedAway = '';
    this.turn++;
    this.picked = this.peek = this.home = null;
    this.leaveExcluded();
  }
  /** 탭을 옆에 세로로 두면 그쪽, 위쪽이거나 모르는 값이면 null */
  get tabSide() {
    const p = this.settings.tab_position;
    return p === 'left' || p === 'right' ? p : null;
  }
  layout = $state<Layout>('single');
  private hidden = $state<string[]>([]);
  /** 뺀 탭이지만 보고 있던 것이라, 앱이 포커스를 다른 탭으로 옮긴 뒤에도 사용자가 다른 탭을 누를 때까지 보여 두는 탭 */
  private peek = $state<string | null>(null);
  /** 분할 화면에서 뺀 탭 (분할 버튼 오른쪽 클릭으로 고름). 뺀 탭을 탭 줄에서 고르면 다시 보이게 된다 */
  get splitHidden(): string[] {
    return this.hidden;
  }
  set splitHidden(ids: string[]) {
    const back = this.tabs.filter((t) => this.hidden.includes(t.id) && !ids.includes(t.id));
    this.hidden = ids;
    this.peek = null;
    for (const t of back) this.rejoin(t);
  }
  broadcast = $state(false);
  /** 늘리면 지금 보고 있는 터미널이 키보드 포커스를 다시 가져간다 (도구 막대 버튼을 누른 뒤 등) */
  focusTick = $state(0);

  dialog = $state<DialogState | null>(null);
  settingsOpen = $state(false);
  /** 떠 있는 메뉴. 하나뿐이라 새로 열면 앞의 것은 닫힌다. key: 드롭다운을 연 단추 (단추를 눌린 색으로 보이고, 다시 누르면 닫는다) */
  menu = $state<{ x: number; y: number; items: MenuItem[]; key?: string } | null>(null);
  /** 전체 탭 목록(탭 줄의 ⌄)이 떠 있는 자리 */
  tabList = $state<{ x: number; y: number } | null>(null);
  /** 누르기 시작할 때 열려 있던 드롭다운. 누르는 순간 메뉴가 먼저 닫히므로, 같은 단추를 다시 누른 것인지는 이것으로 안다 */
  private pressedMenu = '';
  /** 늦게 준비되는 메뉴(셸 목록)가 그사이 다른 것을 누른 뒤에 뜨지 않게 */
  private menuSeq = 0;
  notePress() {
    this.pressedMenu = this.menu?.key ?? '';
    this.menuSeq++;
  }
  /** 단추 아래에 드롭다운을 연다. 열려 있던 단추를 다시 누르면 닫힌 채로 둔다 (더블클릭의 두 번째와 키보드로 누른 것은 연다) */
  dropMenu(e: MouseEvent, key: string, items: MenuItem[]) {
    if (e.detail === 1 && this.pressedMenu === key) return;
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    this.menu = { x: r.left, y: r.bottom + 4, items, key };
  }
  ask = $state<AskState | null>(null);
  /** 종료할지 묻는 창. key: 키(⌘Q, Alt+F4)로 끄려 한 것 (늘 묻는다) */
  quitAsk = $state<{ key: boolean } | null>(null);
  /** 열려 있는 대화상자 수. 창 위에 확인창이 겹쳐 뜨는 것도 알 수 있게 여덟 값을 모두 읽는다 */
  get windows(): number {
    return [this.dialog, this.settingsOpen, this.multiPasteOpen, this.bulkOpen, this.importOpen, this.movePick, this.ask, this.quitAsk].filter(Boolean).length;
  }
  toasts = $state<Toast[]>([]);
  monitor = $state<Record<string, MonitorData>>({});

  private inputHandlers = new Map<string, InputHandler>();
  private cursorLines = new Map<string, CursorLine>();

  // 아래 값들은 $derived라서 탭·배치가 바뀔 때만 다시 계산한다 (탭마다 여러 번 읽힘)
  readonly activeTab: Tab | undefined = $derived(this.tabs.find((t) => t.id === this.activeId));

  readonly terminalTabs: Tab[] = $derived(this.tabs.filter((t) => t.kind === 'ssh' || t.kind === 'local'));

  /** 동시 입력에 들어 있는 터미널인지 (칸에서 빼지 않았고, 분할 화면에 보임) */
  inBroadcast(tab: Tab): boolean {
    return this.broadcast && (tab.kind === 'ssh' || tab.kind === 'local') && !tab.excluded && this.visibleIds.includes(tab.id);
  }

  /** 지금 글자를 치면 받는 탭들. 시각과 화면에 따라서도 달라지므로 동시 입력을 켜 둔 동안 조금씩 다시 계산한다(tick) */
  private readonly receivers: Set<string> = $derived.by(() => {
    void this.tick;
    const view = this.activeTab;
    const from = this.broadcast && view?.excluded ? this.standIn(view, 'y') : view;
    if (!from || !this.inBroadcast(from)) return new Set<string>();
    return new Set(this.route(from, 'y').tabs.filter((t) => t.asking || t.status === 'connected').map((t) => t.id));
  });

  /** 지금 글자를 치면 이 탭에 들어가는지 (탭 줄의 동시 입력 표시) */
  receivesBroadcast(tab: Tab): boolean {
    return this.receivers.has(tab.id);
  }

  /** 분할 화면에 들어갈 수 있는 탭 (동시입력 중 터미널을 보고 있으면 터미널 탭만) */
  readonly splitPool: Tab[] = $derived.by(() => {
    const active = this.activeTab;
    if (this.broadcast && active && (active.kind === 'ssh' || active.kind === 'local')) return this.terminalTabs;
    return this.tabs;
  });

  /**
   * 지금 화면에 보여야 하는 탭 id들
   *  - 동시입력 켜짐: 모든 터미널 탭을 자동 분할 (SFTP 등 다른 탭을 보고 있으면 그 탭만)
   *  - 분할 켜짐: 종류와 관계없이 열린 탭 전부
   *  - 그 외: 활성 탭 하나
   */
  readonly visibleIds: string[] = $derived.by(() => {
    const active = this.activeTab;
    if (!active) return [];
    const isTerm = active.kind === 'ssh' || active.kind === 'local';
    // 분할 화면에서 뺀 탭은 숨긴다 (보고 있는 탭은 항상 보임)
    if ((this.broadcast && isTerm) || (this.layout !== 'single' && !this.broadcast)) {
      return this.splitPool.filter((t) => t.id === active.id || t.id === this.peek || !this.splitHidden.includes(t.id)).map((t) => t.id);
    }
    return [active.id];
  });

  /** 실제로 적용되는 배치 (동시입력 중 단일 화면이면 격자로 자동 분할) */
  get effectiveLayout(): Layout {
    if (this.broadcast && this.layout === 'single') return 'grid';
    return this.layout;
  }

  toggleBroadcast() {
    this.broadcast = !this.broadcast;
    // 켜 두고 접속할 수 있지만, 지금은 함께 입력할 터미널이 없다는 것을 알린다 (AI 탭은 터미널이라도 들어가지 않는다)
    if (this.broadcast && !this.terminalTabs.length && this.tabs.length) this.toast(t('st.multiNone'), 'info');
    this.picked = this.peek = null; // 켜기 전에 눌러 둔 탭은 받을 탭을 고른 것이 아니다
    clearInterval(this.ticker);
    if (this.broadcast) this.ticker = window.setInterval(() => this.tick++, 500);
    // 켤 때 터미널이 아닌 탭을 보고 있었다면 첫 터미널 탭으로 전환
    if (this.broadcast && this.activeTab && !this.terminalTabs.includes(this.activeTab)) {
      const first = this.terminalTabs[0];
      if (first) this.activeId = first.id;
    } else this.leaveExcluded();
    // Windows(WebView2)는 누른 버튼에 포커스가 남아, 이어서 치는 키가 터미널 대신 버튼으로 간다
    // (스페이스·Enter는 동시입력을 다시 끔) → 터미널로 포커스를 돌려준다
    this.typedAway = ''; // 조합하던 칸에 남겨 둔 포커스도 보는 탭이 바로 가져간다
    this.focusTick++;
  }

  // ── 초기 로드 ───────────────────────────────────
  async init() {
    // 앱에 든 글꼴은 처음 쓰일 때에야 불러온다. 터미널이 그보다 먼저 뜨면 xterm이 대신 쓰인 글꼴로 칸의 크기를 재고 글자도 그려 두는데, 글꼴이 와도 다시 하지 않는다
    const fonts = Promise.all(["14px 'JetBrains Mono'", "bold 14px 'JetBrains Mono'"].map((f) => document.fonts.load(f))).catch(() => {});
    // 셸 목록은 기다리지 않는다 (Windows의 WSL 조회가 늦어도 앱 시작이 막히지 않게)
    this.loadShells();
    try {
      this.settings = { ...DEFAULT_SETTINGS, ...(await api.getSettings()) };
    } catch (e) {
      console.error('settings load failed', e);
    }
    await this.reloadSessions();
    api.localHome().then((h) => (this.homeDir = h)).catch(() => {});
    api.setUtcOffset().catch(() => {});
    api.onMonitorData((d) => {
      // 탭을 닫거나 연결이 끊긴 직후 도착한 값은 버린다
      if (this.tabs.some((t) => t.id === d.session_id && t.status === 'connected')) this.monitor[d.session_id] = d;
    });
    api.onMonitorStopped((id) => {
      delete this.monitor[id];
    });
    // 로그를 만들거나 쓰지 못하면 알린다 (같은 내용은 30초에 한 번)
    let lastLogError = { text: '', at: 0 };
    api.onLogError((msg) => {
      if (msg === lastLogError.text && Date.now() - lastLogError.at < 30000) return;
      lastLogError = { text: msg, at: Date.now() };
      this.toast(t('log.writeFailed', { msg }), 'error');
    });
    // sessions.json을 다 읽지 못했으면 백업 위치와 함께 알린다
    api
      .takeLoadWarning()
      .then((w) => w && this.toast(t('sessions.loadWarning', { msg: w }), 'error'))
      .catch(() => {});
    await Promise.race([fonts, new Promise((r) => setTimeout(r, 1000))]); // 글꼴이 끝내 오지 않아도 탭은 연다
    try {
      if (this.settings.restore_tabs) this.restoreTabs();
    } catch (e) {
      console.error('tab restore failed', e);
    } finally {
      // 복원이 실패해도 켜 둔다 (안 켜면 이후 탭 목록이 저장되지 않는다)
      this.ready = true;
    }
  }

  // ── 로컬 셸 목록 (앱 실행 중 한 번만 읽는다) ─────
  shells = $state<LocalShell[]>([]);
  private shellsLoad: Promise<LocalShell[]> | null = null;

  /** 셸 목록을 읽는다 (처음 한 번만 실제로 조회하고 이후에는 같은 결과).
   *  WSL 조회가 늦어 덜 찬 목록이었거나 조회에 실패했으면 다음 호출(메뉴·설정 열기) 때 다시 묻는다 */
  loadShells(): Promise<LocalShell[]> {
    this.shellsLoad ??= api.listShells().then(
      ({ shells, incomplete }) => {
        if (incomplete) this.shellsLoad = null;
        return (this.shells = shells);
      },
      (e) => {
        console.error('shell list failed', e);
        this.shellsLoad = null;
        return this.shells;
      },
    );
    return this.shellsLoad;
  }

  /** 메뉴·설정에 보일 셸 이름 (로그인 셸은 표시를 붙인다) */
  shellLabel(shell: LocalShell): string {
    return shell.id === 'default' ? `${shell.name} (${t('shell.login')})` : shell.name;
  }

  /** 셸을 골라 로컬 터미널을 여는 메뉴 (도구 모음·탭 줄의 + 버튼). key: 도구 모음의 드롭다운으로 열 때 */
  async openShellMenu(x: number, y: number, key?: string) {
    const seq = this.menuSeq;
    const list = await this.loadShells();
    if (seq !== this.menuSeq || this.windows) return; // 목록을 기다리는 사이에 다른 것을 눌렀거나 창이 떴다
    const items: MenuItem[] = list.map((s) => ({
      label: this.shellLabel(s),
      // 설정의 기본 셸에 체크 표시
      icon: s.id === this.settings.default_shell ? 'ti-check' : 'ti-prompt',
      action: () => this.openLocal(s.id),
    }));
    if (!items.length) items.push({ label: t('shell.auto'), icon: 'ti-prompt', action: () => this.openLocal('') });
    this.menu = { x, y, items, key };
  }
  /** 도구 모음의 로컬 ⌄ */
  dropShellMenu(e: MouseEvent, anchor: HTMLElement) {
    if (e.detail === 1 && this.pressedMenu === 'local') return;
    const r = anchor.getBoundingClientRect();
    void this.openShellMenu(r.left, r.bottom + 4, 'local');
  }

  // ── 종류를 고르는 드롭다운 (도구 모음, 사이드바의 + 버튼, 폴더 메뉴) ─────
  typeItem(type: SessionType, action: () => void): MenuItem {
    return { label: type, sub: t(`type.${type}`), icon: KIND_ICONS[kindOf(type)], tone: type.toLowerCase(), action };
  }

  /** 새 세션의 종류. 고르면 그 종류의 창이 열린다 (folder: 넣어 둘 폴더. quick: 저장하지 않고 바로 연결하는 창) */
  newSessionItems(folder: string, mode: 'new' | 'quick' = 'new'): MenuItem[] {
    return [
      { head: t('sb.newSession') },
      ...SESSION_TYPES.map((type) => this.typeItem(type, () => (this.dialog = mode === 'new' ? { mode, type, folder } : { mode, type }))),
      { divider: true },
      ...AI_TOOLS.map((tool) => ({
        label: tool.name,
        sub: t('type.AI'),
        icon: tool.icon,
        tone: tool.tone,
        action: () => void (this.dialog = { mode: 'new', type: 'AI', folder, tool: tool.id }),
      })),
    ];
  }

  private homeDir = $state('');
  /** 메뉴에 보일 짧은 경로: 홈 폴더는 ~로, 길면 끝부분만 */
  shortPath(path: string): string {
    const rest = path.slice(this.homeDir.length);
    const p = this.homeDir && path.startsWith(this.homeDir) && /^(?:[\\/]|$)/.test(rest) ? '~' + rest : path;
    return p.length > 38 ? '…' + p.slice(-37) : p;
  }

  /** 초기 로드(탭 복원 포함)가 끝났는지 — 끝나기 전에는 탭 목록을 저장하지 않는다 */
  ready = $state(false);

  // ── 탭 복원 (localStorage) ─────────────────────
  /** 열린 탭 목록 저장. 저장 세션은 id만, 빠른 연결은 비밀번호(점프 호스트 비밀번호 포함)를 뺀 정보만 남긴다 */
  persistTabs() {
    const ids = new Set(this.sessions.map((s) => s.id));
    const list = this.tabs.map((t) => {
      const saved = !!t.session && ids.has(t.session.id);
      return {
        kind: t.kind,
        // 로컬 셸 탭은 어떤 셸이었는지 기억한다
        shell: t.kind === 'local' ? (t.shell ?? '') : undefined,
        name: t.name, // 사용자가 붙인 이름만
        sessionId: saved ? t.session!.id : null,
        quick: t.session && !saved ? { ...t.session, password: '', jump_password: '' } : null,
        active: t.id === this.activeId,
      };
    });
    localStore.set('tabs', JSON.stringify(list));
  }

  private restoreTabs() {
    let list: { kind: TabKind; shell?: string; name?: string; sessionId: string | null; quick: Session | null; active: boolean }[] = [];
    try {
      const raw: unknown = JSON.parse(localStore.get('tabs') || '[]');
      // 배열이 아니거나(null, {}) 항목이 객체가 아니면 버린다
      if (!Array.isArray(raw)) return;
      list = raw.filter((item) => item && typeof item === 'object');
    } catch {
      return;
    }
    // 저장 목록의 순번이 아니라 실제로 열린 탭으로 기억한다 (삭제된 세션을 건너뛰면 순번이 밀림)
    let activeTab: string | null = null;
    list.forEach((item) => {
      const before = this.tabs.length;
      // 셸 정보가 없는 예전 저장 목록은 지금의 기본 셸로 연다
      if (item.kind === 'local') this.openLocal(typeof item.shell === 'string' ? item.shell : undefined);
      else if (item.sessionId) {
        const s = this.sessions.find((x) => x.id === item.sessionId);
        if (s) this.openSession(s, false);
      } else if (item.quick) this.openSession(item.quick, false);
      if (this.tabs.length === before) return;
      const tab = this.tabs[this.tabs.length - 1];
      if (typeof item.name === 'string') tab.name = cleanTabName(item.name);
      if (tab.kind === 'ai') tab.aiOff = 'later';
      if (item.active) activeTab = tab.id;
    });
    if (activeTab) this.activeId = activeTab;
  }

  // ── 글자 크기 (Ctrl+휠 / Ctrl+= / Ctrl+-) ─────────
  private fontSaveTimer: ReturnType<typeof setTimeout> | undefined;
  zoomFont(delta: number) {
    const next = delta === 0 ? DEFAULT_SETTINGS.font_size : Math.min(FONT_MAX, Math.max(FONT_MIN, this.settings.font_size + delta));
    if (next === this.settings.font_size) return;
    this.settings.font_size = next;
    clearTimeout(this.fontSaveTimer);
    this.fontSaveTimer = setTimeout(() => api.saveSettings({ ...this.settings }).catch(() => {}), 600);
  }

  // ── 단축키 동작 ───────────────────────────────
  runAction(action: ActionId) {
    this.menu = this.tabList = null;
    switch (action) {
      case 'newSession':
        this.dialog = { mode: 'quick', type: 'SSH' };
        break;
      case 'closeTab':
        if (this.activeId) this.closeTab(this.activeId);
        break;
      case 'localShell':
        this.openLocal();
        break;
      case 'nextTab':
        this.cycleTab(1);
        break;
      case 'prevTab':
        this.cycleTab(-1);
        break;
      case 'find':
        if (this.activeId) this.cursorLines.get(this.activeId)?.find();
        break;
      case 'zoomIn':
        this.zoomFont(1);
        break;
      case 'zoomOut':
        this.zoomFont(-1);
        break;
      case 'zoomReset':
        this.zoomFont(0);
        break;
      case 'toggleMulti':
        this.toggleBroadcast();
        break;
      case 'multiPaste':
        // 동시 붙여넣기는 동시 입력이 켜져 있을 때만
        if (this.broadcast) this.multiPasteOpen = true;
        else this.toast(t('tb.multiPasteOff'), 'info');
        break;
      case 'settings':
        this.settingsOpen = true;
        break;
    }
  }

  // ── 탭별 도구 버튼 (활성 탭일 때 탭 줄 오른쪽 끝, 세로 목록이면 맨 아래에 표시) ─────
  /** 탭 id → 버튼 목록. RDP 탭 등이 열릴 때 등록하고 닫힐 때 지운다 */
  paneActions = $state<Record<string, PaneAction[]>>({});

  // ── 종료 확인 ──────────────────────────────────
  /** 탭 id → 그 탭에서 지금 주고받는 파일. 파일 탭과 RDP 탭이 열릴 때 등록하고 닫힐 때 지운다 */
  readonly moving = new SvelteMap<string, () => Moving[]>();
  /** 앱을 끄면 끊기는 탭 */
  readonly liveTabs: Tab[] = $derived(this.tabs.filter((t) => /^connect/.test(t.status) && t.aiOff !== 'later'));
  askQuit(key: boolean) {
    if (this.quitAsk) {
      api.quitSeen().catch(() => {}); // 이미 묻고 있다
      return;
    }
    // 전체 화면(RDP)에서는 그 칸만 그려져 묻는 창이 보이지 않는다
    if (document.fullscreenElement) void document.exitFullscreen().catch(() => {});
    this.quitAsk = { key };
  }
  /** never: 창의 닫기 단추나 메뉴로 끌 때는 다음부터 묻지 않기 */
  async quitApp(never: boolean) {
    if (never) await this.saveSettings({ ...this.settings, confirm_close: false }).catch(() => {});
    await api.quitApp();
  }
  cancelQuit() {
    this.quitAsk = null;
    if (!this.ask) this.ask = this.askQueue.shift() ?? null; // 묻는 동안 기다리게 둔 확인창
  }

  // ── 동시 붙여넣기 / 일괄 생성 ──────────────────
  multiPasteOpen = $state(false);
  /** IP 범위로 세션 일괄 생성 창 (folder = 기본 폴더) */
  bulkOpen = $state<{ folder: string } | null>(null);
  /** 다른 앱의 세션 가져오기 창 */
  importOpen = $state(false);
  /** 폴더 고르기 창 (이동). exclude = 고를 수 없는 폴더, current = 지금 위치 */
  movePick = $state<{ title: string; exclude: string[]; current?: string; pick: (folder: string) => void } | null>(null);

  /** 세션·폴더 저장 작업을 실행한다. 실패하면 알리고 목록을 다시 읽어 화면을 실제 상태로 맞춘다 */
  private async store(job: () => Promise<unknown>) {
    try {
      await job();
    } catch (e) {
      this.toast(t('sessions.saveFailed', { msg: String(e) }), 'error');
    }
    await this.reloadSessions();
  }

  /** 여러 세션 삭제 (한 번만 확인) */
  async removeSessions(list: Session[]) {
    if (!list.length) return;
    if (list.length === 1) return this.removeSession(list[0]);
    if (!(await this.confirm(t('confirm.deleteSessions', { n: list.length }), true))) return;
    await this.store(() => api.deleteSessions(list.map((s) => s.id)));
  }

  /** 세션들을 folder로 옮겨 targetId 세션의 앞(before)/뒤(after)에 원래 순서대로 놓는다 (없으면 맨 뒤) */
  async moveSessions(ids: string[], folder: string, targetId?: string, position: 'before' | 'after' = 'before') {
    const moving = new Set(ids);
    if (targetId && moving.has(targetId)) return;
    const list = this.sessions.filter((s) => !moving.has(s.id));
    const moved = this.sessions.filter((s) => moving.has(s.id));
    if (!moved.length) return;
    const to = list.findIndex((s) => s.id === targetId);
    list.splice(to === -1 ? list.length : position === 'after' ? to + 1 : to, 0, ...moved);
    // 순서 번호를 1부터 다시 매기고, 순서나 폴더가 바뀐 세션만 한 번에 저장한다
    const next = list.map((s, i) => ({ ...s, order: i + 1, folder: moving.has(s.id) ? folder : s.folder }));
    const changed = next.filter((s, i) => s.order !== list[i].order || s.folder !== list[i].folder);
    if (changed.length) await this.store(() => api.saveSessions(changed));
  }

  /** 세션 복제 ("이름 (복사본)") */
  async duplicateSession(s: Session) {
    await this.store(() => api.saveSession({ ...s, id: '', name: t('sb.copyName', { name: s.name }), order: 0, favorite: false }));
  }

  /** 세션 즐겨찾기 켜기·끄기 */
  async setFavorite(session: Session, favorite: boolean) {
    await this.store(() => api.saveSession({ ...session, favorite }));
  }

  /** 고른 터미널들에 같은 내용을 보낸다 (연결된 터미널만 받음) */
  pasteTo(tabIds: string[], text: string) {
    const data = text.replace(/\r?\n/g, '\r');
    this.deliver(this.tabs.filter((t) => tabIds.includes(t.id)), data);
  }

  async reloadSessions() {
    try {
      const [sessions, folders] = await Promise.all([api.getSessions(), api.getFolders()]);
      this.sessions = sessions.sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));
      // 순서 번호가 있는 폴더가 앞, 없는(0) 폴더는 이름순으로 뒤
      const ord = (f: Folder) => f.order || Number.MAX_SAFE_INTEGER;
      this.folders = folders.sort((a, b) => ord(a) - ord(b) || a.name.localeCompare(b.name));
      // 지워진 세션은 최근 목록에서 뺀다
      const ids = new Set(this.sessions.map((s) => s.id));
      if (this.recent.some((id) => !ids.has(id))) this.setRecent(this.recent.filter((id) => ids.has(id)));
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  // ── 탭 ─────────────────────────────────────────
  private uniqueTitle(base: string, exceptId?: string): string {
    const names = new Set(this.tabs.filter((t) => t.id !== exceptId).flatMap((t) => [t.title, t.name]));
    if (!names.has(base)) return base;
    let n = 2;
    while (names.has(`${base} (${n})`)) n++;
    return `${base} (${n})`;
  }

  /** 탭 제목 바꾸기 (다른 탭과 겹치면 뒤에 번호). 사용자가 붙인 이름은 그대로 둔다 */
  renameTab(id: string, base: string) {
    const tab = this.tabs.find((t) => t.id === id);
    if (tab) tab.title = this.uniqueTitle(base, id);
  }

  /** 사용자가 탭에 이름을 붙인다. 비우거나 원래 제목과 같으면 원래 제목으로 돌아간다 */
  setTabName(id: string, text: string) {
    const tab = this.tabs.find((t) => t.id === id);
    if (!tab) return;
    const name = cleanTabName(text);
    tab.name = name && name !== tab.title ? name : undefined;
  }

  /** 탭을 더블클릭해 이름을 고쳐도 되는가. 로그인하는 중이거나 비밀번호를 묻는 중이면 안 된다:
   *  이름 칸이 열린 줄 모르고 친 비밀번호가 탭 이름으로 화면에 남는다. 메뉴로는 언제나 고칠 수 있다 */
  canRename(tab: Tab): boolean {
    const asks = (t: Tab) => t.status === 'connecting' || !!t.asking || t.activity === 'blocked' || this.cursorState(t) === 'secret';
    // SFTP·RDP 등은 접속에 실패하면 로그인 창을 다시 띄운다
    const form = tab.status !== 'connected' && !this.terminalTabs.includes(tab);
    return !asks(tab) && !form && !(this.broadcast && this.terminalTabs.some(asks));
  }

  /** 탭을 target 탭의 앞이나 뒤로 옮긴다. 순서만 바꾼다 (activeId를 다시 넣으면 동시 입력에서 고른 탭이 풀린다) */
  moveTab(id: string, targetId: string, position: 'before' | 'after') {
    const tab = this.tabs.find((t) => t.id === id);
    const list = this.tabs.filter((t) => t.id !== id);
    const to = list.findIndex((t) => t.id === targetId);
    if (!tab || to === -1) return;
    list.splice(position === 'after' ? to + 1 : to, 0, tab);
    this.tabs = list;
  }

  private addTab(kind: TabKind, title: string, session: Session | null, shell?: string) {
    const tab: Tab = {
      id: `tab-${Date.now()}-${++tabSeq}`,
      kind,
      title: this.uniqueTitle(title),
      session,
      shell,
      status: kind === 'local' || kind === 'ai' ? 'connected' : 'connecting',
      excluded: false,
      asking: '',
      asked: false,
      joinedNo: ++this.lineSeq,
    };
    this.tabs.push(tab);
    this.activeId = tab.id;
  }

  /** 최근 접속한 저장 세션 id (최신이 앞, 이 PC에만 저장) */
  recent = $state<string[]>(localStore.getList('recent').slice(0, RECENT_MAX));
  readonly recentSessions: Session[] = $derived.by(() => {
    const byId = new Map(this.sessions.map((s) => [s.id, s]));
    return this.recent.map((id) => byId.get(id)).filter((s) => !!s);
  });

  /** track = false면 최근 접속에 남기지 않는다 (앱 시작 때 탭 복원) */
  openSession(session: Session, track = true) {
    if (track && this.sessions.some((s) => s.id === session.id)) {
      this.setRecent([session.id, ...this.recent.filter((id) => id !== session.id)]);
    }
    const kind = kindOf(session.session_type);
    const title = session.name || (kind === 'ai' && baseName(session.host)) || session.host;
    this.addTab(kind, title, { ...session });
  }

  /** 같은 폴더에서 같은 AI 도구를 켜 둔 탭 (도구가 끝나 셸만 남은 탭과 켜지 못한 탭은 치지 않는다).
   *  저장한 세션이 달라도 폴더가 같으면 같은 파일을 고친다 */
  aiTab(s: Session): Tab | undefined {
    const key = (path: string) => path.trim().replace(/^~(?=[\\/]|$)/, () => this.homeDir || '~').normalize('NFC').replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
    return this.tabs.find((x) => x.kind === 'ai' && x.session?.tool === s.tool && key(x.session?.host ?? '') === key(s.host) && x.status === 'connected' && x.aiOff !== 'over');
  }

  /** 사용자가 고른 세션을 연다. 이미 켜 둔 AI면 하나 더 켤지 묻는다 (한 폴더에 둘을 켜면 같은 파일을 함께 고치게 된다) */
  async launch(list: Session[]) {
    const on = new Set<Session>();
    for (const s of list) {
      const tab = s.session_type === 'AI' ? this.aiTab(s) : undefined;
      if (tab?.aiOff === 'later') {
        // 앱을 켤 때 되살린 뒤 아직 켜지 않은 탭: 새로 열지 않고 그 탭을 켠다
        tab.session = { ...s };
        tab.aiOff = undefined; // 이어서 다른 탭을 열면 이 탭은 보이지 않은 채 넘어간다
        this.activate(tab.id);
        list = list.filter((x) => x !== s);
      } else if (tab) on.add(s);
    }
    let more = false;
    if (on.size) {
      const names = [...on].map((s) => s.name || baseName(s.host)).join(', ');
      const one = list.length === 1;
      const text = one ? t('ai.dupOne', { name: names }) : t('ai.dupMany', { n: on.size, names });
      const answer = await this.choose(t('ai.dup'), text, t(one ? 'ai.dupGo' : 'ai.dupSkip'), t('ai.dupMore'));
      if (!answer) return;
      more = answer === 'alt';
      const tab = one && !more && this.aiTab(list[0]); // 묻는 사이에 닫았으면 새로 켠다
      if (tab) {
        this.activate(tab.id);
        this.focusTick++;
        return;
      }
    }
    for (const s of list) if (more || !on.has(s) || !this.aiTab(s)) this.openSession(s);
  }

  /** 폴더를 골라 AI 도구를 켠다 (목록에는 저장하지 않는다) */
  async openAiFolder(tool: string) {
    const dir = await openFile({ directory: true, multiple: false });
    if (typeof dir !== 'string') return;
    void this.launch([{ id: `quick-${Date.now()}`, name: '', session_type: 'AI', host: dir, port: 0, username: '', password: '', folder: '', order: 0, tool }]);
  }

  private setRecent(ids: string[]) {
    this.recent = ids.slice(0, RECENT_MAX);
    localStore.set('recent', JSON.stringify(this.recent));
  }

  /** 로컬 터미널 열기. shellId가 없으면 설정의 기본 셸, 빈 문자열이면 OS 기본 셸.
   *  제목은 셸 이름 (목록을 아직 못 읽었거나 모르는 셸이면 'Local' — 터미널이 시작될 때 이름으로 바꾼다) */
  openLocal(shellId?: string) {
    const shell = shellId ?? this.settings.default_shell;
    const name = shell ? this.shells.find((s) => s.id === shell)?.name : undefined;
    this.addTab('local', name ?? 'Local', null, shell);
  }

  /** 탭을 연 뒤 세션을 편집했으면 고친 값. 저장되지 않은 빠른 연결은 그대로 */
  private latest(s: Session): Session {
    return this.sessions.find((x) => x.id === s.id) ?? s;
  }

  /** 이 탭에서 다시 연결할 때: 탭이 들고 있는 세션 복사본을 고친 값으로 바꾸고 돌려준다 */
  refreshSession(tabId: string): Session | null {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (!tab?.session) return null;
    tab.session = { ...this.latest(tab.session) };
    return tab.session;
  }

  /** 같은 서버에 다른 계정으로 새 탭 (login as: 부터 다시 입력) */
  reconnectAs(tabId: string) {
    const s = this.tabs.find((t) => t.id === tabId)?.session;
    if (s) this.openSession({ ...this.latest(s), username: '', password: '' });
  }

  /** 새 탭으로 다시 연결. 원래 탭의 세션은 바꾸지 않는다 (아직 예전 주소에 붙어 있다) */
  reconnect(tabId: string) {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (tab?.session) this.openSession(this.latest(tab.session));
    else if (tab?.kind === 'local') this.openLocal(tab.shell ?? '');
  }

  setStatus(tabId: string, status: Tab['status'], error?: string) {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (!tab) return;
    const before = tab.status;
    tab.status = status;
    tab.error = error;
    tab.asking = '';
    if (status === 'connected' || (status === 'connecting' && before !== 'connecting')) tab.asked = false;
    if (status === 'connecting') {
      for (const seen of [this.lines, this.commands, this.quit]) seen.delete(tabId);
    }
    if (status !== 'connected') delete this.monitor[tabId];
    if (status === 'connected') this.quit.delete(tabId);
    if (status === 'connected' && before !== status) tab.joinedNo = ++this.lineSeq;
    // Ctrl+C로 그만둔 탭에는 비밀번호를 다시 치려는 것이 아니므로 기다리지 않는다
    tab.endedAt = status === 'disconnected' || status === 'error' ? (this.quit.has(tabId) ? 1 : Date.now()) : undefined;
    // 로그인됐거나 끊겼으면 누른 까닭이 끝났다. 다시 접속하는 동안과, 셸에서 친 Enter로 "연결됨"이 된 것(프롬프트를 못 알아본 장비)이면 그대로 둔다
    if (before !== status && status !== 'connecting' && !(status === 'connected' && this.delivering)) this.unpick(tab);
  }

  /** 터미널이 로그인하면서 무엇을 묻는지 알린다. 물을 때마다 부르고, 답했으면 빈 문자열 */
  setAsking(tabId: string, what: string) {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (!tab) return;
    tab.asking = what;
    tab.asked = true;
    if (this.picked !== tabId) this.askedAfterPick ||= !!what && this.inBroadcast(tab);
    else if (!what) this.unpick(tab); // 누른 탭의 질문에 답했다 → 누른 까닭이 끝났다
    // 질문이 나오면 ssh가 그 전에 친 글자를 버린다. 다만 묻는 순간까지 치고 있었으면 이 칸에는 뒷부분만 들어가므로,
    // 이어서 치는 동안은 치던 줄로 남겨 다른 탭에는 가지 않게 한다
    const line = this.lines.get(tabId);
    if (line && Date.now() - line.at < 1000) this.lines.set(tabId, { ...line, early: true });
    else this.lines.delete(tabId);
  }

  /** 누른 까닭이 끝난 탭 */
  private unpick(tab: Tab) {
    if (this.picked === tab.id) this.picked = null;
  }

  /** 보고 있지 않은 탭 가운데 내 답을 기다리는 것 (탭이 많아 가려져 있어도 상태 표시줄에서 알 수 있게) */
  readonly waitingTabs: Tab[] = $derived(this.tabs.filter((t) => t.activity === 'blocked' && t.id !== this.activeId));
  /** 그 탭으로 간다. 지금 탭의 다음 것부터 돌아가며 고른다 */
  showWaiting() {
    const at = this.tabs.findIndex((t) => t.id === this.activeId);
    const next = this.waitingTabs.find((t) => this.tabs.indexOf(t) > at) ?? this.waitingTabs[0];
    if (next) this.activate(next.id);
  }

  /** 터미널 안의 프로그램(Claude Code 등)이 알린 상태 */
  setActivity(tabId: string, activity: Activity | undefined) {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (tab && tab.activity !== activity) tab.activity = activity;
  }
  setAiOff(tabId: string, off: Tab['aiOff']) {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (tab) tab.aiOff = off;
  }

  /** 사용자가 탭을 누르거나 단축키로 골랐다 */
  activate(tabId: string) {
    const from = this.activeTab;
    const out = this.broadcast && this.tabs.some((t) => t.id === tabId && t.excluded);
    if (!out) this.home = null;
    else if (!from?.excluded) this.home = from && this.inBroadcast(from) ? from.id : null;
    this.active = tabId;
    this.typedAway = '';
    this.turn++;
    this.peek = null;
    this.picked = out ? null : tabId; // 동시 입력에서 뺀 탭을 누른 것은 칠 곳을 고른 것이 아니다
    this.pickedNo = ++this.lineSeq;
    this.askedAfterPick = false;
  }

  closeTab(tabId: string) {
    const idx = this.tabs.findIndex((t) => t.id === tabId);
    if (idx === -1) return;
    const grouped = this.broadcast && this.terminalTabs.includes(this.tabs[idx]);
    this.tabs.splice(idx, 1);
    if (this.splitHidden.includes(tabId)) this.splitHidden = this.splitHidden.filter((id) => id !== tabId);
    if (this.activeId === tabId) {
      const near = [...this.tabs.slice(idx), ...this.tabs.slice(0, idx).reverse()];
      // 동시 입력 중에 터미널을 닫았으면 남은 터미널로 간다. 옆의 AI 탭으로 넘어가면 이어서 친 비밀번호와 명령이 AI에게 들어간다
      const next = (grouped && near.find((t) => this.terminalTabs.includes(t))) || near[0];
      this.activeId = next?.id ?? null;
    }
  }

  closeOthers(tabId: string) {
    this.tabs = this.tabs.filter((t) => t.id === tabId);
    this.splitHidden = this.splitHidden.filter((id) => id === tabId);
    this.activeId = tabId;
  }

  /** 탭을 모두 닫는다 */
  closeAll() {
    this.splitHidden = [];
    this.tabs = [];
    this.activeId = null;
  }

  /** 기준 탭의 왼쪽(-1) 또는 오른쪽(1) 탭을 모두 닫는다 */
  closeSide(tabId: string, side: -1 | 1) {
    const idx = this.tabs.findIndex((t) => t.id === tabId);
    if (idx === -1) return;
    const keep = this.tabs.filter((_, i) => (side === 1 ? i <= idx : i >= idx));
    const keepIds = new Set(keep.map((t) => t.id));
    this.tabs = keep;
    this.splitHidden = this.splitHidden.filter((id) => keepIds.has(id));
    if (!this.activeId || !keepIds.has(this.activeId)) this.activeId = tabId;
  }

  cycleTab(dir: 1 | -1) {
    if (this.tabs.length < 2) return;
    const idx = this.tabs.findIndex((t) => t.id === this.activeId);
    this.activate(this.tabs[(idx + dir + this.tabs.length) % this.tabs.length].id);
  }

  // ── 터미널 입력 (동시 입력 지원) ───────────────
  registerInput(tabId: string, handler: InputHandler, cursorLine: CursorLine) {
    this.inputHandlers.set(tabId, handler);
    this.cursorLines.set(tabId, cursorLine);
  }

  unregisterInput(tabId: string) {
    this.inputHandlers.delete(tabId);
    this.cursorLines.delete(tabId);
    this.lines.delete(tabId);
    this.commands.delete(tabId);
    this.quit.delete(tabId);
    delete this.monitor[tabId];
  }

  // ── 키보드 포커스 되돌리기 (창의 다른 곳을 누른 뒤 친 글자를 지금 보는 탭으로) ──
  private focusHandlers = new Map<string, () => void>();
  registerFocus(tabId: string, focus: () => void) {
    this.focusHandlers.set(tabId, focus);
  }
  unregisterFocus(tabId: string) {
    this.focusHandlers.delete(tabId);
  }
  /** 메뉴나 창을 닫은 뒤, 그전에 포커스가 있던 곳으로 돌려준다. 그곳이 없어졌으면 떠 있는 창이나 보는 화면으로
   *  (아무 데도 없으면 글자는 터미널로 가지만 화살표와 Ctrl+C는 가지 않는다. App.svelte의 typeIntoActivePane) */
  returnFocus(before: HTMLElement | null) {
    // 치던 글자를 따라 보는 탭이 옮겨 갔으면 치던 칸이 아니라 보는 화면으로
    if (before?.isConnected && !(this.typedAway && before.closest('.xterm'))) before.focus();
    if (document.activeElement && document.activeElement !== document.body) return;
    // 창의 종류를 바꿔 치던 칸이 없어졌을 때 뒤의 터미널에 주면, 이어서 친 비밀번호가 셸에서 실행된다
    const dialog = [...document.querySelectorAll<HTMLElement>('.modal')].pop();
    if (dialog) (dialog.querySelector<HTMLElement>('.body :is(input:not([type=checkbox]):not([disabled]), select, textarea)') ?? dialog).focus();
    else this.focusActivePane();
  }
  /** 한글 등을 조합하는 중이거나 방금 끝난 탭 */
  composing = '';
  /** 친 글자를 따라 보는 탭을 옮겼는데(follow) 키보드 포커스는 아직 남아 있는 탭. 여기에 치는 것은 보는 탭에 친 것이다.
   *  조합하는 중에 포커스를 옮기면 조합이 끊겨 글자가 깨지므로("안녕"이 "안ㅕㅇ"으로), 포커스는 조합이 끝난 뒤에 따라간다 (TerminalPane) */
  typedAway = '';
  /** 친 글자를 따라간 것이 아니라 누르거나 열거나 닫아서 보는 탭이 바뀐 횟수 */
  private turn = 0;
  /** 지금 보는 탭에 바로(같은 키 입력 중에) 포커스를 준다. 줄 수 있으면 그 탭을 돌려준다 */
  focusActivePane(): Tab | undefined {
    const tab = this.activeTab;
    const focus = tab && this.focusHandlers.get(tab.id);
    if (!focus) return undefined;
    focus();
    return tab;
  }

  // ── 동시 입력 ──────────────────────────────────
  // 처지가 같은 탭끼리만 주고받는다: 로그인 중이면 같은 것(ID·비밀번호·신원 확인 등)을 묻는 탭끼리, 로그인한 뒤에는 "연결됨" 탭끼리.
  // 로그인한 탭들 중 일부만 sudo 비밀번호 등을 물으면 그 탭끼리. 그래서 비밀번호는 묻는 탭에 한 번에 들어가고, 셸에 찍히지 않는다.

  /** 탭마다 치던 줄(아직 Enter를 치지 않은 줄). no: 치기 시작한 순서. 함께 치던 탭들은 번호가 같다. at: 마지막으로 친 시각
   *  len: 남은 글자 수. 알 수 없으면 Infinity. early: 로그인 질문이 나오기 직전에 친 것
   *  program: 셸의 빈 프롬프트가 아니라 vim·less·top 등을 쓰는 중에(또는 명령이 실행되는 동안) 치기 시작한 것
   *  secret: 비밀번호를 치는 줄이면 무엇을 묻는지. 치는 동안 화면이 바뀌므로 줄을 시작할 때 정한다
   *  alone: 다른 탭이 준비되지 않아 동시 입력에서 뺀 탭에 치기 시작한 것 */
  private lines = new SvelteMap<string, { no: number; at: number; len: number; early?: boolean; program: boolean; secret: string; alone: boolean }>();
  private lineSeq = 0;
  /** 탭마다 마지막으로 받은 명령의 번호(Enter를 친 때). 거기서 묻는 비밀번호는 함께 실행한 sudo 등이 묻는 것이다. 혼자 친 명령은 0 */
  private commands = new Map<string, number>();
  /** 탭을 누른 때의 번호 */
  private pickedNo = 0;
  /** 로그인 질문에서 Ctrl+C·Ctrl+D를 친 탭 */
  private quit = new Set<string>();
  /** 동시 입력에서 뺀 탭에 멈추는 키(Ctrl+C 등)를 마지막으로 친 때 */
  private stoppedAt = 0;
  private typedAt = 0;
  private delivering = false;
  private tick = $state(0);
  private ticker = 0;

  private cursorState(tab: Tab): CursorState | undefined {
    return tab.status === 'connected' ? this.cursorLines.get(tab.id)?.state() : undefined;
  }

  /** 로그인한 탭이 비밀번호를 묻고 있으면 무엇을 묻는지. 아니면 빈 문자열 */
  private secretOf(tab: Tab): string {
    return this.cursorState(tab) === 'secret' ? this.cursorLines.get(tab.id)!.secret() : '';
  }

  /** 이 탭에 치던 줄의 번호. 남은 것이 없으면 undefined
   *  - 묻는 중: Enter를 칠 때까지. 질문이 나오기 직전에 치던 것은 1초 넘게 쉬면 끝난 것으로 본다
   *  - 로그인한 뒤: 커서가 빈 프롬프트로 돌아오거나, sudo 등이 비밀번호를 물을 때까지 (물으면 그 전에 친 글자를 버린다)
   *  - 접속 중이거나 끊김: 1초 넘게 쉬지 않고 치는 동안 */
  private lineOf(tab: Tab): number | undefined {
    const line = this.lines.get(tab.id);
    if (!line) return undefined;
    let open = Date.now() - line.at < 1000;
    if (tab.asking) open ||= !line.early;
    else if (tab.status === 'connected') {
      const state = this.cursorState(tab);
      open = state !== 'empty' && (state !== 'secret' || !!line.secret);
    }
    return open ? line.no : undefined;
  }

  /** 누른 탭인데 이제 묻는 탭이 먼저인가: 누른 뒤에 새로 묻는 탭이 생겼고, 누른 탭은 빈 프롬프트에서 쉬고 있다 */
  private pickExpired(tab: Tab): boolean {
    return this.askedAfterPick && Date.now() - this.typedAt >= 1000 && this.cursorState(tab) === 'empty';
  }

  /** from을 보면서 글자(data)를 새로 치기 시작할 때 받을 탭. 묻는 탭이 있으면 그 탭이 먼저고, 없으면 from이다 */
  private lead(from: Tab, data: string): Tab {
    if (from.asking) return from;
    const state = this.cursorState(from);
    if (state === 'secret' || state === 'asks') return from; // 보고 있는 탭이 묻는 것의 답이나 명령의 다음 줄을 다른 서버로 보내지 않는다
    const others = this.terminalTabs.filter((t) => t.id !== from.id && this.inBroadcast(t));
    const picked = this.picked === from.id && !from.endedAt && !this.pickExpired(from);
    // 함께 실행한 sudo 등이 다른 탭에서만 묻고 있다. 그 명령을 친 뒤에 이 탭을 눌렀으면 이 탭에 치려는 것이다
    const after = picked ? this.pickedNo : 0;
    const sudo = from.status !== 'connecting' && others.find((t) => (this.commands.get(t.id) ?? 0) > after && this.cursorState(t) === 'secret');
    if (sudo) return sudo;
    if (picked) return from;
    // 접속 중인 탭이 알아보지 못한 말로 묻고 있을 수 있다 ("인증번호:" 등)
    if (from.status === 'connecting' && /[:?]\s*$/.test(this.cursorLines.get(from.id)?.text() ?? '')) return from;

    // 접속 중이거나, 끊긴 지 얼마 안 된 탭에서는 비밀번호를 치려던 것일 수 있다 (로그인하다 끊겼으면 더 오래)
    const ended = Date.now() - (from.endedAt ?? 0);
    const maybeSecret = from.status === 'connecting' || ended < (from.asked ? 10000 : 3000);
    const asking = others.filter((t) => t.asking);
    if (asking.length) {
      const hidden = asking.filter((t) => t.asking !== 'id' && t.asking !== 'yes/no');
      const passwords = hidden.filter((t) => t.asking === 'password');
      // 비밀번호를 치려던 것일 수 있는데 비밀번호를 묻는 탭이 없으면 넘기지 않는다 (ID 칸 등에서는 화면에 찍힌다).
      // 다만 y나 n으로 시작하면 신원 확인(yes/no)의 답으로 본다 (마지막에 연 탭이 아직 접속 중이어도 yes를 한 번만 치게)
      if (maybeSecret && !hidden.some((t) => /pass|암호|비밀/.test(t.asking))) {
        return (/^[yn]/i.test(data) && asking.find((t) => t.asking === 'yes/no')) || from;
      }
      const first = passwords.length ? passwords : hidden.length ? hidden : asking;
      return first.find((t) => this.lineOf(t) === undefined) ?? first[0];
    }
    // 보고 있는 탭이 끊겨 있으면 로그인한 탭에 친다. 곧 비밀번호를 물을 탭이 있을 때도 잠시 동안은 넘기지 않는다
    if (!from.endedAt || maybeSecret || (ended < 10000 && others.some((t) => t.status === 'connecting'))) return from;
    return others.find((t) => t.status === 'connected') ?? from;
  }

  /** from을 보면서 치면 들어가는 곳: 대표 탭(to), 이어서 치는 줄의 번호(no), 함께 받는 탭들(tabs). stay: 묻는 탭이 있어도 from에 친다 */
  private route(from: Tab, data: string, stay = false) {
    const isText = TEXT_INPUT.test(data);
    const stop = STOP_KEY.test(data);
    let to = from;
    const line = this.lineOf(from);
    const typing = this.lines.get(from.id);
    // 함께 치던 줄이 이 탭에서만 끝났다 (끊겼거나 비밀번호를 물음). 쉬지 않고 치는 중이면 나머지 탭에 마저 친다 (반쪽 명령이 남지 않게)
    const cut = !stop && typing && (from.endedAt || (line === undefined && this.cursorState(from) === 'secret'));
    const mates = cut ? this.terminalTabs.filter((t) => t.id !== from.id && !t.endedAt && this.inBroadcast(t) && this.lines.get(t.id)?.no === typing.no) : [];
    const mate = mates.find((t) => this.lineOf(t) !== undefined);
    if (mate && Date.now() - typing!.at < 500) to = mate;
    else if (isText && !stay && (line === undefined || mates.length)) to = this.lead(from, data);
    const no = to === from && mates.length ? undefined : this.lineOf(to);
    const secret = no === undefined ? this.secretOf(to) : this.lines.get(to.id)!.secret;
    const tabs = this.terminalTabs.filter((t) => {
      if (t.id === to.id) return true;
      if (!this.inBroadcast(t)) return false;
      // 치는 도중에 묻기 시작했거나 로그인한 탭은 다음 줄부터 받는다 (비밀번호나 명령의 뒷부분만 들어가지 않게)
      if (to.asking) return t.asking === to.asking && this.lineOf(t) === no;
      if (to.status !== 'connected' || t.status !== 'connected') return false;
      if (stop || (no !== undefined && this.lineOf(t) === no)) return true; // 멈추는 키는 무엇을 하던 중이든 모두 받는다
      if (this.secretOf(t) !== secret) return false;
      if (no === undefined) return true;
      if (secret) return false;
      // 함께 vim 등을 쓰는 중이면 도중에 다시 넣은 탭도 받는다 (":wq"나 "q"를 못 받고 남지 않게)
      const inProgram = this.lines.get(to.id)!.program && this.commands.has(t.id) && this.cursorState(t) !== 'empty';
      return inProgram || Math.max(t.joinedNo, to.joinedNo) < no;
    });
    return { to, no, tabs };
  }

  /** 동시 입력에서 뺀 탭(from)을 보면서 친 것을 받을 탭. 뺀 탭을 눌러도 거기에만 써지지 않게 들어 있는 탭에 치고, 그 탭에 답하는 것 등이면 from이다 */
  private standIn(from: Tab, data: string): Tab {
    const view = this.activeTab;
    // 이미 다른 탭으로 옮겼는데 키보드 포커스가 아직 따라가지 못했다
    if (view && view.id !== from.id && this.terminalTabs.includes(view)) return view.excluded ? this.standIn(view, data) : view;
    if (this.meantFor(from, data)) return from;
    const next = this.nextTo(from);
    // 들어 있는 탭이 모두 접속 중이거나 끊겼으면 칠 곳이 여기뿐이다
    if (!next?.asking && next?.status !== 'connected') return from;
    // 여기에 치기 시작한 것은 마저 여기에 친다 (반쪽 명령이 가지 않게): 칠 곳이 여기뿐일 때 시작한 줄, less를 q로 끝내고 쉬지 않고 이어서 친 명령 등
    const line = this.lines.get(from.id);
    return line && (Date.now() - line.at < 250 || (line.alone && this.lineOf(from) !== undefined)) ? from : next;
  }

  /** 뺀 탭을 보면서 친 것이 그 탭에 치려는 것인가. 다른 서버로 가면 안 되는 것(비밀번호, 멈추는 키 등)만이고, 셸에 친 명령은 아니다 */
  private meantFor(tab: Tab, data: string): boolean {
    if (tab.status === 'connecting') return true; // 로그인하는 중
    // 끊긴 탭: 다시 연결하는 키(Enter, Tab, Esc)와, 끊긴 줄 모르고 이어서 친 비밀번호
    if (tab.endedAt) return /^[\r\t\x1b]$/.test(data) || Date.now() - tab.endedAt < (tab.asked ? 10000 : 3000) || this.lineOf(tab) !== undefined;
    const line = this.cursorLines.get(tab.id);
    // 그 탭에서 실행 중인 것을 멈추거나 셸을 끝낸다. Ctrl+C는 연달아 누를 때가 많아, 바로 멈췄어도 잠시 동안은 그 탭의 것이다
    if (data === '\x04' || (STOP_KEY.test(data) && (!line?.idle() || Date.now() - this.stoppedAt < 1500))) return true;
    return !!line?.engaged();
  }

  /** 이 탭에서 조합하는 글자(data)가 들어갈 탭. 조합하다가 탭을 누르면(같은 탭이라도) 그 글자는 누르기 전에 가던 곳으로 가야 하므로,
   *  조합을 시작할 때부터 정해 두고 누른 뒤에는 바꾸지 않는다. aim: 이 조합에서 지금까지 정해 둔 것 */
  aimInput(tabId: string, data: string, aim?: InputAim): InputAim {
    if (aim && aim.turn !== this.turn) return aim;
    const tab = this.tabs.find((t) => t.id === tabId);
    if (!tab || !this.broadcast || tab.kind === 'ai') return { to: tabId, turn: this.turn };
    const from = tab.excluded ? this.standIn(tab, data) : (this.typedAway === tabId && this.activeTab) || tab;
    return { to: from.excluded ? from.id : this.route(from, data).to.id, turn: this.turn };
  }

  /** 조합이 끝난 글자를 넣는다. 조합하는 사이에 탭을 눌렀으면 정해 둔 곳(aim)에 넣고, 보는 탭은 누른 대로 둔다 */
  commitInput(fromId: string, data: string, aim: InputAim) {
    const stay = aim.turn !== this.turn && this.tabs.some((t) => t.id === aim.to);
    this.sendInput(stay ? aim.to : fromId, data, false, stay);
  }

  /** 친 글자가 from 대신 to로 갔다: 치는 곳이 보이게 보는 탭도 옮긴다. 키보드 포커스는 그 탭의 화면이 가져간다. typedIn: 치고 있는 탭 */
  private follow(from: Tab, to: Tab, typedIn: string) {
    if (this.hidden.includes(from.id)) this.peek = from.id;
    this.active = to.id;
    this.picked = this.home = null;
    this.typedAway = typedIn;
  }

  /** mouse: 글자를 친 것이 아니라 마우스를 움직여 생긴 입력 (vim 등에서 휠을 굴리면 화살표 키로 바뀌어 온다)
   *  stay: fromId가 받을 탭이다. 다른 탭으로 넘기거나 보는 탭을 옮기지 않는다 */
  sendInput(fromId: string, data: string, mouse = false, stay = false) {
    const typedIn = fromId;
    let from = this.tabs.find((t) => t.id === fromId);
    if (!from) return;
    // AI 탭에 친 것은 그 탭에만 간다. AI 탭은 동시 입력의 받는 쪽에도 들지 않는다 (terminalTabs)
    if (from.kind === 'ai') return void this.inputHandlers.get(fromId)?.(data, true);
    mouse ||= MOUSE_REPORT.test(data);
    if (this.broadcast && from.excluded && !stay) {
      // 마우스는 누른 칸의 것이다
      if (mouse) return void this.inputHandlers.get(fromId)?.(data, true);
      const to = this.standIn(from, data);
      if (to.id !== from.id && to.id !== this.activeId) this.follow(from, to, typedIn);
      from = to;
      fromId = to.id;
    }
    if (!this.broadcast || from.excluded) {
      if (this.broadcast && from.endedAt && TEXT_INPUT.test(data)) from.endedAt = Date.now(); // 아래와 같이, 치는 동안에는 갓 끊긴 것과 같다
      if (STOP_KEY.test(data)) this.stoppedAt = Date.now();
      this.deliver([from], data, fromId, this.lineOf(from));
      if (data.includes('\r')) this.commands.set(from.id, 0); // 혼자 친 명령이다
      return;
    }
    // 친 글자를 따라 보는 탭을 옮겼는데 키보드 포커스가 아직 따라가지 못했으면, 보는 탭에 친 것이다
    if (!mouse && typedIn === this.typedAway && this.activeTab) {
      from = this.activeTab;
      fromId = from.id;
    } else if (!mouse && typedIn === this.active) this.typedAway = ''; // 이제 따라갔다
    if (this.picked === from.id && this.pickExpired(from)) this.picked = null;
    const { to, no, tabs } = this.route(from, data, stay);
    // 끊긴 탭에 치는 동안에는 갓 끊긴 것과 같다 (치던 것의 뒷부분이 넘어가지 않게)
    if (TEXT_INPUT.test(data) && to.id === from.id && from.endedAt) from.endedAt = Date.now();
    if (to.id !== from.id && !stay) this.follow(from, to, typedIn);
    this.deliver(tabs, data, fromId, no);
    if (!MOUSE_REPORT.test(data)) this.typedAt = Date.now();
  }

  /** 탭들에 같은 입력을 넣는다. no: 이어서 치는 줄의 번호 (새 줄이면 없음) */
  private deliver(tabs: Tab[], data: string, fromId?: string, no?: number) {
    const typed = !MOUSE_REPORT.test(data);
    if (typed && no === undefined) {
      no = ++this.lineSeq;
      // 줄을 시작할 때 받지 않은 탭은 도중에 끼지 않는다
      for (const t of this.terminalTabs) if (!tabs.includes(t) && this.inBroadcast(t)) t.joinedNo = no;
    }
    const enter = ++this.lineSeq;
    for (const t of tabs) {
      if (typed) this.track(t, data, no!, enter);
      this.delivering = true;
      this.inputHandlers.get(t.id)?.(data, t.id === fromId);
      this.delivering = false;
    }
  }

  /** 이 탭에 치던 줄이 남았는지, 함께 받은 명령이 무엇인지 적어 둔다 */
  private track(tab: Tab, data: string, no: number, enter: number) {
    if (tab.asking && /^[\x03\x04]$/.test(data)) this.quit.add(tab.id);
    const prev = this.lines.get(tab.id);
    const line = prev?.no === no ? prev : undefined; // 이어서 치는 줄
    const secret = line ? line.secret : this.secretOf(tab);
    const shell = tab.status === 'connected' && !secret;
    // 질문에 답한 것이 아니라 명령을 친 것이다 (여러 줄을 붙여넣으면 앞줄이 실행된다)
    if (data.includes('\r') && !tab.asking && !secret) this.commands.set(tab.id, enter);
    // 남은 글자 수. 셸에서는 빈 줄에서 시작했을 때만 안다. 모두 지웠으면(0) 치던 줄이 없는 것이다
    const state = this.cursorState(tab);
    const start = shell ? (state === 'empty' || state === 'wait' ? 0 : Infinity) : (prev?.len ?? 0);
    const len = typedLength(line?.len ?? start, data);
    const program = line ? line.program : shell && state !== 'empty';
    const typing = TEXT_INPUT.test(data) || tab.asking || line || (shell && HISTORY_KEY.test(data));
    const alone = line ? line.alone : this.broadcast && tab.excluded && !this.cursorLines.get(tab.id)?.engaged();
    if (LINE_END.test(data) || len === 0 || (!shell && data === '\x15')) this.lines.delete(tab.id);
    else if (typing) this.lines.set(tab.id, { no, at: Date.now(), len, program, secret, alone });
    else if (this.lineOf(tab) === undefined) this.lines.delete(tab.id); // 지난 줄은 이미 끝났다
  }

  /** 칸의 동시 입력 단추: 이 탭을 빼거나 다시 넣는다 */
  toggleExcluded(tab: Tab) {
    tab.excluded = !tab.excluded;
    if (this.picked === tab.id) this.picked = null; // 이 탭을 누른 까닭이 끝났다
    if (tab.id === this.activeId) this.home = null;
    if (!tab.excluded) this.rejoin(tab);
    // 뺀 탭을 눌러 답을 치려는 중일 수 있으므로, 보고 있는 탭을 뺐거나 묻고 있는 탭을 넣었을 때만 옮긴다
    if (tab.id === this.activeId || (tab.asking && !tab.excluded)) this.leaveExcluded();
    this.typedAway = '';
    this.focusTick++; // 누른 단추(또는 조합하던 칸)에 남은 포커스를 보는 터미널로 돌려준다
  }

  /** 동시 입력에 다시 들어온 탭: 다른 탭에 치던 줄은 받지 않고 다음 줄부터 받는다. 묻고 있으면 그 탭에 치려는 것이므로, 전에 누른 탭은 이제 상관없다 */
  private rejoin(tab: Tab) {
    tab.joinedNo = ++this.lineSeq;
    if (tab.asking) this.picked = null;
  }

  /** 보고 있는 탭이 동시 입력에서 뺀 탭이면 들어 있는 탭으로 옮긴다 (그대로 두면 치는 비밀번호가 뺀 탭에 들어간다) */
  private leaveExcluded() {
    const from = this.activeTab;
    const next = this.broadcast && from?.excluded && this.nextTo(from);
    if (next) this.active = next.id;
  }

  /** 뺀 탭(from) 대신 칠, 동시 입력에 들어 있는 탭: 묻거나 로그인한 탭 가운데 뺀 탭을 누르기 전에 보던 탭, 함께 치던 줄이 남아 있는 탭,
   *  로그인한 탭(글자를 치면 묻는 탭이 먼저 받는다), 비밀번호를 묻는 탭, 맨 앞 탭 순서 */
  private nextTo(from: Tab): Tab | undefined {
    const rest = this.terminalTabs.filter((t) => this.inBroadcast(t));
    const ready = rest.filter((t) => t.asking || t.status === 'connected');
    const no = this.lineOf(from);
    return (
      ready.find((t) => t.id === this.home) ??
      ready.find((t) => no !== undefined && this.lineOf(t) === no) ??
      ready.find((t) => t.status === 'connected') ??
      ready.find((t) => /pass|암호|비밀/.test(t.asking)) ??
      ready[0] ??
      rest.find((t) => !t.endedAt) ??
      rest[0]
    );
  }

  // ── 세션 저장소 ────────────────────────────────
  async saveSession(session: Session): Promise<Session> {
    const saved = await api.saveSession(session);
    await this.reloadSessions();
    return saved;
  }

  async removeSession(session: Session) {
    if (!(await this.confirm(t('confirm.deleteSession', { name: session.name }), true))) return;
    await this.store(() => api.deleteSessions([session.id]));
  }

  /**
   * 폴더를 parent 아래로 옮긴다. targetId(같은 parent 안의 폴더)가 있으면 그 앞/뒤에, 없으면 맨 뒤에.
   * 같은 parent 안 형제 폴더들의 순서 번호를 1부터 다시 매긴다.
   */
  async placeFolder(folderId: string, parent: string, targetId?: string, position: 'before' | 'after' = 'before') {
    const folder = this.folders.find((f) => f.id === folderId);
    if (!folder || folderId === parent || folderId === targetId) return;
    // 자기 하위 폴더 안으로는 옮길 수 없음
    if (this.descendantsOf(folderId).has(parent)) return;
    const siblings = this.folders.filter((f) => f.parent === parent && f.id !== folderId).map((f) => ({ ...f }));
    let to = targetId ? siblings.findIndex((f) => f.id === targetId) : -1;
    if (to !== -1 && position === 'after') to++;
    siblings.splice(to === -1 ? siblings.length : to, 0, { ...folder, parent });
    const changed = siblings.filter((f, i) => {
      const orig = this.folders.find((o) => o.id === f.id);
      f.order = i + 1;
      return !orig || orig.order !== f.order || orig.parent !== f.parent;
    });
    if (!changed.length) return;
    await this.store(() => api.saveFolders(changed));
  }

  /** 폴더 id → "상위 / 하위" 경로 이름 */
  folderPaths = $derived.by(() => {
    const byId = new Map(this.folders.map((f) => [f.id, f]));
    const out = new Map<string, string>();
    for (const f of this.folders) {
      const names = [f.name];
      const seen = new Set([f.id]);
      for (let p = byId.get(f.parent); p && !seen.has(p.id); p = byId.get(p.parent)) {
        seen.add(p.id);
        names.unshift(p.name);
      }
      out.set(f.id, names.join(' / '));
    }
    return out;
  });

  /** 폴더 선택 목록 (맨 앞은 "폴더 없음", 나머지는 경로 이름순) */
  folderOptions = $derived([
    { id: '', label: t('sb.root') },
    ...[...this.folderPaths].map(([id, label]) => ({ id, label })).sort((a, b) => a.label.localeCompare(b.label)),
  ]);

  /** 상위 폴더 id → 하위 폴더들 (맨 위는 ''). 상위 폴더가 없어진 폴더는 맨 위로 본다 */
  childFolders = $derived.by(() => {
    const ids = new Set(this.folders.map((f) => f.id));
    const out = new Map<string, Folder[]>();
    for (const f of this.folders) {
      const p = f.parent && ids.has(f.parent) && f.parent !== f.id ? f.parent : '';
      if (!out.has(p)) out.set(p, []);
      out.get(p)!.push(f);
    }
    return out;
  });

  /** folderId와 그 하위 폴더 id 전부 */
  descendantsOf(folderId: string): Set<string> {
    const out = new Set([folderId]);
    // 도는 사이에 더한 것도 이어서 돈다
    for (const id of out) for (const f of this.childFolders.get(id) ?? []) out.add(f.id);
    return out;
  }

  /** parent가 있으면 그 폴더의 하위 폴더로 만든다 */
  async createFolder(parent = '') {
    const name = await this.prompt(t('prompt.folderName'), '');
    if (!name?.trim()) return;
    const last = Math.max(0, ...this.folders.filter((f) => f.parent === parent).map((f) => f.order));
    await this.store(() => api.saveFolders([{ id: '', name: name.trim(), parent, order: last + 1 }]));
  }

  async renameFolder(folder: Folder) {
    const name = await this.prompt(t('prompt.folderName'), folder.name);
    if (!name?.trim() || name.trim() === folder.name) return;
    await this.store(() => api.saveFolders([{ ...folder, name: name.trim() }]));
  }

  /** 폴더와 하위 폴더, 그 안의 세션을 모두 지운다 */
  async removeFolder(folder: Folder) {
    const ids = this.descendantsOf(folder.id);
    const sessions = this.sessions.filter((s) => ids.has(s.folder)).length;
    const msg = t('confirm.deleteFolder', { name: folder.name, f: ids.size - 1, s: sessions });
    if (!(await this.confirm(msg, true))) return;
    await this.store(() => api.deleteFolder(folder.id));
  }

  // ── 세션 내보내기 / 불러오기 ──────────────────
  async exportSessions(includePasswords: boolean) {
    if (includePasswords && !(await this.confirm(t('xfer.pwWarning')))) return;
    const date = new Date().toLocaleDateString('sv-SE'); // 이 PC의 날짜, YYYY-MM-DD
    const path = await saveFile({
      defaultPath: `seonterm-sessions-${date}.json`,
      filters: [{ name: 'SeonTerm sessions', extensions: ['json'] }],
    });
    if (!path) return;
    try {
      const n = await api.exportSessions(path, includePasswords);
      this.toast(t('xfer.exported', { n }), 'success');
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** SeonTerm이 내보낸 파일 불러오기. 넣었으면 true */
  async importSessions(): Promise<boolean> {
    const path = await openFile({
      multiple: false,
      filters: [{ name: 'SeonTerm sessions', extensions: ['json'] }],
    });
    if (typeof path !== 'string') return false;
    try {
      await this.imported(await api.importSessions(path));
      return true;
    } catch (e) {
      this.toast(String(e), 'error');
      return false;
    }
  }

  /** 가져온 세션을 목록에 보이고 결과를 알린다 */
  async imported(r: api.ImportResult) {
    await this.reloadSessions();
    const extra = [r.skipped && t('xfer.skipped', { n: r.skipped }), r.invalid && t('xfer.invalid', { n: r.invalid })].filter(Boolean).join(', ');
    this.toast(t('xfer.imported', { n: r.added, f: r.folders_added }) + (extra && ` (${extra})`), r.added || !r.invalid ? 'success' : 'error');
  }

  async saveSettings(next: AppSettings) {
    clearTimeout(this.fontSaveTimer); // next에 글자 크기도 들어 있다. 저장을 기다리는 사이에 이 타이머가 돌면 바꾸기 전 설정으로 덮어쓴다
    await api.saveSettings(next);
    this.settings = { ...next };
  }

  // ── 공용 UI ────────────────────────────────────
  openMenu(e: MouseEvent, items: MenuItem[]) {
    e.preventDefault();
    e.stopPropagation();
    this.menu = { x: e.clientX, y: e.clientY, items };
  }

  /** 알림. 오류는 직접 닫을 때까지(또는 15초) 남아 있어서 내용을 읽고 복사할 수 있다 */
  toast(text: string, kind: Toast['kind'] = 'info') {
    const id = ++toastSeq;
    this.toasts.push({ id, text, kind });
    setTimeout(() => this.dismissToast(id), kind === 'error' ? 15000 : 3000);
  }

  dismissToast(id: number) {
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  /**
   * 서버 신원 확인 오류면 지문을 보여주고 승인받아 known_hosts에 등록한다.
   * true = 승인·등록 완료(다시 접속하면 됨), false = 거절했거나 신원 확인 오류가 아님
   */
  async confirmHostKey(err: unknown, session: Session | null): Promise<boolean> {
    const k = api.parseHostKeyError(err);
    return !!k && this.askOnce(`${k.host}:${k.port}|${k.fp}`, () => this.askHostKey(k, session));
  }
  /** FTPS·RDP 서버 인증서의 지문을 보여 주고 승인받아 저장한다. true = 저장했음(다시 접속하면 됨), false = 거절. 저장하지 못하면 오류를 던진다 */
  confirmCert(c: api.CertAsk): Promise<boolean> {
    const host = `${c.host}:${c.port}`;
    return this.askOnce(`${c.kind}|${host}|${c.fp}`, async () => {
      const msg = t(`${c.kind}cert.${c.changed ? 'changed' : 'unknown'}`, { host, fp: c.fp });
      if (!(await this.confirm(msg, c.changed, t(c.changed ? 'hostkey.replace' : 'hostkey.trust')))) return false;
      await api.trustCert(c);
      return true;
    });
  }
  private asks = new Map<string, Promise<boolean>>();
  /** 같은 서버의 탭 여럿이 함께 기다리면 창 하나로 모두 답한다 */
  private askOnce(id: string, ask: () => Promise<boolean>): Promise<boolean> {
    const p = this.asks.get(id) ?? ask().finally(() => this.asks.delete(id));
    this.asks.set(id, p);
    return p;
  }
  private async askHostKey(k: NonNullable<ReturnType<typeof api.parseHostKeyError>>, session: Session | null): Promise<boolean> {
    const server = `${k.host}:${k.port}`;
    if (k.changed) {
      const old = await api.hostKeySaved(k.host, k.port).catch(() => []);
      const jump = !!session?.jump_host?.trim() && cleanHost(session.host) !== k.host;
      const name = jump ? '' : (session?.name ?? '');
      if (!(await this.confirmKey({ name, server, jump, algo: k.algo, fp: 'SHA256:' + k.fp, old, kept: 0, inTab: false }))) return false;
    } else if (!(await this.confirm(t('hostkey.unknown', { host: server, fp: k.fp }), false, t('hostkey.trust')))) return false;
    try {
      await api.trustHostKey(k.host, k.port, k.fp);
      return true;
    } catch (e) {
      this.toast(String(e), 'error');
      return false;
    }
  }
  /** 바뀐 서버 키로 바꿀지 묻는다 */
  async confirmKey(key: KeyAsk): Promise<boolean> {
    return (await this.showAsk({ kind: 'confirm', title: t('hostkey.title'), message: '', value: '', danger: true, okLabel: t('hostkey.replaceKey'), key })) !== null;
  }

  /** 확인창이 이미 떠 있으면 줄을 세웠다가 앞의 것이 닫히면 띄운다
   *  (예전에는 덮어써서 앞의 확인을 기다리던 쪽이 영원히 멈췄음 — 예: SFTP 탭 두 개가 동시에 서버 신원 확인) */
  private askQueue: AskState[] = [];
  private showAsk(a: Omit<AskState, 'resolve'>): Promise<string | null> {
    return new Promise((done) => {
      const ask: AskState = {
        ...a,
        resolve: (v) => {
          done(v);
          if (!this.ask) this.ask = this.askQueue.shift() ?? null;
        },
      };
      // 종료할지 묻는 창은 맨 위에 그려진다. 그 아래에 뜨면 보이지 않는 창이 키를 받는다
      if (this.ask || this.quitAsk) this.askQueue.push(ask);
      else this.ask = ask;
    });
  }

  async confirm(message: string, danger = false, okLabel?: string): Promise<boolean> {
    return (await this.showAsk({ kind: 'confirm', message, value: '', danger, okLabel })) !== null;
  }

  /** 답이 둘인 물음. 취소하면 null */
  choose(title: string, message: string, okLabel: string, alt: string): Promise<'ok' | 'alt' | null> {
    return this.showAsk({ kind: 'confirm', title, message, value: 'ok', danger: false, okLabel, alt }) as Promise<'ok' | 'alt' | null>;
  }

  prompt(message: string, value: string): Promise<string | null> {
    return this.showAsk({ kind: 'prompt', message, value, danger: false });
  }
}

export const app = new AppStore();
