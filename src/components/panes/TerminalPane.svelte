<script lang="ts">
  // SSH(시스템 ssh 명령)와 로컬 셸, AI 코딩 도구(Claude Code 등)를 xterm.js로 보여주는 터미널
  import { onMount, untrack } from 'svelte';
  import { devicePixelRatio } from 'svelte/reactivity/window';
  import { Terminal } from '@xterm/xterm';
  import { FitAddon } from '@xterm/addon-fit';
  import { WebLinksAddon } from '@xterm/addon-web-links';
  import { SearchAddon } from '@xterm/addon-search';
  import { WebglAddon } from '@xterm/addon-webgl';
  import { createHighlighter } from '../../lib/highlight';
  import { resolveTheme, TERMINAL_CONTRAST, TERMINAL_THEMES } from '../../lib/theme';
  import { asksFor, changedKey, ESCAPES, type ChangedKey } from '../../lib/hostkey';
  import { IS_MAC } from '../../lib/shortcuts';
  import { app, LINE_END, MOUSE_REPORT, SOFT_ENTER, TEXT_INPUT, typedLength, type CursorState, type InputAim } from '../../lib/state.svelte';
  import { canTakeFocus, modalOpen, namingTab } from '../Modal.svelte';
  import { t } from '../../lib/i18n';
  import * as api from '../../lib/api';
  import { isStatusQuery, ProgramStatus, STATUS_REPLY } from '../../lib/progstatus';
  import { AI_TOOLS, type Tab } from '../../lib/types';
  import { cleanHost, describeForward, forwardArgs, isSafeHost, isSafeUser, parseHop, validForwards } from '../../lib/forward';

  let { tab, visible }: { tab: Tab; visible: boolean } = $props();

  let host: HTMLDivElement;
  let term: Terminal;
  let fit: FitAddon;
  // svelte-ignore state_referenced_locally
  const id = tab.id; // 탭 id는 바뀌지 않음
  // svelte-ignore state_referenced_locally
  const isAi = tab.kind === 'ai';

  // 입력 처리 모드: 서버 연결 확인 중 / 사용자명 입력 대기 / 정상 / 연결 끊김(Enter·Tab·Esc 대기)
  let mode: 'checking' | 'login' | 'live' | 'ended' = 'live';
  let loginBuf = '';
  let user = '';
  let passwordSent = false;
  let logEnabled = false;
  let enterCount = 0;
  /** 로그인 완료 추정에 쓰는 Enter 횟수 (비밀번호·확인 질문에 답한 Enter는 세지 않는다) */
  let shellEnters = 0;
  /** 마지막 출력 줄 (줄바꿈 뒤에 남은 부분). 지금 비밀번호 등을 묻는 중인지 보는 데 쓴다 */
  let tailLine = '';
  /** tailLine에서 이스케이프 시퀀스를 떼기 전의 원본 (시퀀스가 조각 사이에서 잘려도 이어서 떼어 내기 위해) */
  let tailRaw = '';
  /** 점프 호스트를 거치는 세션에서, 마지막 Enter 뒤에 온 질문들에 ssh가 붙인 이름 (findAskers).
   *  질문에는 줄바꿈도 넣을 수 있으므로, 답할 때까지는 그 뒤의 글도 그 서버가 보낸 것일 수 있다: 점프 서버가 대상 서버의 질문처럼 꾸밀 수 있다 */
  const askers = new Set<string>();
  /** 마지막 Enter 뒤에 ssh가 물은 것이 확실한가. askers에는 배너에 있는 메일 주소가 잘못 들어가기도 한다 (Windows) */
  let sshAsks = false;
  /** 마지막 줄(tailRaw)에서 마지막 Enter를 칠 때 와 있던 길이. 그 뒤에 온 것만 새 질문으로 본다 */
  let answered = 0;
  /** 지금 줄에 치기 시작한 글자(text)와 치기 직전의 마지막 줄(before). 아직 치지 않았으면 null.
   *  신원 확인의 "yes"처럼 친 글자가 화면에 찍히면 tailLine 끝이 달라져, 질문인지 프롬프트인지 알아볼 수 없기 때문 */
  let typing: { before: string; text: string } | null = null;
  /** 마지막 Enter 뒤에 친 글자가 있는가. 셸이 뜨기 전에 미리 친 글자는 셸이 프롬프트 뒤에 다시 찍는다 */
  let typedAhead = false;
  /** 줄이 바뀔 때마다 늘어나는 번호. 잠시 뒤에 확인할 때 아직 같은 줄인지 보는 데 쓴다 */
  let lineNo = 0;
  /** 접속이 바뀔 때마다(새 접속·끊김) 늘어나는 번호. 기다리던 로그인 판정이 다른 접속에 걸리지 않게 */
  let connNo = 0;
  /** 서버가 비밀번호를 바꾸라고 했는가 (만료된 계정은 로그인한 뒤 셸 대신 새 비밀번호를 묻는다) */
  let mustChange = false;
  /** 지금 묻고 있는 줄과, 답(Enter)을 보냈는지. 그 뒤에 무엇이 찍혀도(친 글자, '*') 줄이 바뀔 때까지는 같은 질문이다.
   *  askers: 질문이 나왔을 때의 askers 수, lasts: 줄이 바뀌어도 답할 때까지 같은 질문인가 (sshAsks) */
  let question: { line: string; answered: boolean; askers: number; lasts: boolean } | null = null;
  /** 이미 셸 안인가 ("Last login"이 나왔거나, 로그인 질문이 아닌 줄에서 Enter를 침). 여기서 묻는 것은 sudo 등 이 탭만의 것이다 */
  let inShell = false;
  /** 이번 접속에서 "Last login"이 나왔는가 */
  let lastLogin = false;
  /** "Last login" 뒤에 묻는 키 암호·인증 코드에 답했다. 그다음에 무언가 나오면 로그인이 끝났는지 다시 본다 (비밀번호는 틀리면 다시 묻기까지 오래 걸려 프롬프트를 기다린다) */
  let recheck = false;
  /** 줄을 치기 시작할 때 커서 앞에 있던 글자(프롬프트). 최근 것 몇 개. 대체 화면(tmux, vim)의 것은 따로 둔다 */
  let starts: { normal: string[]; alternate: string[] } = { normal: [], alternate: [] };
  /** 치는 줄. open: 치기 시작했고 아직 Enter를 치지 않았는가. len: 남은 글자 수(0이면 다시 빈 줄, 모르면 Infinity), text: 친 글자
   *  from: 치기 시작한 때의 상태, prompt: 그때 커서 앞에 있던 글자, feeds: 그때의 줄바꿈 횟수 */
  let line = { open: false, len: 0, text: '', from: 'wait' as CursorState, prompt: '', feeds: 0 };
  /** 마지막으로 Enter(또는 Ctrl+C)를 친 때와 그때의 화면. 서버가 멀면 그 뒤로도 잠시 화면이 그대로다. until: 묻는 것에 답한 Enter이면, 이어서 또 묻는지 이때까지 기다려 본다 */
  let sent = { at: 0, row: 0, feeds: 0, text: '', until: 0 };
  /** 묻는 것에 답을 치는 중인가 (Enter를 칠 때까지). wait: 답한 뒤 다음 질문을 기다려 볼 시간(ms). 다음 질문이 나오기 전에 미리 치는 것이면 0.
   *  row: 한 글자만 받고 넘어가는 질문도 있으므로, 이 값이 있으면 줄이 바뀔 때까지만 */
  let reply: { wait: number; row?: number } | null = null;
  /** 화면 전체를 쓰는 프로그램이나 쪽 넘김에 마지막으로 키를 친 때 */
  let usedAt = 0;
  /** 화면에서 줄이 바뀐 횟수 */
  let feeds = 0;
  /** 마지막으로 키를 치거나 출력을 받은 때 */
  let activeAt = 0;
  /** tmux 등의 안인가. 셸이 쉬고 있어도 늘 대체 화면이고, 맨 아랫줄은 tmux의 상태 줄이다 */
  let inTmux = false;
  let disposed = false;
  /** 로그인하기 전에 받은 글의 끝부분. ssh가 왜 멈췄는지, 무엇을 묻는지 볼 때 쓴다 */
  let early = '';
  /** 이번에 접속한 곳. 끊긴 뒤에 세션을 고쳤는지 보는 데도 쓴다 */
  let dialed = { host: '', port: 0, username: '', jump_host: '' };
  /** 서버 키가 바뀌어 ssh가 멈춘 접속이면 그 키 */
  let stopped: ChangedKey | null = null;
  /** 이미 바꿔 놓은 것을 보고 다시 연결한 키의 지문. 그래도 또 멈추면 앱이 고칠 수 없는 것이다 */
  let alreadyFixed = '';
  /** 다른 서버를 거쳐야 하는 서버의 키를, 탭 안에서 다시 접속하며 확인하는 중. sent: 확인한 지문으로 답했다 */
  let trust: { request: api.KeyRequest; temp: string; sent: boolean } | null = null;
  const decoder = new TextDecoder();
  let highlight = createHighlighter();

  // ── 찾기 (Ctrl+Shift+F) ──────────────────────────────
  let search: SearchAddon;
  let findOpen = $state(false);
  let findText = $state('');
  let findCase = $state(false);
  let findRegex = $state(false);
  let findInfo = $state('');
  let findInput = $state<HTMLInputElement>();

  const decorations = {
    matchBackground: '#7c7cf055',
    matchOverviewRuler: '#7c7cf0',
    activeMatchBackground: '#f59e0b99',
    activeMatchColorOverviewRuler: '#f59e0b',
  };

  function openFind() {
    findOpen = true;
    const sel = term.getSelection();
    if (sel && !sel.includes('\n')) findText = sel;
    setTimeout(() => {
      findInput?.focus();
      findInput?.select();
    }, 20);
  }

  function closeFind() {
    findOpen = false;
    findInfo = ''; // 표시를 지우므로 개수도 지운다 (다시 열었을 때 예전 개수가 보이지 않게)
    search.clearDecorations();
    term.focus();
  }
  /** 찾기 막대의 버튼을 마우스로 눌러도 포커스를 입력칸에 남긴다.
   *  macOS는 누른 버튼에 포커스를 주지 않아서, 이어서 누른 Enter가 셸로 가 치다 만 명령이 실행됐다 */
  const keepFocus = (e: MouseEvent) => e.preventDefault();

  /** 같은 말을 또 찾으면 다음(prev면 앞) 결과로 넘어간다 (Enter와 화살표 단추) */
  function find(prev = false) {
    if (!findText) {
      findInfo = '';
      return;
    }
    const opts = { caseSensitive: findCase, regex: findRegex, decorations };
    try {
      const found = prev ? search.findPrevious(findText, opts) : search.findNext(findText, opts);
      if (!found) findInfo = t('find.none');
    } catch {
      // 정규식을 아직 다 치지 않음 (예: "(")
      search.clearDecorations();
      findInfo = t('find.badRegex');
    }
  }
  /** 찾을 말이나 조건이 바뀌었다: 지금 결과에 머물며 다시 찾고 센다.
   *  먼저 비우지 않으면 애드온이 조건만 바뀐 것을 알아채지 못해, 예전 조건의 표시와 개수가 남는다 */
  function refind() {
    search.clearDecorations();
    find();
  }

  /** 비밀번호나 예/아니요 등을 묻는 줄이 떠 있을 때 크기를 바꾸거나 화면을 지웠으면 그 줄.
   *  xterm은 셸이 다시 그릴 것으로 보고 커서가 있는 줄은 접지 않고 자르는데, sudo나 ssh는 묻는 줄을 다시 그리지 않는다.
   *  남은 글자로 판단하면 묻는 줄인지 몰라, 친 비밀번호가 동시 입력으로 다른 서버에도 간다.
   *  text: 원래 글자, left: 잘리고 남은 글자, done: 답하거나 멈췄을 때의 feeds (아직이면 null) */
  let cut: { text: string; left: string; done: number | null } | null = null;

  /** 커서 줄이 잘릴 수 있는 일(크기 바꾸기, 화면 지우기)을 한다. 묻는 줄이었으면 적어 둔다. 다만 이때는 적지 않는다.
   *  - 로그인하기 전: 로그인 질문은 출력에서 읽는다. 저장된 비밀번호로 앱이 답한 것은 여기서 알 수 없다
   *  - 끊긴 뒤와 AI 탭: 동시 입력이 커서 줄을 보지 않는다
   *  - 커서 아래에 글자가 있을 때: 지나간 질문으로 본다. Windows 콘솔이 옛 크기로 그린 것이 늦게 오면 커서가 잠깐 위쪽 줄에 놓인다
   *  - 좌우로 나눈 tmux: 남은 글자가 옆 칸의 것일 수 있다. 묻는 줄은 tmux가 곧 다시 그린다 */
  function keepLine(act: () => void) {
    const text = cursorText();
    const loggedIn = mode === 'live' && (logEnabled || tab.kind === 'local');
    const split = term.buffer.active.type === 'alternate' && text.includes('│');
    const keep = loggedIn && !split && /secret|asks/.test(cursorState()) && !below();
    act();
    if (keep) cut = { text, left: plain(shownText()), done: sent.feeds === feeds && sent.text === text ? feeds : null };
  }

  function refit() {
    if (host.offsetWidth < 20 || host.offsetHeight < 20) return;
    try {
      const size = fit.proposeDimensions();
      if (size && (size.cols !== term.cols || size.rows !== term.rows)) keepLine(() => fit.fit());
    } catch {
      /* 아직 보이지 않음 */
    }
  }

  /** 로그인이 끝난 것으로 보이면 호출: "연결됨" 표시, 로그 기록 시작, 비밀번호 자동 입력 종료, 서버 모니터링 시작 */
  function enableLog() {
    if (logEnabled || tab.kind !== 'ssh' || disposed) return;
    logEnabled = true;
    // 로그인 전(비밀번호 입력 등)에는 "연결 중"으로 두어 동시 붙여넣기 대상에 들지 않게 한다
    app.setStatus(id, 'connected');
    api.enableLogWriting(id).catch(() => {});
    // 상태바 서버 모니터링 (Linux 서버만 의미 있음). 로그인 뒤에 시작해야
    // 사용자가 ssh에서 서버 신원을 확인(yes/no)하기 전에 모니터가 먼저 접속하는 일이 없다.
    const s = tab.session;
    if (s && (s.password || s.key_path) && user === s.username) {
      const at = connNo;
      // 모니터링은 저장된 키로만 접속한다. 방금 확인한 키를 저장하는 중이면 끝난 뒤에 시작한다
      void saveTrusted().then(() => {
        if (connNo === at && !disposed) api.startMonitor(id, api.connectOpts(s, user, s.password)).catch(() => {});
      });
    } else void saveTrusted();
  }

  /** 대상 서버의 이름을 ssh가 질문에 붙이는 꼴로 */
  const targetName = () => `${user}@${cleanHost(tab.session?.host ?? '')}`.toLowerCase();
  /** 점프 호스트 칸에 적은 서버들 */
  const jumpHops = () => (tab.session?.jump_host?.trim() ? tab.session.jump_host.toLowerCase().split(',').map(parseHop) : []);

  /** 비밀번호 프롬프트가 이 세션의 대상 서버 로그인 프롬프트인지 확인한다.
   *  - "user@host's password:" / "(user@host) Password:" 는 host가 대상 서버와 같을 때만
   *  - 호스트가 안 적힌 "Password:" 는 점프 호스트를 쓰지 않고(점프 서버 프롬프트일 수 있음)
   *    사용자가 아직 Enter를 친 적이 없을 때만 (명령을 실행했다면 su 같은 프롬프트일 수 있음)
   *  sudo·su·mysql 같은 다른 프롬프트에는 보내지 않는다. */
  function isLoginPrompt(): boolean {
    const s = tab.session;
    // 점프 서버가 물었으면, 대상 서버의 질문처럼 보여도 보내지 않는다 (꾸민 것일 수 있다)
    if (!s || [...askers].some((name) => name !== targetName())) return false;
    const jump = !!s.jump_host?.trim();
    // 조각 사이를 이어 붙인 마지막 줄로 본다 (프롬프트가 두 조각으로 나뉘어 와도 알아보게). 이미 답한 질문은 뺀다
    const line = tailRaw.slice(answered).replace(ESCAPES, '');
    // 이름과 콜론 사이에 '\r'이나 "'s "가 또 있으면, 줄바꿈 없이 끝난 배너에 다른 서버의 질문이 이어 붙은 것이다
    const withHost = line.match(/([^\s()]+)@([^\s'()@]+)(?:'s password|\) password)(?:(?!'s )[^:\r])*:\s*$/i);
    if (withHost) {
      // 줄바꿈 없이 끝난 배너 뒤에 질문이 이어지면 이름 앞에 배너의 글자가 붙는다("only.user@host's password:").
      // 점프 호스트가 있으면 이름 끝이 같은 점프 서버의 계정일 수 있으므로 그대로 비교한다
      const same = jump ? withHost[1] === user : withHost[1].endsWith(user);
      return same && cleanHost(withHost[2]).toLowerCase() === cleanHost(s.host).toLowerCase();
    }
    return !jump && enterCount === 0 && /^\s*password:\s*$/i.test(line);
  }

  /** 질문에 ssh가 붙인 이름을 적어 둔다 (askers). raw: 지금 줄의 처음부터 방금 온 글까지.
   *  서버가 만든 질문 앞에는 "(사용자@호스트) "를 붙이고(8.5 전의 ssh, 곧 Windows 10에 든 8.1 등은 붙이지 않는다), 비밀번호 인증은 "사용자@호스트's password: "로 스스로 묻는다 */
  function findAskers(raw: string) {
    const hops = jumpHops();
    if (!hops.length) return;
    const name = user.toLowerCase();
    const text = raw.slice(raw[answered - 1] === '\r' ? answered - 1 : answered).replace(ESCAPES, '').toLowerCase();
    // ssh가 스스로 묻는 것: 비밀번호 인증(만료되었으면 "Enter 사용자@호스트's old password: "), 키 암호, 신원 확인
    const line = text.slice(text.lastIndexOf('\n') + 1).slice(-1024);
    const own = line.match(/(\S+)@([^\s'@]+)'s (?:(?:old|new) )?password:[ \t]*$/);
    if (own) {
      const [, who, at] = own;
      // 줄바꿈 없이 끝난 배너 뒤에 이어지면 사용자 이름 앞에 배너의 글자가 붙는다 → 대상 서버인지는 이름의 끝과 주소로 본다
      const target = who.endsWith(name) && targetName().endsWith(`@${at}`) && !hops.some((h) => h.host === at && (!h.user || h.user === who));
      askers.add(target ? targetName() : `${who}@${at}`);
    }
    if (own || /enter (?:passphrase|pin) for |connecting \(yes\/no|please type 'yes'/.test(line)) sshAsks = true;
    // 배너에도 "(메일@주소) "가 있을 수 있으므로 ssh가 붙인 것만 고른다.
    // Mac의 ssh는 질문 앞에 '\r'을 보낸다 → 바로 그 뒤에 오는 이름이 ssh가 붙인 것이다 (그 사이에 미리 친 글자가 찍힐 수 있다)
    for (const m of text.matchAll(/(\r[^\r\n]*?)?\(([^\s()@]+@[^\s()]+)\)(?=\s|$)/g)) {
      const { user: who, host: at } = parseHop(m[2]);
      const first = !m.index || text[m.index - 1] === '\n'; // 줄의 맨 앞
      // 점프 호스트 칸에 적은 서버인지. 주소는 ~/.ssh/config에 적힌 것으로 찍히기도 하므로(별칭) 사용자 이름을 적었으면 그것만 본다
      const hop = hops.some((h) => (h.user ? h.user === who : h.host === at));
      // Mac이라도 질문이 나오는 순간에 Enter를 치면 '\r' 뒤에서 줄이 바뀐다.
      // Windows의 ssh는 '\r'을 보내지 않는다 → 이 세션에 적힌 이름인지로 본다. 대상 서버를 별칭으로 적었으면 주소가 다르게 찍히므로 사용자 이름이 같은 것도 넣되,
      // 다른 이름이 먼저 나왔을 때만이다 ("(root@localhost) "가 있는 배너). 점프 호스트 칸에 사용자 이름이 없으면 별칭인지 알 수 없으므로 줄의 맨 앞에 있는 것은 모두 넣는다
      const target = m[2] === targetName();
      const asks = IS_MAC
        ? m[1] === '\r' || (m[1] && typedAhead) || (first && hop)
        : hop || target || (who === name && askers.size) || (first && hops.some((h) => !h.user));
      if (asks && askers.size < 50) askers.add(m[2]);
      // 배너에 있는 이름을 질문으로 보면 로그인한 뒤에도 묻는 중으로 남으므로 더 엄하게 본다
      if (IS_MAC ? (m[1] && (m[1] === '\r' || typedAhead)) || (first && target) : target || (first && (hop || who === name))) sshAsks = true;
    }
  }

  /** 묻는 서버를 가리는 말. 점프 서버가 묻는 것과 대상 서버가 묻는 것은 말이 같아도 답이 다르다. who: 지금 묻는 말 앞에 붙은 이름.
   *  대상 서버면 빈 문자열, 다른 서버면 " @이름". 이름이 둘 이상 나왔으면 누가 묻는지 알 수 없으므로(점프 서버가 꾸몄을 수 있다) 이 탭만의 것으로 한다 */
  function askedBy(who: string): string {
    if (!jumpHops().length) return '';
    const names = new Set(askers);
    if (who) names.add(who);
    if (names.size > 1) return ` @${id}`;
    const [only] = names;
    return only && only !== targetName() ? ` @${only}` : '';
  }

  /** 여기까지 나온 질문에는 답했다 */
  function markAnswered() {
    sshAsks = false;
    answered = tailRaw.length;
  }

  /** 로그인 질문에 앱이 대신 답한다 (저장된 비밀번호, 확인받은 지문).
   *  앞에 나온 이름(askers)은 잊지 않는다: 점프 서버가 꾸민 긴 질문의 앞부분만 보고 답한 것일 수 있다 */
  function answerWith(text: string) {
    markAnswered();
    api.writePty(id, text + '\r').catch(() => {});
  }

  // ── 출력 ──────────────────────────────────────────
  function onOutput(bytes: Uint8Array) {
    if (disposed) return;
    activeAt = Date.now();
    const text = decoder.decode(bytes, { stream: true });
    // AI 도구의 글은 스스로 색을 입힌 것이고 조금씩 고쳐 그린다. 키워드 색을 넣으면 낱말 중간에서 색이 갈린다
    term.write(app.settings.highlight_keywords && !isAi ? highlight(text) : text);
    // 아래는 로그인 단계에서만 필요하다 (비밀번호 자동 입력, 로그인 완료 판정).
    // 로그인 뒤에는 tailLine을 쓰는 곳이 없으므로 출력 조각마다 하는 치환·분리를 건너뛴다
    if (tab.kind !== 'ssh' || logEnabled) return;

    early = (early + text).slice(-8192);
    let raw = tailRaw + text;
    // Windows(ConPTY)는 화면을 다시 그려서 보낸다
    if (!IS_MAC) {
      raw = raw
        // 프롬프트 아래의 빈 줄들을 지우고 프롬프트로 돌아온 것(zsh 등)은 줄이 바뀐 것이 아니다
        .replace(/(?:\r?\n(?:\x1b\[[\d;]*[KXm])*){1,300}(?=\x1b\[\d+;(?!1H)\d+H)/g, '')
        // 빈 줄을 건너뛸 때는 줄바꿈 대신 아래쪽 줄의 맨 앞으로 커서를 옮긴다 → 줄바꿈으로 본다
        .replace(/\x1b\[\d+;1H/g, '\n');
    }
    findAskers(raw);
    // 점프 호스트를 거치면 ssh가 둘 이상이라, 하나가 답을 기다리는 동안 다른 것이 제 말(연결이 끊겼다는 것 등)을 찍기도 한다 → 이름이 붙은 질문은 답할 때까지 그대로 둔다.
    // 이름이 없으면 질문이 아니라 줄 중간에서 끊겨 온 글("Password expires in: " 등)일 수 있으므로, 줄이 바뀌면 끝난 것으로 본다
    const waiting = question?.lasts && !question.answered ? question : null;
    const lines = raw.split(/\r?\n/);
    if (lines.length > 1) {
      answered = 0;
      typing = null; // 앞에서 친 글자는 지난 줄의 것이다
      if (question?.answered && !/password|암호|비밀/i.test(question.line)) recheck = lastLogin;
      if (!waiting) question = null;
      lineNo++;
    }
    const rest = lines[lines.length - 1];
    tailRaw = rest.slice(-1024);
    answered = Math.max(0, answered - (rest.length - tailRaw.length));
    tailLine = tailRaw.replace(ESCAPES, '');
    const loggedIn = !waiting && /Last login:/.test(raw); // 답하지 않았는데 로그인될 수는 없다 (점프 서버가 꾸민 글이다)
    if (loggedIn) passwordSent = inShell = lastLogin = true; // 이 뒤에 나오는 "Password:"는 로그인 질문이 아니다 (프로필에서 실행한 su 등)
    // 저장된 비밀번호는 로그인 단계의 대상 서버 프롬프트에 한 번만 자동 입력
    // (다른 계정으로 접속했거나 로그인이 끝난 뒤에는 보내지 않음)
    const pw = user === tab.session?.username ? tab.session?.password : '';
    let autoAnswer = !!pw && !passwordSent && isLoginPrompt();
    if (autoAnswer) {
      passwordSent = true;
      answerWith(pw!);
    }
    // 확인받은 서버 키인지 ssh가 묻는다. 'yes'가 아니라 확인받은 지문으로 답해서, 그 키일 때만 접속되게 한다.
    // 답한 것이 점프 서버가 꾸민 글이었을 수 있으므로, 그 뒤에 다른 지문이 나오는지도 본다
    const asked = trust ? asksFor(early, trust.request.name, trust.request.fp) : null;
    if (asked === 'same' && !trust!.sent) {
      trust!.sent = autoAnswer = true;
      early = '';
      answerWith(trust!.request.fp);
    } else if (asked === 'other') {
      const fp = early.match(/fingerprint is\s+(SHA256:\S+?)\.?\s/)?.[1] ?? '';
      trust = null;
      api.writePty(id, '\x03').catch(() => {});
      term.write(`\r\n\x1b[31m${t('hostkey.different', { fp })}\x1b[0m`);
    }
    // 로그인 질문이 나왔으면 아직 로그인 전이다 → 그전에 센 Enter(신원 확인에 답한 것 등)는 버린다
    if (LOGIN_QUESTION.test(tailLine)) shellEnters = 0;
    if (/WARNING: your password has expired|must change your password now/i.test(raw)) mustChange = true;
    // 로그인 완료로 보이는 출력이 나오면 로그 기록 시작 (비밀번호 입력 구간 제외)
    // 프롬프트 모양($ # > %)은 줄바꿈 없이 끝난 마지막 줄에서만 본다: 비밀번호를 묻기 전에 나오는
    // 배너의 "####" 줄이나 "Welcome to …"를 로그인 완료로 잘못 보면, 동시 입력 중인 다른 탭으로 비밀번호가 나간다
    // 대체 화면(tmux, vim 등)은 로그인한 뒤에만 켜진다 (ssh는 배너와 질문에 든 제어 문자를 글자로 바꿔 찍는다)
    if (/\x1b\[\?(?:1049|1047|47)h/.test(raw)) enableLog();
    if (loggedIn) api.enableLogWriting(id).catch(() => {});
    // 비밀번호가 만료된 계정은 바로 이어서 새 비밀번호를 묻는다 → 잠시 기다려 보고, 묻는 중이면 로그인 전으로 둔다.
    // 셸 시작 스크립트가 키 암호 등을 물었으면, 답한 뒤에 무언가 나왔을 때 다시 본다
    if (loggedIn || (recheck && tailLine.trim())) {
      recheck = false;
      settle(300, () => !mustChange && !SECRET.test(tailLine));
    }
    // 내가 친 글자가 찍힌 것이 아니라 서버가 보낸 것일 때만 프롬프트로 본다
    const echo = typing !== null && bare(typing.text).includes(bare(text));
    if (!echo && PROMPT_END.test(tailLine) && !/password\s*>\s*$/i.test(tailLine)) {
      const early = typedAhead;
      typedAhead = false;
      typing = null; // 여기부터 치는 글자는 이 프롬프트에 친 것이다
      // 긴 배너는 출력이 줄 중간에서 잘려, 테두리의 '#'에서 끝난 것처럼 보일 때가 있다.
      // 잠시 기다려도 서버가 더 보낸 것이 없을 때만 프롬프트로 본다 (그사이 친 글자나 미리 친 글자가 뒤에 찍힌 것은 괜찮다)
      const at = lineNo;
      const prompt = tailLine;
      starts.normal = [prompt];
      // 뒤에 로그인 질문이 이어졌으면 프롬프트가 아니라 줄바꿈 없이 끝난 배너였다 (ssh는 질문 앞에 '\r'을 보낸다)
      const asks = (line: string) => LOGIN_QUESTION.test((line.startsWith(prompt) ? line.slice(prompt.length) : line).split('\r').pop()!);
      const typed = () => (early || typing?.before === prompt) && !asks(tailLine) && !(typing && asks(typing.before));
      settle(150, () => lineNo === at && (tailLine === prompt || typed()));
    }
    // 무엇을 묻는지 알린다: 동시 입력은 같은 것을 묻는 탭끼리 함께 친다
    if (logEnabled) return;
    let asks = tailLine;
    let what = questionKind(asks);
    const kept = !what && waiting;
    if (kept) {
      if (askers.size > kept.askers) askers.add(''); // 뒤에 찍힌 글에 새 이름이 있으면 누가 묻는지 알 수 없게 된다 (askedBy)
      what = questionKind((asks = kept.line));
    }
    // 새 이름이 나오지 않았으면 같은 질문이다 (친 글자나 다른 ssh의 말이 뒤에 찍혔을 뿐이다)
    if (question && askers.size <= question.askers && (kept || (asks.startsWith(question.line) && (!what || typing || question.answered)))) return;
    question = what ? { line: asks, answered: autoAnswer, askers: askers.size, lasts: sshAsks } : null;
    if (what) line.open = false; // 질문이 나오면 ssh가 그 전에 친 글자를 버린다
    if (what || tab.asking) app.setAsking(id, !what || autoAnswer ? '' : inShell ? `${what} @${id}` : what);
  }

  /** ms 뒤에도 같은 접속이고 ok이면 로그인이 끝난 것으로 본다 */
  function settle(ms: number, ok: () => boolean) {
    const at = connNo;
    setTimeout(() => {
      if (connNo === at && ok()) enableLog();
    }, ms);
  }

  /** 로그인하면서 묻는 말: 비밀번호·키 암호·인증 코드, ID, 서버 신원 확인(yes/no), 그 밖에 서버가 묻는 것("(사용자@호스트) …").
   *  키 암호·PIN은 키 파일 경로를 함께 보여 주는데 Windows 경로에는 ':'이 들어 있어("C:\\…") 따로 본다.
   *  "new password>"는 MikroTik이 첫 로그인 때 새 비밀번호를 묻는 말이다 */
  const LOGIN_QUESTION =
    /(?:password|passphrase|passcode|code|otp|token|pin|factor\b|yubikey|암호|비밀 ?번호)[^:]*:\s*$|password\s*>\s*$|^\s*(?:login|user ?name|user)\s*:\s*$|enter (?:passphrase|pin) for .*:\s*$|\(yes\/no[^)]*\)\s*[?:]\s*$|please type 'yes'[^:]*:\s*$|^\s*\([^\s()]+@[^\s()]+\) /i;
  /** 셸 안에서 비밀번호·키 암호·인증 코드를 묻는 줄 (sudo, ssh-add, 만료된 비밀번호 바꾸기 등).
   *  "Password for 'https://…': "처럼 따옴표로 묶은 이름에는 ':'이 들어 있을 수 있다.
   *  그냥 "code"는 아니다 (openssl의 "Country Name (2 letter code) []:" 등) */
  const SECRET =
    /(?:password|pass ?phrase|passcode|암호|비밀 ?번호|패스워드)(?: for (?:key )?'[^']*')?[^:]*:\s*$|\b(?:(?:verification|authenticat\w+|one[- ]?time|security|login|access|[2m]fa) code|otp|token|pin)\b(?: for \S+| \([^)]*\))?[^:()[\]]*:\s*$/i;

  /** 무엇을 묻는 줄인지. 묻는 줄이 아니면 빈 문자열.
   *  로그인 비밀번호와 ID는 서버마다 말이 조금씩 달라도 같은 것으로 보고, 그 밖의 것(인증 코드, 키 암호, 새 비밀번호 등)은 말이 같을 때만 같은 것으로 본다 */
  function questionKind(line: string): string {
    let q = line.split('\r').pop()!; // ssh는 질문 앞에 '\r'을 보낸다 (줄바꿈 없이 끝난 배너 뒤에 이어질 때)
    const target = cleanHost(tab.session?.host ?? '').toLowerCase();
    const who = q.match(/^\s*\(([^\s()]+)@([^\s()]+)\) (.*)$/); // ssh가 서버의 질문 앞에 붙이는 "(사용자@호스트) "
    if (who) q = who[3];
    const by = askedBy(who ? `${who[1]}@${who[2]}`.toLowerCase() : '');
    if (!LOGIN_QUESTION.test(q) && !(inShell && SECRET.test(q))) {
      // 모르는 말이면 이 세션의 이름이 붙은 것만 질문으로 본다. 다른 이름이면 "(web@prod) ~ ❯ " 같은 셸 프롬프트일 수 있다
      return who && who[1] === user && who[2].toLowerCase() === target ? q.trim().toLowerCase() + by : '';
    }
    if (/\(yes\/no|'yes'/i.test(q)) return 'yes/no';
    const text = q.replace(/^.*[^\s@]+@[^\s']+'s /, '').replace(/[\s:>]+$/, '').trim().toLowerCase();
    if (/^(?:login|user ?name|user)$/.test(text)) return 'id';
    // 비밀번호라는 말이 있어도 로그인 비밀번호가 아닌 것: 새 비밀번호, 일회용 비밀번호, "Change now? [Y/N]" 등
    const other = /[?/]|\b(?:passphrase|pin|one[- ]?time|otp|token|code|new|again|retype|repeat|confirm|verify|current|old)\b|새|다시|현재|이전|확인|일회용/;
    // 인증 코드는 어느 서버가 묻든 함께 친다 (한 번 쓰면 끝나고, 여러 서버가 같은 것을 받기도 한다)
    if (/one[- ]?time|일회용|^(?!.*(?:password|암호|비밀)).*(?:\b(?:code|passcode|otp|token|yubikey)\b|인증)/.test(text)) return text;
    // "Password for 사용자@호스트:"처럼 뒤에 이름이 붙기도 한다
    return (/password|암호|비밀 ?번호/.test(text) && !other.test(text.replace(/ for \S+$/, '')) ? 'password' : text) + by;
  }

  /** 셸 프롬프트 모양: $ # > % 한두 개로 끝난 줄 ("####" 같은 테두리는 아님) */
  const PROMPT_END = /(?:^|[^$#>%])[$#>%]{1,2}[ \t]{0,2}$/;
  /** 화면에 찍힌 글자만 남긴다: 이스케이프 시퀀스(방향키를 치면 "^[[A"로 찍힌다), 제어 문자("^L" 꼴 포함), 빈칸을 뺀다 */
  const bare = (s: string) => s.replace(/\^\[/g, '\x1b').replace(ESCAPES, '').replace(/\^[@-_?]|[\x00-\x20\x7f]/g, '');
  /** 터미널(xterm.js)이 서버의 물음(단말 종류·커서 위치·색 등)에 스스로 보낸 답. 내가 친 글자가 아니다.
   *  ESC[1;2R ~ ESC[1;16R은 Shift·Ctrl 등과 함께 누른 F3과 모양이 같으므로 친 것으로 본다 */
  const TERM_REPLY = /^\x1b(?:\[(?!1;(?:[2-9]|1[0-6])R)[?>=]?[\d;]*(?:[cnRtIO]|\$y)|[\]P].)/;

  // ── 커서가 있는 줄 (동시 입력이 치던 줄이 남았는지 볼 때 쓴다) ──
  /** 비밀번호를 치는 만큼 찍히는 것 (그렇게 하는 sudo도 있다) */
  const STARS = /[*•●]+$/;

  /** 커서 앞의 글자. 묻는 줄이 잘렸으면 원래 글자 */
  const cursorText = () => (isCut() ? cut!.text : shownText());

  /** 커서가 아직 그 묻는 줄에 있는가 */
  function isCut(): boolean {
    if (!cut) return false;
    const text = shownText();
    if (asksSecret(text) && !asksSecret(cut.text)) return false; // 적어 둔 것은 아니었는데 이제 비밀번호 질문이 보이면 보이는 대로 읽는다 (콘솔이 그리다 만 "암호::"를 적었을 때 등)
    const rest = plain(text);
    // 크기가 바뀐 직후의 모습이거나, 다시 그려 온전해진 질문이거나. 줄 끝에 놓였던 ':'는 친 만큼 찍힌 '*'에 덮이거나 커서 뒤에 있기도 한다 (cursorCol)
    const same = rest === cut.left || rest === plain(cut.text) || (!!rest && rest + ':' === cut.left);
    // 답한 뒤에는 줄이 바뀌기 전까지만. 빈 줄이면 명령이 도는 중이다
    if (cut.done !== null) return same && !!rest && cut.done === feeds;
    // tmux에서는 답하지 않은 채 다른 창으로 옮겨 갈 수 있다
    if (term.buffer.active.type === 'alternate') return same && !!rest;
    // 아직 답하지 않은 비밀번호 질문이면 앞부분이나 빈 줄만 보여도 그 줄로 본다: '*'를 지우다 앞의 글자까지 지워지기도 하고,
    // 화면을 스스로 다시 그리는 Windows 콘솔은 글자 수와 칸 수가 같으면 커서를 빈 아랫줄에 두고, 묻는 중에 아래에 다른 글이 찍히기도 한다
    return same || (!!secretText(cut.text) && (cut.text.startsWith(rest) || cut.left.startsWith(rest)));
  }
  /** 견줄 때 쓰는 글자: 친 만큼 찍힌 '*'와 끝의 빈칸은 뺀다 */
  const plain = (text: string) => text.replace(STARS, '').trimEnd();

  /** 커서 앞에 보이는 글자. 다만 질문을 몰라보면 비밀번호가 다른 서버로 가므로, 달리 읽어야 비밀번호 질문이 되면 그것을 쓴다:
   *  화면 밖에 남은 글자까지 읽은 것(칸을 좁힌 tmux가 다시 그리기 전에는 그것도 질문의 일부다), 나뉜 한글을 이은 것 */
  function shownText(): string {
    const text = readUp(term.cols);
    return [text, readUp(), readUp(term.cols, true)].find(asksSecret) ?? text;
  }
  /** 비밀번호 등을 묻는 말로 끝나는가. 글자만 본다 (내가 친 것인지 등은 secretText가 가린다). 긴 줄에서는 SECRET이 느리므로 끝 글자부터 본다 */
  const asksSecret = (text: string) => plain(text).endsWith(':') && SECRET.test(plain(text));

  /** 커서 앞의 글자. 칸이 좁아 여러 줄로 이어진 것도 합친다 (줄바꿈 없는 긴 출력 뒤일 수 있어 몇 줄까지만).
   *  윗줄 끝의 글자 없는 칸은 뺀다 (진짜 빈칸은 남는다). 그대로 읽으면 한글이 마지막 한 칸에 들어가지 못해 넘어갔거나 칸이 넓어졌을 때 "암 호:"가 된다.
   *  width: 윗줄을 읽을 칸 수. tmux 안에서 칸을 좁히면 화면 밖에 옛 글자가 남는다.
   *  rejoin: Windows 콘솔과 screen은 그 한 칸을 진짜 빈칸으로 채우므로 그것도 뺀다. tmux는 한글로 시작하는 아랫줄을 이어진 줄로 알리지 않을 때가 있으므로,
   *  줄 끝까지 찬 윗줄과 합쳐야 "암호" 같은 낱말이 되면 잇는다 (사이에 다른 글자가 끼어도 질문이면, 따로 찍힌 윗줄에 그 낱말이 있을 뿐이다) */
  function readUp(width?: number, rejoin = false): string {
    const b = term.buffer.active;
    let y = cursorRow();
    let s = b.getLine(y)?.translateToString(false, 0, cursorCol()) ?? '';
    for (let n = 0; n < 50 && y > 0; n++) {
      const row = b.getLine(y)!;
      const wide = rejoin && row.getCell(0)?.getWidth() === 2;
      let up = b.getLine(--y)!.translateToString(row.isWrapped, 0, width);
      if (wide) up = up.replace(/ $/, ''); // 하나만 뺀다. 따로 찍힌 짧은 윗줄은 빈칸이 남아 이어지지 않는다
      if (!row.isWrapped && !(wide && asksSecret(up + s) && !asksSecret(`${up}\n${s}`))) break;
      s = up + s;
    }
    return s;
  }

  /** 명령이 아직 이어지는 줄의 프롬프트: bash "> ", zsh "for> "·"heredoc> ", PowerShell ">> " */
  const MORE_PROMPT =
    /^(?:[a-z]+ )*(?:[db]?quote|for|while|until|if|then|else|case|do|function|heredoc\w*|cmdsubst|pipe|cmdand|cmdor|subsh|array)?>{1,2} +$/;
  /** 이어지는 줄: mysql "    -> ", sqlite "   ...> ", python "... ", psql "db-# " */
  const MORE_SQL = /^\s*(?:->|['"`]>|\/\*>|\.\.\.>?) +$|^\w+[-('"*$][>#] +$/;
  /** 예/아니요 등을 묻는 줄: "계속할까요? ", "[Y/n] " */
  const YES_NO = /\?\s*$|[[(]\s*y(?:es)?\s*\/\s*n[^\])]*[\])]\s*[:?]?\s*$/i;

  /** 쪽 넘김 화면의 맨 아랫줄: less ":"·"(END)"·"lines 1-23", more와 네트워크 장비 "--More--"·"---(more)---"·"[Q quit|D dump|down]", man */
  const PAGER = /^\s*:\s*$|\(END\)\s*$|\(file \d+ of \d+\)|--\s*\(?more\b[^-]*--|\[q quit\||\blines? \d+(?:-\d+)?|\(press h for help/i;

  const cursorRow = () => term.buffer.active.baseY + term.buffer.active.cursorY;
  /** 커서가 있는 줄의 x번째 칸에 있는 글자 */
  const charAt = (x: number) => term.buffer.active.getLine(cursorRow())?.getCell(x)?.getChars().trim() ?? '';
  /** 커서 앞에 있는 칸의 수. tmux는 줄 끝까지 찬 줄의 커서를 마지막 글자 위에 둔다. 그 글자가 묻는 말의 끝인 ':'이면 그것도 커서 앞에 있는 것이다.
   *  아래에 글자가 있으면 vim 등에서 커서를 그 글자에 둔 것이다 */
  function cursorCol(): number {
    const { type, cursorX } = term.buffer.active;
    return inTmux && type === 'alternate' && cursorX === term.cols - 1 && charAt(cursorX) === ':' && !below() ? term.cols : cursorX;
  }
  /** 커서 자리에 있는 글자 (치던 줄에서 커서만 앞으로 옮겼거나 vim 등). 줄 끝이면 빈 문자열 (그 뒤에는 화면 밖에 남은 글자가 있을 수 있다. readUp).
   *  잘린 줄은 커서가 마지막 글자 위에 놓이므로 보지 않는다 */
  function atCursor(): string {
    const x = cursorCol();
    return x < term.cols && !isCut() ? charAt(x) : '';
  }

  /** 커서 아래에도 글자가 있는가. tmux의 상태 줄과 apt의 진행 막대는 뺀다 */
  function below(): boolean {
    const b = term.buffer.active;
    for (let y = cursorRow() + 1; y < b.baseY + term.rows - (inTmux ? 1 : 0); y++) {
      const row = b.getLine(y)?.translateToString(true, 0, term.cols).trim(); // 화면 밖에 남은 글자는 뺀다 (readUp)
      if (row && !/^Progress: \[ *\d+%\]/.test(row)) return true;
    }
    return false;
  }

  /** settled: 미리 친 글자가 곧 찍힐 수 있다는 것까지는 따지지 않는다 */
  function cursorState(settled = false): CursorState {
    const alt = term.buffer.active.type === 'alternate';
    const text = cursorText();
    const now = Date.now();
    // Enter를 친 줄에 아직 그대로 있는가. 뒤에 글이 더 붙으면 나뉜 한글을 잇지 않아 빈칸이 달라지므로(shownText) 빈칸은 보지 않는다
    const tight = (s: string) => s.replace(/ /g, '');
    const same = sent.text.trim() && sent.feeds === feeds && sent.row === cursorRow() && tight(text).startsWith(tight(sent.text));
    if (!text.trim() || (same && now - sent.at < 1000)) return 'wait';
    const known = alt ? [...starts.alternate, ...starts.normal] : starts.normal;
    // 빈 프롬프트에서 치기 시작한 그 줄에 아직 있는가 (Tab 목록 등이 나와 아래에 다시 그려도 같은 프롬프트로 시작한다).
    // 그러면 무엇이 보이든 치거나 이력에서 불러온 명령이고, 질문이 나올 수 없다
    const mine = line.open && line.from === 'empty' && (line.feeds === feeds || (line.prompt.trim() !== '' && text.startsWith(line.prompt)));
    // 다만 1초가 지나도 빈 프롬프트 그대로면 친 글자는 이미 쓰인 것이다 (프롬프트처럼 보이는 화면에서 친 q 등)
    if (mine && line.len < Infinity && !(known.includes(text) && now - activeAt >= 1000)) return 'busy';
    if (PAGER.test(text)) return 'busy';
    const after = atCursor();
    // 명령이 실행되는 동안 미리 친 글자는 프롬프트가 나온 뒤에 셸이 다시 찍는다. 막 나왔으면 잠시 기다려 본다
    const ahead = line.open && line.from === 'wait' && now - activeAt < 200;
    const empty = after ? 'busy' : ahead && !settled ? 'wait' : 'empty';
    if (known.includes(text)) return empty;
    // 친 글자가 커서 앞에 보이면 치던 명령이다. Ctrl+R의 검색 줄도
    const typed = line.text.trim().slice(-3);
    if (mine || (line.open && typed && text.trimEnd().endsWith(typed)) || /i-search\b/.test(text)) return 'busy';
    if (secretText(text) && !(alt && after)) return 'secret';
    if (MORE_PROMPT.test(text) || MORE_SQL.test(text) || YES_NO.test(text)) return 'asks';
    if (after) return 'busy';
    // 아는 프롬프트가 없으면, 로그인하고 아직 아무것도 치지 않았을 때만 비어 있다
    if (!known.length) return line.open ? 'busy' : 'empty';
    // 처음 보는 프롬프트: 아는 프롬프트에 무언가 붙었거나(git 표시 등), 모양이 프롬프트다(폴더나 시각이 바뀜).
    // 대체 화면(tmux, vim)에서는 아는 프롬프트와 닮았을 때만 (맨 앞의 이름과 끝 글자가 같음)
    const parts = (s: string) => s.match(/^([^:/~\s]+).*?(\S)\s*$/)?.slice(1).join();
    if (known.some((p) => (/\S.*\S|[$#>%]|[^\x00-\x7f]/.test(p) && text.startsWith(p)) || (alt && parts(p) === parts(text)))) return empty;
    if (!alt && /^[^$#>%]*[$#>%]{1,2}[ \t]{0,2}$/.test(text)) return empty;
    return /:\s*$/.test(text) ? 'asks' : 'busy';
  }

  // ── 동시 입력에서 뺀 칸을 보면서 친 것이 이 칸에 치려는 것인지 가릴 때 쓴다. 틀리면 비밀번호나 파일 내용이 다른 서버로 가므로, 확실하지 않으면 이 칸의 것으로 본다 ──
  /** 묻는 것에 답했고, 이어서 또 물을 수 있는가 (비밀번호가 틀렸으면 2초쯤 뒤에 다시 묻는다) */
  const checking = (state: CursorState) => state === 'wait' && Date.now() < sent.until && feeds - sent.feeds < 2;

  /** 마지막 Enter 뒤에 비밀번호나 예/아니요를 물었는데 커서가 그 아랫줄로 내려가 있는가 (묻는 말 뒤에 로그가 찍혔거나, 묻는 말을 한 줄로 찍는 스크립트) */
  function askedAbove(): boolean {
    const b = term.buffer.active;
    const asks = (s: string) => secretText(s) || secretText(s.slice(0, s.indexOf(':') + 1)) || /[[(]\s*y(?:es)?\s*\/\s*n[^\])]*[\])]\W*$/i.test(s);
    let text = '';
    let joined = ''; // 나뉜 한글을 이은 것 (readUp)
    for (let y = cursorRow() - 1, n = feeds - sent.feeds - 1; y >= b.baseY && n > 0; y--) {
      const row = b.getLine(y);
      const line = row?.translateToString(true) ?? '';
      joined = (b.getLine(y + 1)?.getCell(0)?.getWidth() === 2 ? line.replace(/ $/, '') : line) + joined;
      text = line + text;
      if (row?.isWrapped) continue; // 칸이 좁아 여러 줄로 이어진 것은 합친다
      if (asks(text) || asks(joined)) return true;
      text = joined = '';
      n--;
    }
    return false;
  }

  /** 셸 프롬프트가 틀림없는 줄: "이름@서버:~$ " 꼴이거나, '➜'로 시작하거나 '❯'로 끝나는 줄. vim으로 연 파일에도 "# "처럼 프롬프트와 닮은 줄이 있어 좁게 본다 */
  const SHELL_PROMPT = /(?:^|[\s│([])[\w.-]+@[\w.-]+[^<>="]*[$#>%]\s*$|^➜|❯\s*$/;

  /** 화면 전체를 쓰는 프로그램(vim, less, htop 등)이나 쪽 넘김을 쓰는 중인가 */
  function inProgram(): boolean {
    const text = cursorText().trim();
    // less를 막 열었으면 맨 아랫줄에 파일 이름이 나온다
    if (PAGER.test(text) || /\bpress (?:enter|return|any key)\b/i.test(text) || (/^\S+$/.test(text) && sent.text.trimEnd().endsWith(' ' + text))) return true;
    // 대개 커서 아래에도 글자가 있다 (Windows 10은 대체 화면이 켜진 것을 알려 주지 않아 이것으로만 안다)
    if (below()) return true;
    // 대체 화면이라도 tmux 안에서 쉬고 있는 셸은 아니다
    return term.buffer.active.type === 'alternate' && !(inTmux && !atCursor() && SHELL_PROMPT.test(text));
  }

  /** 프로그램에 친 뒤 아직 셸로 돌아오지 않았는가 (less에 "/찾을 말"을 치는 중에는 맨 아랫줄의 모양이 바뀐다) */
  const using = (state: CursorState) => state !== 'empty' && Date.now() - usedAt < 10000 && !SHELL_PROMPT.test(cursorText());

  /** 이 터미널에서 하던 것이 있는가: 묻는 것에 답하는 중이거나 프로그램을 쓰는 중. 셸에 명령을 치는 것은 아니다 */
  function engaged(): boolean {
    const state = cursorState();
    if (state === 'secret' || state === 'asks' || checking(state) || (state === 'wait' && askedAbove())) return true;
    if (state !== 'empty' && reply && (reply.row ?? feeds) === feeds) return true;
    return inProgram() || using(state);
  }

  /** 프롬프트에서 쉬고 있는 것이 틀림없는가. "45%"처럼 프롬프트와 닮은 진행률도 있으므로, 전에 명령을 친 프롬프트와 똑같거나 셸 프롬프트가 틀림없을 때만 */
  const idle = () => !atCursor() && (starts.normal.includes(cursorText()) || starts.alternate.includes(cursorText()) || SHELL_PROMPT.test(cursorText()));

  /** 커서 앞의 글자가 비밀번호 등을 묻는 말이면 그 말, 아니면 빈 문자열. 비밀번호를 치면 '*'를 찍는 sudo도 있어 '*'는 뗀다.
   *  대체 화면에서는 vim으로 연 설정 파일의 "  password: "일 수 있어, 들여 썼거나 "이름:" 꼴이거나 설명 줄이면 뺀다 (tmux는 칸을 '│'로 나눈다) */
  function secretText(text = cursorText()): string {
    let ask = text.replace(STARS, '');
    if (term.buffer.active.type === 'alternate') {
      ask = ask.split('│').pop()!;
      if (/^\s|^["'#;/]|^[a-z][\w.-]*\s*:/.test(ask)) return '';
    }
    // 내가 친 "password:"는 묻는 말이 아니다
    return SECRET.test(ask) && !(line.open && line.text.includes(ask.trimEnd().slice(-8))) ? ask : '';
  }

  /** 셸 안에서 무엇을 묻는지. 함께 실행한 명령이라도 서버마다 다른 것을 물을 수 있다 (sudo 비밀번호와 새 비밀번호 등).
   *  같은 것을 묻는 말도 서버마다 조금씩 다르므로("New password:", "Enter new UNIX password:") 뜻으로 나눈다 */
  function secretKind(): string {
    const ask = secretText().toLowerCase();
    const has = (re: RegExp, name: string) => (re.test(ask) ? name : '');
    const what =
      has(/pass ?phrase/, 'passphrase') ||
      (!/one[- ]?time|일회용/.test(ask) && has(/password|암호|비밀 ?번호|패스워드/, 'password')) ||
      ask.replace(/ for .*$|[\s:]+$/g, '');
    return (
      has(/\S+@\S+'s |\(\S+@\S+\) /, 'ssh ') +
      has(/again|retype|re-?enter|repeat|confirm|verify|다시|재입력|확인/, 'again ') +
      (has(/\bnew\b|새/, 'new ') || has(/\b(?:current|old)\b|현재|이전/, 'current ')) +
      what
    );
  }

  /** 지금 줄에서 누른 Enter가 셸에 친 것일 수 있는가: 빈 줄(접속을 기다리는 중)이나 로그인 질문에 답한 것이면 아니다 */
  function maybeShellLine(): boolean {
    const line = typing?.before ?? tailLine;
    return line.trim() !== '' && !LOGIN_QUESTION.test(line);
  }

  function onExit() {
    if (disposed) return;
    if (isAi && !launched) {
      failAi(t('ai.early'));
      return;
    }
    if (tab.kind === 'local' || isAi) {
      app.closeTab(id);
      return;
    }
    status.ended();
    syncStatus();
    mode = 'ended';
    cut = null;
    connNo++;
    app.setStatus(id, 'disconnected');
    api.stopMonitor(id).catch(() => {});
    void saveTrusted();
    stopped = logEnabled || inShell ? null : changedKey(early);
    // 비정상으로 끊기면 서버 프로그램(vim, htop, 셸)이 켠 터미널 모드가 남는다 → 끈다.
    // 남아 있으면 다시 연결할 때 붙여넣기가 ESC[200~로 감싸여 login as:에서 버려지고, 마우스 선택도 안 된다.
    // 응용 커서 키(1)·마우스 추적(9, 1000~1016)·포커스 알림(1004)·괄호 붙여넣기(2004) 끔, 숫자판 모드 원래대로, 커서 보이기
    const reset = '\x1b[?1;9;1000;1002;1003;1004;1005;1006;1015;1016;2004l\x1b>\x1b[?25h';
    // 대체 화면은 지금 그 화면일 때만 나온다 (일반 화면에서 1049l을 쓰면 커서가 엉뚱한 곳으로 간다).
    // 아직 처리되지 않은 출력이 있을 수 있어, 앞선 출력이 모두 처리된 뒤(write 콜백)에 확인한다
    term.write(reset, () => {
      if (disposed) return;
      const alt = term.buffer.active.type === 'alternate';
      // 커서 아래에 남은 화면도 지운다 (남아 있으면 다시 연결한 뒤에 아직 프로그램을 쓰는 것처럼 보인다)
      term.write(`${alt ? '\x1b[?1049l' : ''}\x1b[J\r\n\x1b[31m${t(stopped ? 'term.keyChanged' : 'term.disconnected')}\x1b[0m\r\n`);
      // 보고 있는 탭이면 바로 묻는다. 다른 탭을 보거나 다른 창이 떠 있으면 끼어들지 않고 위의 안내만 남긴다
      if (stopped && mode === 'ended' && app.activeId === id && !app.windows && !app.menu && !app.tabList) void fixKey();
    });
  }

  /** 서버 키가 바뀌어 멈춘 접속: 저장된 키와 지금 받은 키를 보여 주고, 승인하면 바꾼 뒤 다시 연결한다 (Rust host_key.rs) */
  async function fixKey() {
    const key = stopped!;
    const s = app.refreshSession(id)!;
    const red = (text: string) => term.write(`\x1b[31m${text}\x1b[0m\r\n`);
    // 그사이 세션의 주소를 고쳤으면 다른 서버다
    if (s.host !== dialed.host || s.port !== dialed.port || (s.jump_host ?? '') !== dialed.jump_host) return void startSsh(user);
    const request = { ...dialed, ...key };
    mode = 'checking';
    try {
      const info = await api.hostKeyInfo(request);
      if (info.fixed && alreadyFixed === key.fp) throw 'HOSTKEY_ELSEWHERE';
      alreadyFixed = info.fixed ? key.fp : '';
      if (!info.fixed) {
        const name = info.jump ? '' : tab.session?.name || '';
        if (!(await app.confirmKey({ ...key, name, server: info.server, jump: info.jump, old: info.old, kept: info.kept, inTab: info.in_tab }))) {
          mode = 'ended';
          return;
        }
        app.setStatus(id, 'connecting');
        term.write(`\r\n\x1b[90m${t('hostkey.checking')}\x1b[0m\r\n`);
        if (info.in_tab) {
          const temp = await api.hostKeyTemp(key.algo);
          if (!disposed) await startSsh(user, { request: { ...request, name: info.server }, temp });
          return;
        }
        // 이미 승인했으므로 그사이 탭을 닫아도 저장까지는 한다
        const n = await api.hostKeyReplace(request);
        term.write(`\x1b[32m${n ? t('hostkey.replaced', { n }) : t('hostkey.stored')} ${t('term.reconnecting')}\x1b[0m\r\n`);
      }
      if (!disposed) await startSsh(user);
    } catch (e) {
      if (disposed) return;
      mode = 'ended';
      app.setStatus(id, 'disconnected');
      const why = String(e);
      const different = why.match(/^HOSTKEY_DIFFERENT\|(.*)/);
      const again = why === 'HOSTKEY_NO_ANSWER' || !why.startsWith('HOSTKEY_'); // 같은 키로 다시 해 볼 수 있다
      if (different) red(t('hostkey.different', { fp: different[1] || '?' }));
      else if (why === 'HOSTKEY_NO_ANSWER') red(t('hostkey.unreachable'));
      else if (why === 'HOSTKEY_ELSEWHERE') term.write(`\x1b[33m${t('hostkey.elsewhere')}\x1b[0m\r\n`);
      else if (why === 'HOSTKEY_REVOKED') red(t('hostkey.revoked'));
      else red(t('hostkey.saveFailed', { e: why }));
      if (!again) stopped = null;
      red(t(again ? 'term.keyChanged' : 'term.disconnected'));
    }
  }

  /** 탭 안에서 확인하고 접속한 키를 known_hosts에 옮겨 적는다 */
  async function saveTrusted() {
    const done = trust;
    trust = null;
    if (!done?.sent) return;
    try {
      await api.hostKeyReplace(done.request, done.temp);
    } catch (e) {
      app.toast(t('hostkey.saveFailed', { e: String(e) }), 'error');
    }
  }

  // ── 입력 (동시 입력이면 다른 탭에서도 이 함수가 호출됨) ──
  function handleInput(data: string, fromSelf: boolean) {
    // 동시 입력은 같은 처지인 탭끼리만 오간다(state.sendInput). 끊김 상태는 한 번 더 막아 둔다
    // (동시 붙여넣기 pasteTo가 고른 뒤 끊긴 탭에 Enter가 들어가 전부 재연결되는 일 방지)
    if (mode === 'ended' && !fromSelf) return;
    // 다른 탭에서 온 붙여넣기는 붙여넣기 표시(ESC[200~ … ESC[201~)를 뗀다.
    // 원래 탭의 셸이 켠 모드라서, 그 모드가 아닌 셸(네트워크 장비 등)에는 "200~"가 글자로 찍힌다
    if (!fromSelf || !term.modes.bracketedPasteMode) data = data.replace(/\x1b\[20[01]~/g, '');
    if (isAi) {
      // 켜지 못했으면 Enter로 다시 켜고(그사이 고친 세션으로) Esc로 닫는다
      if (tab.status === 'error') {
        if (data === '\x1b') app.closeTab(id);
        if (data !== '\r') return;
        const once = tab.session!.ai_start; // 이번만 지난 대화에서 고르기로 연 것일 수 있다
        app.refreshSession(id)!.ai_start = once;
        app.setStatus(id, 'connected');
        startAi();
        return;
      }
      api.writePty(id, data).catch(() => {}); // 아래는 셸의 프롬프트와 로그인을 알아보는 일이다
      return;
    }
    if (mode === 'checking') return;
    if (mode === 'ended') {
      if (data === '\r') {
        // Enter: 같은 계정으로 다시 연결 (ID를 아직 안 정했으면 연결 확인 후 ID 입력부터)
        if (!user) {
          term.write('\r\n');
          askLogin();
          return;
        }
        if (stopped) return void fixKey();
        term.write(`\r\n\x1b[32m${t('term.reconnecting')}\x1b[0m\r\n`);
        startSsh(user);
      } else if (data === '\t') {
        // Tab: 다른 계정으로 (연결 확인 후 login as: 부터)
        term.write('\r\n');
        askLogin();
      } else if (data === '\x1b') {
        // Esc: 탭 닫기
        app.closeTab(id);
      }
      return;
    }
    if (mode === 'login') {
      if (data === '\r') {
        term.write('\r\n');
        if (loginBuf.trim()) startSsh(loginBuf.trim());
        else askId();
        loginBuf = '';
      } else if (data === '\x7f' || data === '\b') {
        if (loginBuf) {
          loginBuf = loginBuf.slice(0, -1);
          // 한글은 두 칸이고 둘째 칸은 비어 있다. 한 칸만 지우면 지운 글자가 화면에 남는다
          const b = term.buffer.active;
          const wide = !b.getLine(cursorRow())?.getCell(b.cursorX - 1)?.getChars();
          term.write(wide ? '\b\b  \b\b' : '\b \b');
        }
      } else if (!data.startsWith('\x1b')) {
        // 붙여넣기·입력기처럼 여러 글자가 한 번에 올 수 있다 (방향키 등 ESC 시퀀스·제어 문자는 버림)
        const text = [...data].filter((c) => c >= ' ' && c !== '\x7f').join('');
        if (text) {
          loginBuf += text;
          term.write(text);
        }
      }
      return;
    }
    // 줄이 바뀌어도 남는 질문은 Ctrl+J로 답한 것도 본다
    if (data.includes('\r') || (question?.lasts && data.includes('\n'))) {
      const n = data.split('\r').length - 1;
      enterCount += n;
      // 셸에서 Enter를 두 번 쳤으면 로그인이 끝난 것으로 본다 (프롬프트 모양이 달라 못 알아본 경우 대비).
      // 비밀번호를 틀려 다시 입력하는 Enter까지 세면 로그인 전에 "연결됨"이 된다
      if (maybeShellLine()) {
        shellEnters += n;
        inShell = true;
      }
      typing = null;
      typedAhead = false;
      askers.clear();
      markAnswered();
      if (question) question.answered = true;
      if (tab.asking) app.setAsking(id, '');
      if (shellEnters >= 2) enableLog();
    } else if (tab.kind === 'ssh' && !logEnabled && !TERM_REPLY.test(data)) {
      if (question && /[\x03\x04]/.test(data)) question.answered = true; // Ctrl+C, Ctrl+D로 건너뜀
      typing ??= { before: tailLine, text: '' };
      typing.text = (typing.text + data).slice(-1024);
      typedAhead = true;
    }
    const loggedIn = logEnabled || tab.kind === 'local';
    const text = cursorText();
    const typed = !MOUSE_REPORT.test(data) && !TERM_REPLY.test(data);
    const state = cursorState(true);
    if (typed) {
      if (reply?.row !== undefined && reply.row !== feeds) reply = null;
      if (state === 'asks') reply = { wait: 1000, row: /[\r\n]/.test(data) ? undefined : feeds }; // 여러 줄을 붙여넣으면 줄이 바뀐다
      else if (state === 'secret' || !loggedIn || (state === 'wait' && askedAbove())) reply = { wait: 3000 };
      else if (checking(state)) reply ??= { wait: 0 };
      if (fromSelf && (inProgram() || using(state))) usedAt = Date.now();
      else if (state === 'empty') usedAt = 0;
    }
    if (LINE_END.test(data)) {
      const at = Date.now();
      sent = { at, row: cursorRow(), feeds, text, until: reply ? (reply.wait ? at + reply.wait : sent.until) : 0 };
      line.open = false;
      reply = null;
    } else if (typed) {
      // 글자가 아닌 키(방향키 등)는 프롬프트가 떠 있을 때만 줄을 시작한 것으로 본다
      const isText = TEXT_INPUT.test(data);
      // 빈 프롬프트로 돌아왔으면 새 줄이다 (less를 q로 끝낸 뒤 등)
      if ((!line.open || state === 'empty') && (isText || (loggedIn && text.trim()))) {
        // 프롬프트를 적어 둔다. 로그인 직후에는 아직 "연결됨"이 되기 전에 떠 있을 수 있다
        if (/empty|busy/.test(state) && (loggedIn || !questionKind(text))) {
          const { type } = term.buffer.active;
          starts[type] = [text, ...starts[type].filter((s) => s !== text)].slice(0, 4);
        }
        line = { open: true, len: 0, text: '', from: state, prompt: text, feeds };
      }
      line.len = typedLength(line.len, data);
      if (line.len === 0) line.open = false;
      if (/[\r\n]/.test(data)) line.from = 'wait'; // 여러 줄을 붙여넣으면 앞줄이 실행된다
      activeAt = Date.now();
      line.text = (isText ? line.text + data : /^[\x7f\b]$/.test(data) ? line.text.slice(0, -1) : line.text).slice(-200);
    }
    if (cut && /[\r\n\x03\x04\x1a\x1c]/.test(data)) cut.done ??= feeds; // 답했거나 Ctrl+C·D·Z·\로 멈춤
    api.writePty(id, data).catch(() => {});
  }

  // ── 시작 ──────────────────────────────────────────
  /** 셸이나 ssh를 띄운다. 그사이 탭이 닫혔으면 띄운 것을 정리하고 false */
  async function spawn(opts: Omit<Parameters<typeof api.spawnPty>[0], 'sessionId' | 'rows' | 'cols'>) {
    const { rows, cols } = term;
    await api.spawnPty({ ...opts, sessionId: id, rows, cols }, onOutput);
    if (disposed) api.closePty(id).catch(() => {});
    // 띄우는 사이에 바뀐 크기는 받을 PTY가 없어 버려졌다
    else if (term.rows !== rows || term.cols !== cols) api.resizePty(id, term.rows, term.cols).catch(() => {});
    return !disposed;
  }

  async function startLocal() {
    try {
      // 탭이 고른 셸을 찾고, 없으면(빈 값·지워진 셸) 기존 OS 기본 셸.
      // 전체 목록(WSL 조회 포함)을 기다리지 않고 id 하나만 확인한다
      const chosen = tab.shell ? await api.resolveShell(tab.shell).catch(() => null) : null;
      // 고른 셸을 찾지 못해 기본 셸로 대신 열면 알린다
      if (tab.shell && !chosen) term.write(`\x1b[33m${t('shell.notFound', { id: tab.shell })}\x1b[0m\r\n`);
      const shell = chosen ?? (await api.defaultShell());
      if (!(await spawn({ command: shell.command, args: shell.args }))) return;
      if (tab.title.startsWith('Local')) app.renameTab(id, shell.name);
      app.setStatus(id, 'connected');
    } catch (e) {
      term.write(`\x1b[31m${t('term.shellFailed')}: ${e}\x1b[0m\r\n`);
      app.setStatus(id, 'error', String(e));
    }
  }

  /** 셸이 시작 파일을 다 읽고 도구를 켜는 데까지 왔는가 */
  let launched = false;
  /** 켠 도구가 한 번 끝나 셸이 남은 적이 있는가. 그 뒤로는 사용자가 셸에서 다시 켠 것이라 끝나도 표시(app=seonterm)가 없다 */
  let left = false;
  function failAi(why: string, help = '') {
    const name = AI_TOOLS.find((x) => x.id === tab.session?.tool)?.name ?? tab.session?.tool ?? '';
    term.write(`\r\n\x1b[31m${t('ai.failed', { name })}\r\n${why}\x1b[0m\r\n${help && help + '\r\n'}${t('ai.retry')}\r\n`);
    app.setStatus(id, 'error', why);
  }

  /** 프로젝트 폴더에서 AI 도구를 켠다. 도구가 끝나면 그 폴더의 셸이 남는다 (Rust ai.rs) */
  async function startAi() {
    const s = tab.session!; // 연 때의 것을 쓴다 (이번만 지난 대화에서 고르기로 연 것일 수 있다)
    app.setAiOff(id, undefined);
    launched = left = false;
    const tool = AI_TOOLS.find((x) => x.id === s.tool);
    try {
      if (!tool) throw t('ai.unknown');
      const url = tool.setup[app.settings.language === 'en' ? 'en' : 'ko'];
      const missing = t('ai.missing', { name: tool.name, url, key: IS_MAC ? '⌘' : 'Ctrl' }).replace(/\n/g, '\r\n');
      const { command, args } = await api.aiCommand({ tool: tool.id, dir: s.host, start: s.ai_start ?? '', remote: tool.remote && !!s.ai_remote, name: s.name, missing });
      await spawn({ command, args, cwd: s.host });
    } catch (e) {
      if (disposed) return;
      const lost = String(e).startsWith('AI_NO_FOLDER');
      const saved = app.sessions.some((x) => x.id === s.id);
      failAi(lost ? t('ai.noFolder', { path: s.host }) : String(e), lost && saved ? t('ai.fixFolder') : '');
    }
  }

  // ── 터미널 안의 프로그램이 스스로 알리는 상태 (OSC 7501). 로컬·SSH 터미널에서 직접 켠 Claude Code 등도 알린다 ──
  const status = new ProgramStatus();
  /** 탭에 보일 상태를 맞춘다. 지금 보고 있는 탭이면 끝남·실패는 이미 본 것이다 (분할 화면의 다른 칸은 아니다: 다른 칸에 치느라 못 봤을 수 있다) */
  function syncStatus() {
    if (app.activeId === id && document.hasFocus()) status.seen();
    app.setActivity(id, status.activity);
  }
  let show = () => {};
  const shown = new Promise<void>((r) => (show = r));
  $effect(() => {
    if (visible || tab.aiOff !== 'later') show();
    if (app.activeId === id) untrack(syncStatus);
  });

  /** 접속할 서버 포트로 먼저 연결해 보고, 되면 ID 입력(login as:)을 띄운다.
   *  점프 호스트를 쓰면 대상 서버 대신 점프 호스트로 확인한다. */
  async function askLogin() {
    const s = app.refreshSession(id)!;
    const jump = s.jump_host?.trim().split(',')[0];
    const { host, port } = jump ? parseHop(jump) : s;
    const target = `${host}:${port}`;
    mode = 'checking';
    user = '';
    loginBuf = '';
    stopped = null;
    app.setStatus(id, 'connecting');
    term.write(`\x1b[90m${t('term.checking', { target })}\x1b[0m\r\n`);
    try {
      await api.checkTcp(host, port, jump && s.jump_host?.trim());
      if (disposed) return;
      mode = 'login';
      askId();
    } catch (e) {
      if (disposed) return;
      mode = 'ended';
      app.setStatus(id, 'error', String(e));
      term.write(`\x1b[31m${t('term.unreachable', { target })}: ${e}\x1b[0m\r\n${t('term.disconnected')}\r\n`);
    }
  }

  function askId() {
    term.write(t('term.loginAs'));
    app.setAsking(id, 'id');
  }

  /** check: 바뀐 서버 키를 탭 안에서 확인하며 접속할 때 */
  async function startSsh(username: string, check?: { request: api.KeyRequest; temp: { id: string; args: string[] } }) {
    // 다시 연결할 때는 그사이 고친 세션 설정(비밀번호·포트 등)을 쓴다
    const s = app.refreshSession(id)!;
    user = username;
    mode = 'live';
    highlight = createHighlighter(); // 끊길 때 켜져 있던 색을 이어받으면 새 접속의 글자를 강조하지 않는다
    passwordSent = false;
    logEnabled = false;
    enterCount = 0;
    shellEnters = 0;
    tailLine = '';
    tailRaw = '';
    askers.clear();
    sshAsks = false;
    answered = 0;
    typing = null;
    typedAhead = false;
    mustChange = false;
    question = null;
    inShell = false;
    lastLogin = false;
    recheck = false;
    starts = { normal: [], alternate: [] };
    line.open = false;
    reply = null;
    usedAt = 0;
    inTmux = !!s.tmux;
    early = '';
    stopped = null;
    trust = check ? { request: check.request, temp: check.temp.id, sent: false } : null;
    dialed = { host: s.host, port: s.port, username, jump_host: s.jump_host ?? '' };
    connNo++;
    app.setStatus(id, 'connecting');
    // '-'로 시작하는 값은 ssh가 옵션(-oProxyCommand=… 등)으로 읽어 로컬 명령이 실행될 수 있으므로 거부한다.
    // 점프 호스트(-J)나 ~/.ssh/config의 ProxyCommand는 OpenSSH가 호스트(%h)·사용자(%r)를 셸 명령에 그대로 넣어 실행한다.
    // OpenSSH 9.6 미만(Windows 10 기본 ssh 등)은 이를 막지 않으므로 호스트·사용자·점프 호스트 "a,b" 각 항목을 허용 문자로만 제한한다.
    // 점프 호스트는 사용자·호스트 부분 모두 '-'로 시작할 수 없고(user@-v 등), %는 IPv6 범위 표시([fe80::1%eth0])에서만 쓸 수 있다. (불러온 세션 파일에 이런 값이 들어 있어도 안전하도록)
    const dest = s.host.trim();
    const jump = s.jump_host?.trim() ?? '';
    const jumpItem = /^(?:[A-Za-z0-9._-]+@)?(?:(?!-)[A-Za-z0-9._-]+|\[[0-9A-Fa-f:.]+(?:%[A-Za-z0-9._-]+)?\])(?::\d+)?$/;
    const badJump = jump !== '' && jump.split(',').some((j) => !jumpItem.test(j.trim()) || j.trim().startsWith('-'));
    if (!isSafeUser(username) || !isSafeHost(cleanHost(dest)) || badJump) {
      mode = 'ended';
      app.setStatus(id, 'error', t('term.badTarget'));
      term.write(`\x1b[31m${t('term.badTarget')}\x1b[0m\r\n`);
      return;
    }
    const args = ['-p', String(s.port), '-o', 'ConnectTimeout=10', '-o', 'ServerAliveInterval=30', ...(check?.temp.args ?? [])];
    // 개인 키 파일 / 점프 호스트(Bastion)
    if (s.key_path?.trim()) args.push('-i', s.key_path.trim(), '-o', 'IdentitiesOnly=yes');
    if (jump) args.push('-J', jump);
    // 포트 포워딩 (-L / -R / -D). 불러온 세션 파일에 잘못된 값이 있으면 그 줄만 건너뛴다.
    // ExitOnForwardFailure는 쓰지 않는다: 포트가 이미 쓰이고 있어도 접속은 유지되고 ssh가 경고만 찍는다.
    const { valid: forwards, skipped } = validForwards(s.forwards);
    for (const f of forwards) args.push(...forwardArgs(f));
    if (s.tmux) {
      // 서버의 tmux 세션에 붙는다 (없으면 만든다). tmux가 설치돼 있지 않으면 일반 셸로.
      const name = (s.tmux_session || 'seonterm').replace(/[^A-Za-z0-9_.-]/g, '_');
      const fallback = t('tmux.missing').replace(/'/g, '');
      // '--' 뒤부터는 옵션으로 해석하지 않는다
      args.push('-t', '--', `${username}@${dest}`);
      args.push(
        `command -v tmux >/dev/null 2>&1 && exec tmux new-session -A -s '${name}' || { echo '[SeonTerm] ${fallback}'; exec "$SHELL" -l; }`,
      );
    } else {
      args.push('--', `${username}@${dest}`);
    }
    try {
      if (!(await spawn({ command: 'ssh', args, host: s.host, username }))) return;
      // 적용한 포트 포워딩을 흐린 글씨로 한 줄 알려 준다
      if (skipped) term.write(`\x1b[33m${t('fwd.skipped', { n: skipped })}\x1b[0m\r\n`);
      if (forwards.length) term.write(`\x1b[90m${t('fwd.active', { list: forwards.map(describeForward).join(', ') })}\x1b[0m\r\n`);
      // "연결됨" 표시와 서버 모니터링은 로그인이 끝난 뒤 enableLog()에서 한다
    } catch (e) {
      if (disposed) return;
      mode = 'ended';
      app.setStatus(id, 'error', String(e));
      term.write(`\x1b[31m${e}\x1b[0m\r\n`);
    }
  }

  // ── 복사 / 붙여넣기 (PuTTY·MobaXterm식: 선택하면 복사, 우클릭 붙여넣기) ──
  async function paste() {
    try {
      const text = await api.clipboardRead();
      if (text && !disposed) term.paste(text);
    } catch {
      /* 클립보드 접근 불가 */
    }
  }

  function copySelection(): boolean {
    const sel = term.getSelection();
    if (!sel) return false;
    api.clipboardWrite(sel.normalize('NFC')).catch(() => {});
    return true;
  }

  function onContext(e: MouseEvent) {
    e.preventDefault();
    // xterm까지 가지 않게 먼저(capture) 받는다. xterm은 입력칸의 값을 골라 둔 글자로 바꿔 놓아서, 이어서 친 한글의 첫 글자가 깨지고
    // 조합이 막 끝난 참이었으면 골라 둔 글자가 셸에 들어간다 (Mac은 누르는 순간에 이 사건이 온다)
    e.stopPropagation();
    term.focus(); // xterm이 하던 일 가운데 이것은 필요하다: 손가락으로 길게 누르거나 다른 곳에서 누르고 여기서 떼면 포커스가 오지 않는다
    if (e.shiftKey) {
      app.openMenu(e, [
        { label: t('menu.copy'), icon: 'ti-copy', action: () => copySelection() },
        { label: t('menu.paste'), icon: 'ti-clipboard', action: paste },
        { label: t('find.title'), icon: 'ti-search', action: openFind },
        { divider: true },
        { label: t('menu.clear'), icon: 'ti-eraser', action: () => keepLine(() => term.clear()) },
      ]);
      return;
    }
    if (!copySelection()) paste();
    else term.clearSelection();
  }

  let composeTimer = 0;
  /** 조합이 끝나고 더 치지 않거나 이 칸이 닫힌다(closing): 친 글자를 따라 보는 탭을 옮겼으면 이제 키보드 포커스도 넘긴다.
   *  그사이 사용자가 다른 곳(검색창, 메뉴, 알림의 글자 등)을 눌렀으면 넘기지 않는다. 닫힐 때는 포커스가 이미 빠져 있다 */
  function composeDone(closing = false) {
    clearTimeout(composeTimer);
    if (app.composing === id) app.composing = '';
    const el = document.activeElement;
    if (app.typedAway === id && (host?.contains(el) || (closing && el === document.body && !modalOpen()))) app.focusActivePane();
  }
  /** 보는 탭이 된 이 칸으로 키보드 포커스를 가져온다. 친 글자를 따라 옮겨 온 것이면(app.typedAway) 치던 칸에서만 가져온다:
   *  조합하는 중이면 끝난 뒤에 그 칸이 넘겨주고(composeDone), 그사이 누른 검색창이나 메뉴에서는 빼앗지 않는다 */
  function takeFocus() {
    if (app.typedAway && (app.composing === app.typedAway || !document.activeElement?.closest('.xterm'))) return;
    term.focus();
  }

  /** 링크는 Ctrl(⌘)+클릭으로 기본 브라우저에서 연다 (그냥 클릭은 선택·복사와 겹침) */
  function openLink(e: MouseEvent, uri: string) {
    if (e.ctrlKey || e.metaKey) api.openUrl(uri).catch((err) => app.toast(String(err), 'error'));
  }

  onMount(() => {
    term = new Terminal({
      ...options,
      lineHeight: 1.15,
      cursorBlink: true,
      cursorStyle: 'bar',
      allowProposedApi: true,
      // macOS 기본값(true)이면 우클릭할 때 단어가 먼저 선택돼 자동 복사되고 붙여넣기가 안 된다
      rightClickSelectsWord: false,
      // 글자 뒤에 숨은 링크(OSC 8. Claude Code 등이 쓴다)도 보이는 주소와 똑같이 연다. 정하지 않으면 xterm이 그냥 클릭에도 확인창을 띄운다.
      // 글자와 다른 곳으로 갈 수 있으므로 가리키면 진짜 주소를 보여 준다
      linkHandler: { activate: openLink, hover: (_e, uri) => (host.title = uri), leave: () => (host.title = '') },
    });
    fit = new FitAddon();
    search = new SearchAddon();
    term.loadAddon(fit);
    term.loadAddon(search);
    term.loadAddon(new WebLinksAddon(openLink));
    term.open(host);
    // GPU(WebGL)로 그리기 — 출력이 많을 때 훨씬 부드럽다. 안 되는 PC면 기본 방식으로 자동 전환
    try {
      const webgl = new WebglAddon();
      webgl.onContextLoss(() => {
        webgl.dispose();
        refit(); // 기본 방식은 한 칸이 더 넓어, 칸 수를 다시 세지 않으면 줄 끝이 잘린다
      });
      term.loadAddon(webgl);
    } catch {
      /* WebGL 미지원 → 기본(DOM) 렌더러 사용 */
    }
    search.onDidChangeResults(({ resultIndex, resultCount }) => {
      if (resultCount) findInfo = `${resultIndex + 1} / ${resultCount}`;
      // 애드온은 새 글이 나오고 0.2초 뒤에 스스로 다시 찾는다. 그사이 막대를 닫았거나 정규식이 틀렸으면 "0개"가 뒤늦게 오므로, 개수를 보여 주던 때만 바꾼다
      else if (/\d/.test(findInfo)) findInfo = t('find.none');
    });

    // Ctrl + 마우스 휠 → 글자 크기. 터치패드는 작은 값이 많이 오므로 모았다가 일정량마다 한 단계
    let zoomAcc = 0;
    host.addEventListener('wheel', (e) => {
      if (!(e.ctrlKey || e.metaKey)) return;
      e.preventDefault();
      e.stopPropagation();
      zoomAcc += e.deltaMode === 1 ? e.deltaY * 33 : e.deltaY;
      if (Math.abs(zoomAcc) < 50) return;
      app.zoomFont(zoomAcc < 0 ? 1 : -1);
      zoomAcc = 0;
    }, { passive: false, capture: true });

    // AI 탭에서 앱이 맡은 누름(오른쪽 클릭은 붙여넣기, ⌘+클릭은 링크 열기)은 마우스를 쓰는 도구에 알리지 않는다. Codex는 스스로도 붙여넣고(Windows)
    // 링크를 열어(터미널은 ⌘를 전하지 못해 그냥 누른 것으로 안다) 두 번씩 된다. xterm이 링크를 알아본 뒤, 단추 신호를 보내기 전에 막는다
    if (isAi)
      host.querySelector<HTMLElement>('.xterm-screen')?.addEventListener('mousedown', (e) => {
        if (term.modes.mouseTrackingMode === 'none' || !(e.button === 2 || e.metaKey)) return;
        e.preventDefault(); // 포커스는 xterm이 하던 대로 둔다
        e.stopPropagation();
        term.focus();
      });

    // ── 한글 등의 조합 ──
    // 친 글자를 따라 보는 탭을 옮겨도 포커스는 조합이 끝난 뒤에 넘긴다 (app.typedAway).
    // 한글은 글자마다 조합이 끝났다가 같은 키로 바로 다시 시작되므로, 끝나고도 치지 않는 틈이 생길 때까지 기다린다
    const composeDoneIn = (ms: number) => {
      clearTimeout(composeTimer);
      composeTimer = window.setTimeout(composeDone, ms);
    };
    let aim: InputAim; // 조합하는 글자가 들어갈 곳
    let composed = ''; // 조합이 끝났는데 xterm이 아직 보내지 않은 글자
    host.addEventListener('compositionstart', () => {
      clearTimeout(composeTimer);
      app.composing = id;
      aim = app.aimInput(id, '가'); // 아직 비어 있지만 곧 글자를 친다
    }, true);
    host.addEventListener('compositionupdate', (e) => {
      if (e.data) aim = app.aimInput(id, e.data, aim);
    }, true);
    host.addEventListener('keydown', (e) => {
      // xterm은 ⌘를 누르면 조합이 끝난 것으로 보고 글자를 보내고, 입력기가 조합을 끝낼 때 또 보낸다 (⌘Q를 눌렀다가 취소하면 "안녕녕")
      if (IS_MAC && e.isComposing && e.key === 'Meta') return e.stopImmediatePropagation();
      if (app.composing === id && !e.isComposing) composeDoneIn(100);
    }, true);
    host.addEventListener('focus', () => {
      if (app.activeId === id) app.typedAway = ''; // 포커스가 보는 탭을 따라왔다
    }, true);
    host.addEventListener('compositionend', (e) => {
      composed = e.data;
      composeDoneIn(100);
    }, true);
    // xterm은 조합이 끝난 글자를 타이머로 조금 뒤에 입력칸에서 읽어 보낸다(onData). 이 타이머는 그보다 나중에 돈다
    host.addEventListener('compositionend', () => setTimeout(() => (composed = ''), 0));
    // 읽기 전에 포커스를 잃으면 xterm이 입력칸을 비워 글자가 사라지므로 여기서 보낸다 (그 뒤에는 빈 것을 읽으니 두 번 들어가지 않는다)
    host.addEventListener('blur', () => {
      composeDoneIn(0);
      const text = composed.normalize('NFC');
      composed = '';
      if (text) app.commitInput(id, text, aim);
    }, true);

    term.parser.registerOscHandler(7501, (data) => {
      // app=seonterm은 Rust ai.rs가 도구를 켜기 바로 앞과 끝난 뒤에 남기는 표시다. 끝난 뒤 그 셸에서 도구를 다시 켜면 물음이 온다
      launched = true;
      if (data === 'state=clear:app=seonterm') left = true;
      if (isAi) app.setAiOff(id, left && data.startsWith('state=clear') && !data.includes('id=') ? 'over' : undefined);
      if (isStatusQuery(data)) api.writePty(id, STATUS_REPLY).catch(() => {}); // 물어본 프로그램에만 답한다
      else {
        status.apply(data);
        syncStatus();
      }
      return true;
    });
    term.onTitleChange((title) => {
      status.applyTitle(title);
      syncStatus();
    });
    // 터미널 초기화(reset 명령)는 모든 상태를 지운다
    term.parser.registerEscHandler({ final: 'c' }, () => {
      status.clear();
      syncStatus();
      return false;
    });
    // 셸 프롬프트가 새로 나왔다: 갑자기 끝난 프로그램의 "일하는 중"이 남지 않게
    term.parser.registerOscHandler(133, (data) => {
      if (data.startsWith('A')) {
        status.ended();
        syncStatus();
      }
      return false;
    });

    // AI 도구에서는 Shift+Enter가 줄바꿈이다 (Enter와 똑같이 보내면 쓰던 글이 바로 제출된다).
    // 여기서 직접 보내면 조합 중이던 한글 글자가 줄바꿈 뒤로 밀리므로, xterm이 처리하게 두고 나온 '\r'만 바꾼다 (onData)
    let softEnter = false;
    // Ctrl+Shift+C / Ctrl+Shift+V 복사·붙여넣기
    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== 'keyup') softEnter = isAi && tab.aiOff !== 'over' && e.key === 'Enter' && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey;
      if (e.type !== 'keydown' || !(e.ctrlKey || e.metaKey) || !e.shiftKey || !/^Key[CV]$/.test(e.code)) return true;
      e.preventDefault();
      if (e.code === 'KeyC') copySelection();
      else paste();
      return false;
    });
    term.onSelectionChange(() => {
      // 찾기가 결과를 선택할 때는 복사하지 않는다 (사용자가 복사해 둔 클립보드가 바뀌지 않게)
      if (!findOpen) copySelection();
    });
    // 터미널이 스스로 보내는 답은 물어본 서버에만 보낸다 (동시 입력으로 퍼지면 다른 탭의 명령 줄에 글자로 찍힌다)
    // 대체 화면(vim, less 등)에서 휠을 굴리면 xterm이 화살표 키로 바꿔 보내므로, 마우스로 생긴 것인지 함께 알린다
    const byMouse = () => /^(?:wheel|mouse|pointer|click)/.test(window.event?.type ?? '');
    term.onData((d) => {
      if (TERM_REPLY.test(d)) return handleInput(d, true);
      if (softEnter && d === '\r') {
        softEnter = false;
        d = SOFT_ENTER;
      }
      const text = d.normalize('NFC');
      if (!composed || !TEXT_INPUT.test(text)) return app.sendInput(id, text, byMouse());
      composed = '';
      app.commitInput(id, text, aim);
    });
    term.onResize(({ rows, cols }) => api.resizePty(id, rows, cols).catch(() => {}));
    term.onLineFeed(() => feeds++);
    term.buffer.onBufferChange(({ type }) => {
      cut = null;
      // 아무것도 치지 않았는데 대체 화면이 켜졌으면 로그인할 때 저절로 붙은 tmux다
      inTmux = !!tab.session?.tmux || (type === 'alternate' && (!starts.normal.length || /\b(?:tmux|screen|byobu|zellij)\b/.test(sent.text)));
    });
    app.registerInput(id, handleInput, { text: cursorText, state: () => (!isAi ? cursorState() : secretText() ? 'secret' : 'busy'), secret: secretKind, engaged, idle, find: openFind });
    app.registerFocus(id, () => term.focus());

    const ro = new ResizeObserver(() => refit());
    ro.observe(host);
    refit();

    const off = api.onPtyExit(id, onExit);
    (async () => {
      await off;
      if (disposed) return;
      if (isAi) {
        if (tab.aiOff === 'later') await shown;
        if (disposed) return;
        refit();
        await startAi();
      } else if (tab.kind === 'local') {
        await startLocal();
      } else if (tab.session?.username) {
        await startSsh(tab.session.username);
      } else {
        await askLogin();
      }
      // 접속을 기다리는 사이 다른 탭·입력칸·대화상자로 옮겨 갔으면 포커스를 빼앗지 않는다
      if (!disposed && app.activeId === id && canTakeFocus()) takeFocus();
    })();

    return () => {
      disposed = true;
      // 탭 안에서 확인한 서버 키는 로그인하기 전에 닫아도 저장한다 (임시 파일도 이때 지워진다)
      if (trust?.sent) api.hostKeyReplace(trust.request, trust.temp).catch(() => {});
      composeDone(true);
      ro.disconnect();
      app.unregisterInput(id);
      app.unregisterFocus(id);
      void off.then((f) => f());
      api.closePty(id).catch(() => {});
      api.stopMonitor(id).catch(() => {});
      term.dispose();
    };
  });

  /** 설정에서 오는 터미널 옵션. 설정을 고치면 열려 있는 터미널에도 바로 넣는다 (xterm은 값이 달라진 것만 다시 적용한다) */
  const options = $derived({
    fontFamily: app.settings.font_family,
    fontSize: app.settings.font_size,
    scrollback: app.settings.scrollback,
    macOptionIsMeta: IS_MAC && app.settings.mac_option_meta, // Option을 Meta로 (Option+B/F 단어 이동 등)
    theme: TERMINAL_THEMES[resolveTheme(app.settings.theme)],
    minimumContrastRatio: TERMINAL_CONTRAST[resolveTheme(app.settings.theme)],
  });
  $effect(() => {
    term.options = options;
    refit();
  });

  // 배율이 다른 모니터로 창을 옮기면 글자 한 칸의 크기만 달라진다. 칸의 크기는 그대로라 ResizeObserver가 부르지 않는다
  $effect(() => {
    void devicePixelRatio.current;
    requestAnimationFrame(() => !disposed && refit()); // xterm이 글자 크기를 다시 잰 뒤에
  });

  // 보이게 되거나 활성 탭이 되면 크기 맞추고 포커스
  $effect(() => {
    if (!visible) return;
    const active = app.activeId === id;
    void app.focusTick;
    requestAnimationFrame(() => {
      if (disposed) return;
      refit();
      term.refresh(0, term.rows - 1);
      // 창에 치는 중에 보던 탭이 스스로 닫혀 이 탭으로 넘어왔으면, 치던 비밀번호가 여기로 들어오지 않게 둔다
      if (active && !modalOpen() && !namingTab() && (!findOpen || document.activeElement !== findInput)) takeFocus();
    });
  });
</script>

<svelte:window onfocus={() => app.activeId === id && syncStatus()} />

<div class="wrap" style:background={options.theme.background}>
  <div class="term" bind:this={host} oncontextmenucapture={onContext} role="presentation"></div>
  {#if findOpen}
    <div class="find" role="search">
      <i class="ti ti-search"></i>
      <input
        bind:this={findInput}
        bind:value={findText}
        placeholder={t('find.placeholder')}
        spellcheck="false"
        oninput={refind}
        onkeydown={(e) => {
          if (e.key === 'Enter') find(e.shiftKey);
          else if (e.key === 'Escape') closeFind();
        }}
      />
      <span class="count">{findInfo}</span>
      <button class="opt" class:on={findCase} title={t('find.case')} onmousedown={keepFocus} onclick={() => ((findCase = !findCase), refind())}>Aa</button>
      <button class="opt" class:on={findRegex} title={t('find.regex')} onmousedown={keepFocus} onclick={() => ((findRegex = !findRegex), refind())}>.*</button>
      <button class="icon-btn" title={t('find.prev')} onmousedown={keepFocus} onclick={() => find(true)}><i class="ti ti-arrow-up"></i></button>
      <button class="icon-btn" title={t('find.next')} onmousedown={keepFocus} onclick={() => find()}><i class="ti ti-arrow-down"></i></button>
      <button class="icon-btn" title={t('menu.close')} onclick={closeFind}><i class="ti ti-x"></i></button>
    </div>
  {/if}
</div>

<style>
  .wrap {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    position: relative;
  }
  .term {
    flex: 1;
    min-width: 0;
    min-height: 0;
    padding: 6px 0 0 8px;
    box-sizing: content-box; /* FitAddon은 이 칸의 width·height를 그대로 쓴다. 여백까지 넣어 주면 아래로는 상태 표시줄을, 오른쪽으로는 스크롤 막대를 덮는다 */
  }
  .term :global(.xterm) {
    height: 100%;
  }
  .term :global(.xterm-viewport) {
    background: transparent !important;
  }
  /* WebGL 없이 그릴 때 xterm은 기본색을 뒤집은 글자(less의 맨 아랫줄 등)의 명암비를 잘못 재서 회색(#8c8c92, 흐린 글자는 #606067)으로 만든다 → 원래 색인 바탕색으로.
     다른 색은 xterm이 옳게 고른 것이라 그 회색일 때만 바꾼다. 회색은 theme.ts의 밝은 글자색과 명암비에서 나온 값이므로 그것을 바꾸면 함께 바꾼다
     (xterm이 글자 사이를 맞춘 칸에는 rgb()로 적힌다). 네모 커서는 깜빡이며 색을 바꾸므로 뺀다 */
  :global(:root[data-theme='light']) .term :global(.xterm-bg-257:is([style*='#8c8c92'], [style*='(140, 140, 146)'], [style*='#606067'], [style*='(96, 96, 103)']):not(.xterm-cursor-block)) {
    color: var(--bg-term) !important;
  }
  .find {
    position: absolute;
    top: 8px;
    right: 18px;
    max-width: calc(100% - 26px); /* 좁은 분할 칸에서 옆의 탭 목록을 덮지 않게 */
    z-index: 3;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 4px 4px 4px 10px;
    background: var(--bg-bar);
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.35);
    color: var(--text-dim);
  }
  .find input {
    width: 200px;
    min-width: 0;
    border: none;
    background: none;
    padding: 4px 2px;
  }
  .count {
    min-width: 54px;
    font-size: 11.5px;
    color: var(--text-mute);
    text-align: right;
  }
  .opt {
    width: 26px;
    height: 24px;
    border-radius: 4px;
    font-family: var(--font-mono);
    font-size: 11.5px;
    color: var(--text-dim);
  }
  .opt:hover {
    background: var(--bg-hover);
  }
  .opt.on {
    background: var(--accent-soft);
    color: var(--accent);
  }
</style>
