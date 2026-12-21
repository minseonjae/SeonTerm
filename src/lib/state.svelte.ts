// 앱 전체 상태 (Svelte 5 runes). 컴포넌트는 `app`을 import해서 읽고 메서드로 바꾼다.
import { open as openFile, save as saveFile } from '@tauri-apps/plugin-dialog';
import * as api from './api';
import { t } from './i18n';
import type { ActionId } from './shortcuts';
import {
  DEFAULT_SETTINGS,
  FONT_MAX,
  FONT_MIN,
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
  | { mode: 'new'; type: SessionType; folder: string }
  | { mode: 'edit'; session: Session };

export interface MenuItem {
  label?: string;
  icon?: string;
  danger?: boolean;
  divider?: boolean;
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

interface AskState {
  kind: 'confirm' | 'prompt';
  message: string;
  value: string;
  danger: boolean;
  /** 확인 버튼 문구 (없으면 위험=삭제, 아니면 확인) */
  okLabel?: string;
  resolve: (v: string | null) => void;
}

/** 터미널 탭이 등록하는 입력 처리기 (동시 입력 시 다른 탭에서도 호출됨) */
/** fromSelf: 이 탭에서 직접 친 입력인지 (false면 동시입력으로 다른 탭에서 온 것) */
type InputHandler = (data: string, fromSelf: boolean) => void;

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
  remove(key: string) {
    try {
      localStorage.removeItem(`seonterm.${key}`);
    } catch {
      /* 무시 */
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
  sessions = $state<Session[]>([]);
  folders = $state<Folder[]>([]);
  settings = $state<AppSettings>({ ...DEFAULT_SETTINGS });

  tabs = $state<Tab[]>([]);
  activeId = $state<string | null>(null);
  layout = $state<Layout>('single');
  /** 분할 화면에서 뺀 탭 (분할 버튼 오른쪽 클릭으로 고름). 뺀 탭을 탭 줄에서 고르면 다시 보이게 된다 */
  splitHidden = $state<string[]>([]);
  broadcast = $state(false);
  /** 늘리면 지금 보고 있는 터미널이 키보드 포커스를 다시 가져간다 (도구 막대 버튼을 누른 뒤 등) */
  focusTick = $state(0);

  dialog = $state<DialogState | null>(null);
  settingsOpen = $state(false);
  menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);
  ask = $state<AskState | null>(null);
  toasts = $state<Toast[]>([]);
  monitor = $state<Record<string, MonitorData>>({});

  private inputHandlers = new Map<string, InputHandler>();

  // 아래 값들은 $derived라서 탭·배치가 바뀔 때만 다시 계산한다 (탭마다 여러 번 읽힘)
  readonly activeTab: Tab | undefined = $derived(this.tabs.find((t) => t.id === this.activeId));

  readonly terminalTabs: Tab[] = $derived(this.tabs.filter((t) => t.kind === 'ssh' || t.kind === 'local'));

  /** 이 탭이 지금 동시입력을 받는지 (빼지 않았고, 분할 화면에 보이고, 연결된 터미널) */
  receivesBroadcast(tab: Tab): boolean {
    return (
      this.broadcast &&
      (tab.kind === 'ssh' || tab.kind === 'local') &&
      !tab.excluded &&
      tab.status === 'connected' &&
      this.visibleIds.includes(tab.id)
    );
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
      return this.splitPool.filter((t) => t.id === active.id || !this.splitHidden.includes(t.id)).map((t) => t.id);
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
    // 켤 때 터미널이 아닌 탭을 보고 있었다면 첫 터미널 탭으로 전환
    if (this.broadcast && this.activeTab && !this.terminalTabs.includes(this.activeTab)) {
      const first = this.terminalTabs[0];
      if (first) this.activeId = first.id;
    }
    // Windows(WebView2)는 누른 버튼에 포커스가 남아, 이어서 치는 키가 터미널 대신 버튼으로 간다
    // (스페이스·Enter는 동시입력을 다시 끔) → 터미널로 포커스를 돌려준다
    this.focusTick++;
  }

  // ── 초기 로드 ───────────────────────────────────
  async init() {
    // 셸 목록은 기다리지 않는다 (Windows의 WSL 조회가 늦어도 앱 시작이 막히지 않게)
    this.loadShells();
    try {
      this.settings = { ...DEFAULT_SETTINGS, ...(await api.getSettings()) };
    } catch (e) {
      console.error('settings load failed', e);
    }
    await this.reloadSessions();
    api.setUtcOffset().catch(() => {});
    api.onMonitorData((d) => {
      // 탭을 닫은 직후 도착한 값은 버린다 (닫힌 탭의 항목이 다시 생기지 않게)
      if (this.tabs.some((t) => t.id === d.session_id)) this.monitor[d.session_id] = d;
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
    try {
      if (this.settings.restore_tabs) this.restoreTabs();
    } catch (e) {
      console.error('tab restore failed', e);
    } finally {
      // 분할 방식은 저장하지 않는다 (켤 때마다 단일 화면). 예전 버전이 남긴 값은 지운다
      localStore.remove('layout');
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

  /** 셸을 골라 로컬 터미널을 여는 메뉴 (도구 모음·탭 줄의 + 버튼) */
  async openShellMenu(x: number, y: number) {
    const list = await this.loadShells();
    const items: MenuItem[] = list.map((s) => ({
      label: this.shellLabel(s),
      // 설정의 기본 셸에 체크 표시
      icon: s.id === this.settings.default_shell ? 'ti-check' : 'ti-prompt',
      action: () => this.openLocal(s.id),
    }));
    if (!items.length) items.push({ label: t('shell.auto'), icon: 'ti-prompt', action: () => this.openLocal('') });
    this.menu = { x, y, items };
  }

  /** 초기 로드(탭 복원 포함)가 끝났는지 — 끝나기 전에는 탭 목록을 저장하지 않는다 */
  ready = $state(false);

  // ── 탭 복원 (localStorage) ─────────────────────
  /** 열린 탭 목록 저장. 저장 세션은 id만, 빠른 연결은 비밀번호(점프 호스트 비밀번호 포함)를 뺀 정보만 남긴다 */
  persistTabs() {
    const list = this.tabs.map((t) => {
      const saved = !!t.session && this.sessions.some((s) => s.id === t.session!.id);
      return {
        kind: t.kind,
        // 로컬 셸 탭은 어떤 셸이었는지 기억한다
        shell: t.kind === 'local' ? (t.shell ?? '') : undefined,
        sessionId: saved ? t.session!.id : null,
        quick: t.session && !saved ? { ...t.session, password: '', jump_password: '' } : null,
        active: t.id === this.activeId,
      };
    });
    localStore.set('tabs', JSON.stringify(list));
  }

  private restoreTabs() {
    let list: { kind: TabKind; shell?: string; sessionId: string | null; quick: Session | null; active: boolean }[] = [];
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
      if (item.active && this.tabs.length > before) activeTab = this.tabs[this.tabs.length - 1].id;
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
  /** 활성 터미널에 찾기 창을 열라는 신호 (값이 바뀔 때마다 한 번) */
  findRequest = $state(0);

  runAction(action: ActionId) {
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
        this.findRequest++;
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

  // ── 탭별 도구 버튼 (활성 탭일 때 탭 줄 오른쪽에 표시) ─────
  /** 탭 id → 버튼 목록. RDP 탭 등이 열릴 때 등록하고 닫힐 때 지운다 */
  paneActions = $state<Record<string, PaneAction[]>>({});

  // ── 동시 붙여넣기 / 일괄 생성 ──────────────────
  multiPasteOpen = $state(false);
  /** IP 범위로 세션 일괄 생성 창 (folder = 기본 폴더) */
  bulkOpen = $state<{ folder: string } | null>(null);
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

  /** 여러 세션을 한 폴더로 이동 */
  async moveSessions(ids: string[], folder: string) {
    const moving = new Set(ids);
    const picked = this.sessions.filter((s) => moving.has(s.id)).map((s) => ({ ...s, folder }));
    await this.saveOrder([...this.sessions.filter((s) => !moving.has(s.id)).map((s) => ({ ...s })), ...picked]);
  }

  /** 세션 목록 순서대로 순서 번호를 1부터 매기고, 순서나 폴더가 바뀐 세션만 한 번에 저장 */
  private async saveOrder(list: Session[]) {
    const byId = new Map(this.sessions.map((o) => [o.id, o]));
    const changed = list.filter((s, i) => {
      const orig = byId.get(s.id);
      s.order = i + 1;
      return !orig || orig.order !== s.order || orig.folder !== s.folder;
    });
    if (!changed.length) return;
    await this.store(() => api.saveSessions(changed));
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
    for (const id of tabIds) this.inputHandlers.get(id)?.(data, false);
  }

  async reloadSessions() {
    try {
      const [sessions, folders] = await Promise.all([api.getSessions(), api.getFolders()]);
      this.sessions = sessions.sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));
      // 순서 번호가 있는 폴더가 앞, 없는(0) 폴더는 이름순으로 뒤
      const ord = (f: Folder) => (f.order ? f.order : Number.MAX_SAFE_INTEGER);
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
    const names = new Set(this.tabs.filter((t) => t.id !== exceptId).map((t) => t.title));
    if (!names.has(base)) return base;
    let n = 2;
    while (names.has(`${base} (${n})`)) n++;
    return `${base} (${n})`;
  }

  /** 탭 이름 바꾸기 (다른 탭과 겹치면 뒤에 번호) */
  renameTab(id: string, base: string) {
    const tab = this.tabs.find((t) => t.id === id);
    if (tab) tab.title = this.uniqueTitle(base, id);
  }

  private addTab(kind: TabKind, title: string, session: Session | null, shell?: string): Tab {
    const tab: Tab = {
      id: `tab-${Date.now()}-${++tabSeq}`,
      kind,
      title: this.uniqueTitle(title),
      session,
      shell,
      status: kind === 'local' ? 'connected' : 'connecting',
      excluded: false,
    };
    this.tabs.push(tab);
    this.activeId = tab.id;
    return tab;
  }

  /** 최근 접속한 저장 세션 id (최신이 앞, 이 PC에만 저장) */
  recent = $state<string[]>(localStore.getList('recent').slice(0, RECENT_MAX));

  /** track = false면 최근 접속에 남기지 않는다 (앱 시작 때 탭 복원) */
  openSession(session: Session, track = true) {
    if (track && this.sessions.some((s) => s.id === session.id)) {
      this.setRecent([session.id, ...this.recent.filter((id) => id !== session.id)]);
    }
    const title = session.name || session.host;
    this.addTab(kindOf(session.session_type), title, { ...session });
  }

  private setRecent(ids: string[]) {
    this.recent = ids.slice(0, RECENT_MAX);
    localStore.set('recent', JSON.stringify(this.recent));
  }

  /** 로컬 터미널 열기. shellId가 없으면 설정의 기본 셸, 빈 문자열이면 OS 기본 셸.
   *  제목은 셸 이름 (목록을 아직 못 읽었거나 모르는 셸이면 'Local' — 터미널이 시작될 때 이름으로 바꾼다) */
  openLocal(shellId?: string) {
    const shell = shellId ?? this.settings.default_shell ?? '';
    const name = shell ? this.shells.find((s) => s.id === shell)?.name : undefined;
    this.addTab('local', name ?? 'Local', null, shell);
  }

  /** 탭이 들고 있는 세션 복사본을 저장된 최신 값으로 바꾸고 돌려준다
   *  (탭을 연 뒤 세션을 편집했으면 다시 연결할 때 고친 값으로 접속하게). 저장되지 않은 빠른 연결은 그대로 */
  refreshSession(tabId: string): Session | null {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (!tab?.session) return null;
    const latest = this.sessions.find((s) => s.id === tab.session!.id);
    if (latest) tab.session = { ...latest };
    return tab.session;
  }

  /** 같은 서버에 다른 계정으로 새 탭 (login as: 부터 다시 입력) */
  reconnectAs(tabId: string) {
    const s = this.refreshSession(tabId);
    if (s) this.openSession({ ...s, username: '', password: '' });
  }

  reconnect(tabId: string) {
    const tab = this.tabs.find((t) => t.id === tabId);
    const s = this.refreshSession(tabId);
    if (s) this.openSession(s);
    else if (tab?.kind === 'local') this.openLocal(tab.shell ?? '');
  }

  setStatus(tabId: string, status: Tab['status'], error?: string) {
    const tab = this.tabs.find((t) => t.id === tabId);
    if (tab) {
      tab.status = status;
      tab.error = error;
    }
  }

  activate(tabId: string) {
    this.activeId = tabId;
  }

  closeTab(tabId: string) {
    const idx = this.tabs.findIndex((t) => t.id === tabId);
    if (idx === -1) return;
    this.tabs.splice(idx, 1);
    delete this.monitor[tabId];
    if (this.splitHidden.includes(tabId)) this.splitHidden = this.splitHidden.filter((id) => id !== tabId);
    if (this.activeId === tabId) {
      this.activeId = this.tabs[Math.min(idx, this.tabs.length - 1)]?.id ?? null;
    }
  }

  closeOthers(tabId: string) {
    for (const t of this.tabs) if (t.id !== tabId) delete this.monitor[t.id];
    this.tabs = this.tabs.filter((t) => t.id === tabId);
    this.splitHidden = this.splitHidden.filter((id) => id === tabId);
    this.activeId = tabId;
  }

  /** 탭을 모두 닫는다 */
  closeAll() {
    this.monitor = {};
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
    for (const t of this.tabs) if (!keepIds.has(t.id)) delete this.monitor[t.id];
    this.tabs = keep;
    this.splitHidden = this.splitHidden.filter((id) => keepIds.has(id));
    if (!this.activeId || !keepIds.has(this.activeId)) this.activeId = tabId;
  }

  cycleTab(dir: 1 | -1) {
    if (this.tabs.length < 2) return;
    const idx = this.tabs.findIndex((t) => t.id === this.activeId);
    this.activeId = this.tabs[(idx + dir + this.tabs.length) % this.tabs.length].id;
  }

  // ── 터미널 입력 (동시 입력 지원) ───────────────
  registerInput(tabId: string, handler: InputHandler) {
    this.inputHandlers.set(tabId, handler);
  }

  unregisterInput(tabId: string) {
    this.inputHandlers.delete(tabId);
  }

  // ── 키보드 포커스 되돌리기 (창의 다른 곳을 누른 뒤 친 글자를 지금 보는 탭으로) ──
  private focusHandlers = new Map<string, () => void>();
  registerFocus(tabId: string, focus: () => void) {
    this.focusHandlers.set(tabId, focus);
  }
  unregisterFocus(tabId: string) {
    this.focusHandlers.delete(tabId);
  }
  /** 지금 보는 탭에 바로(같은 키 입력 중에) 포커스를 준다. 줄 수 있으면 그 탭을 돌려준다 */
  focusActivePane(): Tab | undefined {
    const tab = this.activeTab;
    const focus = tab && this.focusHandlers.get(tab.id);
    if (!focus) return undefined;
    focus();
    return tab;
  }

  /** 동시 입력은 "연결됨" 상태인 탭끼리만 주고받는다.
   *  끊김·연결 확인·ID/비밀번호 입력(로그인 전) 중인 탭은 다른 탭 입력을 받지도, 자기 키를 퍼뜨리지도 않는다
   *  (다시 연결하려고 누른 Enter가 다른 탭에서 실행되거나, 다른 탭 키가 비밀번호 칸에 들어가는 일 방지) */
  sendInput(fromId: string, data: string) {
    const from = this.tabs.find((t) => t.id === fromId);
    if (this.broadcast && from && !from.excluded && from.status === 'connected') {
      // 분할 화면에서 뺀(보이지 않는) 탭에는 보내지 않는다
      const shown = new Set(this.visibleIds);
      for (const t of this.terminalTabs) {
        if (t.id === fromId || (!t.excluded && t.status === 'connected' && shown.has(t.id))) this.inputHandlers.get(t.id)?.(data, t.id === fromId);
      }
    } else {
      this.inputHandlers.get(fromId)?.(data, true);
    }
  }

  // ── 세션 저장소 ────────────────────────────────
  async saveSession(session: Session): Promise<Session> {
    const saved = await api.saveSession(session);
    await this.reloadSessions();
    return saved;
  }

  async removeSession(session: Session) {
    if (!(await this.confirm(t('confirm.deleteSession', { name: session.name }), true))) return;
    await this.store(() => api.deleteSession(session.id));
  }

  /**
   * 세션을 folder로 옮긴다. targetId가 있으면 그 세션의 앞(before)/뒤(after)에, 없으면 맨 뒤에.
   */
  async moveSession(sessionId: string, folder: string, targetId?: string, position: 'before' | 'after' = 'before') {
    const list = this.sessions.map((s) => ({ ...s }));
    const from = list.findIndex((s) => s.id === sessionId);
    if (from === -1 || sessionId === targetId) return;
    const [moved] = list.splice(from, 1);
    moved.folder = folder;
    let to = targetId ? list.findIndex((s) => s.id === targetId) : -1;
    if (to !== -1 && position === 'after') to++;
    list.splice(to === -1 ? list.length : to, 0, moved);
    await this.saveOrder(list);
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
    const siblings = this.folders.filter((f) => (f.parent ?? '') === parent && f.id !== folderId).map((f) => ({ ...f }));
    let to = targetId ? siblings.findIndex((f) => f.id === targetId) : -1;
    if (to !== -1 && position === 'after') to++;
    siblings.splice(to === -1 ? siblings.length : to, 0, { ...folder, parent });
    const changed = siblings.filter((f, i) => {
      const orig = this.folders.find((o) => o.id === f.id);
      f.order = i + 1;
      return !orig || orig.order !== f.order || (orig.parent ?? '') !== f.parent;
    });
    await this.store(() => Promise.all(changed.map((f) => api.saveFolder(f))));
  }

  /** 폴더 id → "상위 / 하위" 경로 이름 */
  folderPaths = $derived.by(() => {
    const byId = new Map(this.folders.map((f) => [f.id, f]));
    const out = new Map<string, string>();
    for (const f of this.folders) {
      const names = [f.name];
      const seen = new Set([f.id]);
      for (let p = byId.get(f.parent ?? ''); p && !seen.has(p.id); p = byId.get(p.parent ?? '')) {
        seen.add(p.id);
        names.unshift(p.name);
      }
      out.set(f.id, names.join(' / '));
    }
    return out;
  });

  /** 폴더 선택 목록 (경로 이름순) */
  folderOptions = $derived(
    [...this.folderPaths].map(([id, label]) => ({ id, label })).sort((a, b) => a.label.localeCompare(b.label)),
  );

  /** folderId와 그 하위 폴더 id 전부 */
  descendantsOf(folderId: string): Set<string> {
    const out = new Set<string>([folderId]);
    for (let grew = true; grew; ) {
      grew = false;
      for (const f of this.folders) {
        if (f.parent && out.has(f.parent) && !out.has(f.id)) {
          out.add(f.id);
          grew = true;
        }
      }
    }
    return out;
  }

  /** parent가 있으면 그 폴더의 하위 폴더로 만든다 */
  async createFolder(parent = '') {
    const name = await this.prompt(t('prompt.folderName'), '');
    if (!name?.trim()) return;
    const last = Math.max(0, ...this.folders.filter((f) => (f.parent ?? '') === parent).map((f) => f.order ?? 0));
    await this.store(() => api.saveFolder({ id: '', name: name.trim(), parent, order: last + 1 }));
  }

  async renameFolder(folder: Folder) {
    const name = await this.prompt(t('prompt.folderName'), folder.name);
    if (!name?.trim() || name.trim() === folder.name) return;
    await this.store(() => api.saveFolder({ ...folder, name: name.trim() }));
  }

  /** 폴더와 하위 폴더, 그 안의 세션을 모두 지운다 */
  async removeFolder(folder: Folder) {
    const ids = this.descendantsOf(folder.id);
    const sessions = this.sessions.filter((s) => s.folder && ids.has(s.folder)).length;
    const msg = t('confirm.deleteFolder', { name: folder.name, f: ids.size - 1, s: sessions });
    if (!(await this.confirm(msg, true))) return;
    await this.store(() => api.deleteFolder(folder.id));
  }

  // ── 세션 내보내기 / 불러오기 ──────────────────
  async exportSessions(includePasswords: boolean) {
    if (includePasswords && !(await this.confirm(t('xfer.pwWarning')))) return;
    const date = new Date().toISOString().slice(0, 10);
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

  async importSessions() {
    const path = await openFile({
      multiple: false,
      filters: [{ name: 'SeonTerm sessions', extensions: ['json'] }],
    });
    if (typeof path !== 'string') return;
    try {
      const r = await api.importSessions(path);
      await this.reloadSessions();
      const extra = [
        r.skipped ? t('xfer.skipped', { n: r.skipped }) : '',
        r.invalid ? t('xfer.invalid', { n: r.invalid }) : '',
      ]
        .filter(Boolean)
        .join(', ');
      this.toast(t('xfer.imported', { n: r.added, f: r.folders_added }) + (extra ? ` (${extra})` : ''), r.added || !r.invalid ? 'success' : 'error');
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async saveSettings(next: AppSettings) {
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
  async confirmHostKey(err: unknown): Promise<boolean> {
    const k = api.parseHostKeyError(err);
    if (!k) return false;
    const msg = t(k.changed ? 'hostkey.changed' : 'hostkey.unknown', { host: `${k.host}:${k.port}`, fp: k.fp });
    if (!(await this.confirm(msg, k.changed, t(k.changed ? 'hostkey.replace' : 'hostkey.trust')))) return false;
    try {
      await api.trustHostKey(k.host, k.port, k.fp);
      return true;
    } catch (e) {
      this.toast(String(e), 'error');
      return false;
    }
  }

  /** 확인창이 이미 떠 있으면 줄을 세웠다가 앞의 것이 닫히면 띄운다
   *  (예전에는 덮어써서 앞의 확인을 기다리던 쪽이 영원히 멈췄음 — 예: SFTP 탭 두 개가 동시에 서버 신원 확인) */
  private askQueue: AskState[] = [];
  private showAsk(a: AskState) {
    const done = a.resolve;
    a.resolve = (v) => {
      done(v);
      if (!this.ask) this.ask = this.askQueue.shift() ?? null;
    };
    if (this.ask) this.askQueue.push(a);
    else this.ask = a;
  }

  confirm(message: string, danger = false, okLabel?: string): Promise<boolean> {
    return new Promise((resolve) => {
      this.showAsk({ kind: 'confirm', message, value: '', danger, okLabel, resolve: (v) => resolve(v !== null) });
    });
  }

  prompt(message: string, value: string): Promise<string | null> {
    return new Promise((resolve) => {
      this.showAsk({ kind: 'prompt', message, value, danger: false, resolve });
    });
  }

  /**
   * 여러 세션을 folder로 옮겨 targetId 세션의 앞(before)/뒤(after)에 원래 순서대로 놓는다 (없으면 맨 뒤).
   * 사이드바에서 여러 개를 골라 끌어다 놓을 때 쓴다.
   */
  async moveSessionsAt(ids: string[], folder: string, targetId?: string, position: 'before' | 'after' = 'before') {
    const moving = new Set(ids);
    if (targetId && moving.has(targetId)) return;
    const list = this.sessions.filter((s) => !moving.has(s.id)).map((s) => ({ ...s }));
    const moved = this.sessions.filter((s) => moving.has(s.id)).map((s) => ({ ...s, folder }));
    let to = targetId ? list.findIndex((s) => s.id === targetId) : -1;
    if (to !== -1 && position === 'after') to++;
    list.splice(to === -1 ? list.length : to, 0, ...moved);
    await this.saveOrder(list);
  }
}

export const app = new AppStore();
