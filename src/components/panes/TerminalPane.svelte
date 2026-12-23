<script lang="ts">
  // SSH(시스템 ssh 명령)와 로컬 셸을 xterm.js로 보여주는 터미널
  import { onMount } from 'svelte';
  import { Terminal } from '@xterm/xterm';
  import { FitAddon } from '@xterm/addon-fit';
  import { WebLinksAddon } from '@xterm/addon-web-links';
  import { SearchAddon } from '@xterm/addon-search';
  import { WebglAddon } from '@xterm/addon-webgl';
  import { createHighlighter } from '../../lib/highlight';
  import { resolveTheme, TERMINAL_THEMES } from '../../lib/theme';
  import { IS_MAC } from '../../lib/shortcuts';
  import type { UnlistenFn } from '@tauri-apps/api/event';
  import { app } from '../../lib/state.svelte';
  import { canTakeFocus } from '../Modal.svelte';
  import { t } from '../../lib/i18n';
  import * as api from '../../lib/api';
  import type { Tab } from '../../lib/types';
  import { cleanHost, describeForward, forwardArgs, isSafeHost, isSafeUser, validForwards } from '../../lib/forward';

  let { tab, visible }: { tab: Tab; visible: boolean } = $props();

  let host: HTMLDivElement;
  let term: Terminal;
  let fit: FitAddon;
  // svelte-ignore state_referenced_locally
  const id = tab.id; // 탭 id는 바뀌지 않음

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
  let unlisten: UnlistenFn[] = [];
  let disposed = false;
  const decoder = new TextDecoder();
  const highlight = createHighlighter();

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
    search.clearDecorations();
    term.focus();
  }

  /** incremental: 글자를 칠 때는 지금 결과에 머물고(다음으로 넘어가지 않음) Enter·버튼일 때만 다음으로 */
  function find(prev = false, incremental = false) {
    if (!findText) {
      search.clearDecorations();
      findInfo = '';
      return;
    }
    const opts = { caseSensitive: findCase, regex: findRegex, decorations, incremental };
    try {
      const found = prev ? search.findPrevious(findText, opts) : search.findNext(findText, opts);
      if (!found) findInfo = t('find.none');
    } catch {
      // 정규식을 아직 다 치지 않음 (예: "(")
      search.clearDecorations();
      findInfo = t('find.badRegex');
    }
  }

  function refit() {
    if (!host || host.offsetWidth < 20 || host.offsetHeight < 20) return;
    try {
      fit.fit();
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
      api.startMonitor(id, api.connectOpts(s, user, s.password)).catch(() => {});
    }
  }

  /** 비밀번호 프롬프트가 이 세션의 대상 서버 로그인 프롬프트인지 확인한다.
   *  - "user@host's password:" / "(user@host) Password:" 는 host가 대상 서버와 같을 때만
   *  - 호스트가 안 적힌 "Password:" 는 점프 호스트를 쓰지 않고(점프 서버 프롬프트일 수 있음)
   *    사용자가 아직 Enter를 친 적이 없을 때만 (명령을 실행했다면 su 같은 프롬프트일 수 있음)
   *  sudo·su·mysql 같은 다른 프롬프트에는 보내지 않는다. */
  function isLoginPrompt(): boolean {
    const s = tab.session;
    if (!s) return false;
    // 조각 사이를 이어 붙인 마지막 줄로 본다 (프롬프트가 두 조각으로 나뉘어 와도 알아보게)
    const line = tailLine;
    const withHost = line.match(/([^\s@()]+)@([^\s'()]+)(?:'s password|\) password)[^:]*:\s*$/i);
    if (withHost) {
      const h = withHost[2].replace(/^\[|\]$/g, '').toLowerCase();
      // 줄바꿈 없이 끝난 배너 뒤에 질문이 이어지면 이름 앞에 배너의 글자가 붙는다("only.user@host's password:").
      // 점프 호스트가 있으면 이름 끝이 같은 점프 서버의 계정일 수 있으므로 그대로 비교한다
      const same = s.jump_host?.trim() ? withHost[1] === user : withHost[1].endsWith(user);
      return same && h === s.host.trim().replace(/^\[|\]$/g, '').toLowerCase();
    }
    return !s.jump_host?.trim() && enterCount === 0 && /^\s*password:\s*$/i.test(line);
  }

  // ── 출력 ──────────────────────────────────────────
  function onOutput(bytes: Uint8Array) {
    if (disposed) return;
    const text = decoder.decode(bytes, { stream: true });
    term.write(app.settings.highlight_keywords ? highlight(text) : text);
    // 아래는 로그인 단계에서만 필요하다 (비밀번호 자동 입력, 로그인 완료 판정).
    // 로그인 뒤에는 tailLine을 쓰는 곳이 없으므로 출력 조각마다 하는 치환·분리를 건너뛴다
    if (tab.kind !== 'ssh' || logEnabled) return;

    let raw = tailRaw + text;
    // Windows(ConPTY)는 화면을 다시 그려서 보낸다
    if (!IS_MAC) {
      raw = raw
        // 프롬프트 아래의 빈 줄들을 지우고 프롬프트로 돌아온 것(zsh 등)은 줄이 바뀐 것이 아니다
        .replace(/(?:\r?\n(?:\x1b\[[\d;]*[KXm])*){1,300}(?=\x1b\[\d+;(?!1H)\d+H)/g, '')
        // 빈 줄을 건너뛸 때는 줄바꿈 대신 아래쪽 줄의 맨 앞으로 커서를 옮긴다 → 줄바꿈으로 본다
        .replace(/\x1b\[\d+;1H/g, '\n');
    }
    const lines = raw.split(/\r?\n/);
    if (lines.length > 1) {
      typing = null; // 앞에서 친 글자는 지난 줄의 것이다
      lineNo++;
    }
    tailRaw = lines[lines.length - 1].slice(-1024);
    tailLine = tailRaw.replace(ESCAPES, '');
    const loggedIn = /Last login:/.test(raw);
    if (loggedIn) passwordSent = true; // 이 뒤에 나오는 "Password:"는 로그인 질문이 아니다 (프로필에서 실행한 su 등)
    // 저장된 비밀번호는 로그인 단계의 대상 서버 프롬프트에 한 번만 자동 입력
    // (다른 계정으로 접속했거나 로그인이 끝난 뒤에는 보내지 않음)
    const pw = user === tab.session?.username ? tab.session?.password : '';
    if (pw && !passwordSent && isLoginPrompt()) {
      passwordSent = true;
      api.writePty(id, pw + '\r').catch(() => {});
    }
    // 로그인 질문이 나왔으면 아직 로그인 전이다 → 그전에 센 Enter(신원 확인에 답한 것 등)는 버린다
    if (LOGIN_QUESTION.test(tailLine)) shellEnters = 0;
    if (/WARNING: your password has expired|must change your password now/i.test(raw)) mustChange = true;
    // 로그인 완료로 보이는 출력이 나오면 로그 기록 시작 (비밀번호 입력 구간 제외)
    // 프롬프트 모양($ # > %)은 줄바꿈 없이 끝난 마지막 줄에서만 본다: 비밀번호를 묻기 전에 나오는
    // 배너의 "####" 줄이나 "Welcome to …"를 로그인 완료로 잘못 보면, 동시 입력 중인 다른 탭으로 비밀번호가 나간다
    // 대체 화면(tmux, vim 등)은 로그인한 뒤에만 켜진다 (ssh는 배너와 질문에 든 제어 문자를 글자로 바꿔 찍는다)
    if (/\x1b\[\?(?:1049|1047|47)h/.test(raw)) enableLog();
    if (loggedIn) {
      api.enableLogWriting(id).catch(() => {});
      // 비밀번호가 만료된 계정은 바로 이어서 새 비밀번호를 묻는다 → 잠시 기다려 보고, 묻는 중이면 로그인 전으로 둔다
      settle(300, () => !mustChange && !/(?:password|암호|비밀 ?번호)[^:]*:\s*$/i.test(tailLine));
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
      // 뒤에 로그인 질문이 이어졌으면 프롬프트가 아니라 줄바꿈 없이 끝난 배너였다 (ssh는 질문 앞에 '\r'을 보낸다)
      const asks = (line: string) => LOGIN_QUESTION.test((line.startsWith(prompt) ? line.slice(prompt.length) : line).split('\r').pop()!);
      const typed = () => (early || typing?.before === prompt) && !asks(tailLine) && !(typing && asks(typing.before));
      settle(150, () => lineNo === at && (tailLine === prompt || typed()));
    }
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
  /** 셸 프롬프트 모양: $ # > % 한두 개로 끝난 줄 ("####" 같은 테두리는 아님) */
  const PROMPT_END = /(?:^|[^$#>%])[$#>%]{1,2}[ \t]{0,2}$/;
  /** 이스케이프 시퀀스: 색·커서(CSI), 창 제목 등 문자열(OSC·DCS…), 문자 집합, 그 밖의 두 글자짜리(ESC = 등) */
  const ESCAPES = /\x1b\[[0-?]*[ -/]*[@-~]|\x1b[\]P_^X][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]+[0-~]|\x1b[0-~]/g;
  /** 화면에 찍힌 글자만 남긴다: 이스케이프 시퀀스(방향키를 치면 "^[[A"로 찍힌다), 제어 문자("^L" 꼴 포함), 빈칸을 뺀다 */
  const bare = (s: string) => s.replace(/\^\[/g, '\x1b').replace(ESCAPES, '').replace(/\^[@-_?]|[\x00-\x20\x7f]/g, '');
  /** 터미널(xterm.js)이 서버의 물음(단말 종류·커서 위치·색 등)에 스스로 보낸 답. 내가 친 글자가 아니다.
   *  ESC[1;2R ~ ESC[1;16R은 Shift·Ctrl 등과 함께 누른 F3과 모양이 같으므로 친 것으로 본다 */
  const TERM_REPLY = /^\x1b(?:\[(?!1;(?:[2-9]|1[0-6])R)[?>=]?[\d;]*(?:[cnRtIO]|\$y)|[\]P].)/;

  /** 지금 줄에서 누른 Enter가 셸에 친 것일 수 있는가: 빈 줄(접속을 기다리는 중)이나 로그인 질문에 답한 것이면 아니다 */
  function maybeShellLine(): boolean {
    const line = typing?.before ?? tailLine;
    return line.trim() !== '' && !LOGIN_QUESTION.test(line);
  }

  function onExit() {
    if (disposed) return;
    if (tab.kind === 'local') {
      app.closeTab(id);
      return;
    }
    mode = 'ended';
    connNo++;
    app.setStatus(id, 'disconnected');
    api.stopMonitor(id).catch(() => {});
    // 비정상으로 끊기면 서버 프로그램(vim, htop, 셸)이 켠 터미널 모드가 남는다 → 끈다.
    // 남아 있으면 다시 연결할 때 붙여넣기가 ESC[200~로 감싸여 login as:에서 버려지고, 마우스 선택도 안 된다.
    // 응용 커서 키(1)·마우스 추적(9, 1000~1016)·포커스 알림(1004)·괄호 붙여넣기(2004) 끔, 숫자판 모드 원래대로, 커서 보이기
    const reset = '\x1b[?1;9;1000;1002;1003;1004;1005;1006;1015;1016;2004l\x1b>\x1b[?25h';
    // 대체 화면은 지금 그 화면일 때만 나온다 (일반 화면에서 1049l을 쓰면 커서가 엉뚱한 곳으로 간다).
    // 아직 처리되지 않은 출력이 있을 수 있어, 앞선 출력이 모두 처리된 뒤(write 콜백)에 확인한다
    term.write(reset, () => {
      if (disposed) return;
      const alt = term.buffer.active.type === 'alternate';
      term.write(`${alt ? '\x1b[?1049l' : ''}\r\n\x1b[31m${t('term.disconnected')}\x1b[0m\r\n`);
    });
  }

  // ── 입력 (동시 입력이면 다른 탭에서도 이 함수가 호출됨) ──
  function handleInput(data: string, fromSelf: boolean) {
    // 동시 입력은 "연결됨" 탭끼리만 오간다(state.sendInput). 끊김 상태는 한 번 더 막아 둔다
    // (동시 붙여넣기 pasteTo가 고른 뒤 끊긴 탭에 Enter가 들어가 전부 재연결되는 일 방지)
    if (mode === 'ended' && !fromSelf) return;
    // 다른 탭에서 온 붙여넣기는 붙여넣기 표시(ESC[200~ … ESC[201~)를 뗀다.
    // 원래 탭의 셸이 켠 모드라서, 그 모드가 아닌 셸(네트워크 장비 등)에는 "200~"가 글자로 찍힌다
    if (!fromSelf) data = data.replace(/\x1b\[20[01]~/g, '');
    if (mode === 'checking') return;
    if (mode === 'ended') {
      if (data === '\r') {
        // Enter: 같은 계정으로 다시 연결 (ID를 아직 안 정했으면 연결 확인 후 ID 입력부터)
        if (!user) {
          term.write('\r\n');
          askLogin();
          return;
        }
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
        else term.write(t('term.loginAs'));
        loginBuf = '';
      } else if (data === '\x7f' || data === '\b') {
        if (loginBuf) {
          loginBuf = loginBuf.slice(0, -1);
          term.write('\b \b');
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
    if (data.includes('\r')) {
      const n = data.split('\r').length - 1;
      enterCount += n;
      // 셸에서 Enter를 두 번 쳤으면 로그인이 끝난 것으로 본다 (프롬프트 모양이 달라 못 알아본 경우 대비).
      // 비밀번호를 틀려 다시 입력하는 Enter까지 세면 로그인 전에 "연결됨"이 된다
      if (maybeShellLine()) shellEnters += n;
      typing = null;
      typedAhead = false;
      if (shellEnters >= 2) enableLog();
    } else if (tab.kind === 'ssh' && !logEnabled && !TERM_REPLY.test(data)) {
      typing ??= { before: tailLine, text: '' };
      typing.text = (typing.text + data).slice(-1024);
      typedAhead = true;
    }
    api.writePty(id, data).catch(() => {});
  }

  // ── 시작 ──────────────────────────────────────────
  async function startLocal() {
    try {
      // 탭이 고른 셸을 찾고, 없으면(빈 값·지워진 셸) 기존 OS 기본 셸.
      // 전체 목록(WSL 조회 포함)을 기다리지 않고 id 하나만 확인한다
      const chosen = tab.shell ? await api.resolveShell(tab.shell).catch(() => null) : null;
      // 고른 셸을 찾지 못해 기본 셸로 대신 열면 알린다
      if (tab.shell && !chosen) term.write(`\x1b[33m${t('shell.notFound', { id: tab.shell })}\x1b[0m\r\n`);
      const shell = chosen ?? (await api.defaultShell());
      await api.spawnPty({ sessionId: id, command: shell.command, args: shell.args, rows: term.rows, cols: term.cols }, onOutput);
      if (disposed) {
        api.closePty(id).catch(() => {});
        return;
      }
      if (tab.title.startsWith('Local')) app.renameTab(id, shell.name);
      app.setStatus(id, 'connected');
    } catch (e) {
      term.write(`\x1b[31m${t('term.shellFailed')}: ${e}\x1b[0m\r\n`);
      app.setStatus(id, 'error', String(e));
    }
  }

  /** 접속할 서버 포트로 먼저 연결해 보고, 되면 ID 입력(login as:)을 띄운다.
   *  점프 호스트를 쓰면 대상 서버 대신 점프 호스트로 확인한다. */
  async function askLogin() {
    const s = app.refreshSession(id)!;
    let host = s.host;
    let port = s.port;
    const jump = s.jump_host?.trim().split(',')[0];
    if (jump) {
      // [user@]host[:port] 또는 [user@][ipv6]:port
      const hp = jump.slice(jump.lastIndexOf('@') + 1);
      const m = hp.match(/^\[(.+)\](?::(\d+))?$|^([^:]+)(?::(\d+))?$/);
      host = m?.[1] ?? m?.[3] ?? hp;
      port = Number(m?.[2] ?? m?.[4] ?? 22);
    }
    const target = `${host}:${port}`;
    mode = 'checking';
    user = '';
    loginBuf = '';
    app.setStatus(id, 'connecting');
    term.write(`\x1b[90m${t('term.checking', { target })}\x1b[0m\r\n`);
    try {
      await api.checkTcp(host, port);
      if (disposed) return;
      mode = 'login';
      term.write(t('term.loginAs'));
    } catch (e) {
      if (disposed) return;
      mode = 'ended';
      app.setStatus(id, 'error', String(e));
      term.write(`\x1b[31m${t('term.unreachable', { target })}: ${e}\x1b[0m\r\n${t('term.disconnected')}\r\n`);
    }
  }

  async function startSsh(username: string) {
    // 다시 연결할 때는 그사이 고친 세션 설정(비밀번호·포트 등)을 쓴다
    const s = app.refreshSession(id)!;
    user = username;
    mode = 'live';
    passwordSent = false;
    logEnabled = false;
    enterCount = 0;
    shellEnters = 0;
    tailLine = '';
    tailRaw = '';
    typing = null;
    typedAhead = false;
    mustChange = false;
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
    const args = ['-p', String(s.port), '-o', 'ConnectTimeout=10', '-o', 'ServerAliveInterval=30'];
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
      await api.spawnPty({
        sessionId: id,
        command: 'ssh',
        args,
        rows: term.rows,
        cols: term.cols,
        host: s.host,
        username,
        port: s.port,
      }, onOutput);
      // 접속하는 사이에 탭이 닫혔으면 방금 띄운 ssh 프로세스를 정리한다
      if (disposed) {
        api.closePty(id).catch(() => {});
        return;
      }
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
    if (e.shiftKey) {
      app.openMenu(e, [
        { label: t('menu.copy'), icon: 'ti-copy', action: () => copySelection() },
        { label: t('menu.paste'), icon: 'ti-clipboard', action: paste },
        { label: t('find.title'), icon: 'ti-search', action: openFind },
        { divider: true },
        { label: t('menu.clear'), icon: 'ti-eraser', action: () => term.clear() },
      ]);
      return;
    }
    if (!copySelection()) paste();
    else term.clearSelection();
  }

  onMount(() => {
    term = new Terminal({
      fontFamily: app.settings.font_family,
      fontSize: app.settings.font_size,
      lineHeight: 1.15,
      cursorBlink: true,
      cursorStyle: 'bar',
      scrollback: app.settings.scrollback,
      allowProposedApi: true,
      // macOS 기본값(true)이면 우클릭할 때 단어가 먼저 선택돼 자동 복사되고 붙여넣기가 안 된다
      rightClickSelectsWord: false,
      // macOS: 설정에서 켜면 Option을 Meta로 (Option+B/F 단어 이동 등)
      macOptionIsMeta: IS_MAC && app.settings.mac_option_meta,
      theme: TERMINAL_THEMES[resolveTheme(app.settings.theme)],
    });
    fit = new FitAddon();
    search = new SearchAddon();
    term.loadAddon(fit);
    term.loadAddon(search);
    // 링크는 Ctrl(⌘)+클릭으로 기본 브라우저에서 연다 (그냥 클릭은 선택·복사와 겹침)
    term.loadAddon(
      new WebLinksAddon((e, uri) => {
        if (e.ctrlKey || e.metaKey) api.openUrl(uri).catch((err) => app.toast(String(err), 'error'));
      }),
    );
    term.open(host);
    // GPU(WebGL)로 그리기 — 출력이 많을 때 훨씬 부드럽다. 안 되는 PC면 기본 방식으로 자동 전환
    try {
      const webgl = new WebglAddon();
      webgl.onContextLoss(() => webgl.dispose());
      term.loadAddon(webgl);
    } catch {
      /* WebGL 미지원 → 기본(DOM) 렌더러 사용 */
    }
    search.onDidChangeResults(({ resultIndex, resultCount }) => {
      findInfo = resultCount ? `${resultIndex + 1} / ${resultCount}` : findText ? t('find.none') : '';
    });

    // Ctrl + 마우스 휠 → 글자 크기. 터치패드는 작은 값이 많이 오므로 모았다가 일정량마다 한 단계
    let zoomAcc = 0;
    const onWheel = (e: WheelEvent) => {
      if (!(e.ctrlKey || e.metaKey)) return;
      e.preventDefault();
      e.stopPropagation();
      zoomAcc += e.deltaMode === 1 ? e.deltaY * 33 : e.deltaY;
      if (Math.abs(zoomAcc) < 50) return;
      app.zoomFont(zoomAcc < 0 ? 1 : -1);
      zoomAcc = 0;
    };
    host.addEventListener('wheel', onWheel, { passive: false, capture: true });

    // Ctrl+Shift+C / Ctrl+Shift+V 복사·붙여넣기
    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== 'keydown') return true;
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.code === 'KeyC') {
        e.preventDefault();
        copySelection();
        return false;
      }
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.code === 'KeyV') {
        e.preventDefault();
        paste();
        return false;
      }
      return true;
    });
    term.onSelectionChange(() => {
      // 찾기가 결과를 선택할 때는 복사하지 않는다 (사용자가 복사해 둔 클립보드가 바뀌지 않게)
      if (term.hasSelection() && !findOpen) copySelection();
    });
    // 터미널이 스스로 보내는 답은 물어본 서버에만 보낸다 (동시 입력으로 퍼지면 다른 탭의 명령 줄에 글자로 찍힌다)
    term.onData((d) => (TERM_REPLY.test(d) ? handleInput(d, true) : app.sendInput(id, d.normalize('NFC'))));
    term.onResize(({ rows, cols }) => api.resizePty(id, rows, cols).catch(() => {}));
    app.registerInput(id, handleInput);
    app.registerFocus(id, () => term.focus());

    const ro = new ResizeObserver(() => refit());
    ro.observe(host);
    refit();

    (async () => {
      const off = await api.onPtyExit(id, onExit);
      // 리스너 등록을 기다리는 사이에 탭이 닫혔으면 바로 해제
      if (disposed) {
        off();
        return;
      }
      unlisten.push(off);
      if (tab.kind === 'local') {
        await startLocal();
      } else if (tab.session?.username) {
        await startSsh(tab.session.username);
      } else {
        await askLogin();
      }
      // 접속을 기다리는 사이 다른 탭·입력칸·대화상자로 옮겨 갔으면 포커스를 빼앗지 않는다
      if (!disposed && app.activeId === id && canTakeFocus()) term.focus();
    })();

    return () => {
      disposed = true;
      host.removeEventListener('wheel', onWheel, { capture: true });
      ro.disconnect();
      app.unregisterInput(id);
      app.unregisterFocus(id);
      unlisten.forEach((u) => u());
      api.closePty(id).catch(() => {});
      api.stopMonitor(id).catch(() => {});
      term.dispose();
    };
  });

  // 글꼴 설정 변경 반영
  $effect(() => {
    const family = app.settings.font_family;
    const size = app.settings.font_size;
    if (!term) return;
    term.options.fontFamily = family;
    term.options.fontSize = size;
    refit();
  });

  // macOS Option 키 설정 반영
  $effect(() => {
    const meta = IS_MAC && app.settings.mac_option_meta;
    if (term) term.options.macOptionIsMeta = meta;
  });

  // 출력 최대 줄 수 변경 반영
  $effect(() => {
    const n = app.settings.scrollback;
    if (term) term.options.scrollback = n;
  });

  // 테마 변경 반영
  const termTheme = $derived(TERMINAL_THEMES[resolveTheme(app.settings.theme)]);
  $effect(() => {
    const th = termTheme;
    if (term) term.options.theme = th;
  });

  // 단축키(찾기)는 활성 터미널만 반응
  let lastFind = app.findRequest;
  $effect(() => {
    const n = app.findRequest;
    if (n !== lastFind) {
      lastFind = n;
      if (term && visible && app.activeId === id) openFind();
    }
  });

  // 보이게 되거나 활성 탭이 되면 크기 맞추고 포커스
  $effect(() => {
    if (!term || !visible) return;
    const active = app.activeId === id;
    void app.focusTick;
    requestAnimationFrame(() => {
      if (disposed) return;
      refit();
      term.refresh(0, term.rows - 1);
      if (active && !findOpen) term.focus();
    });
  });
</script>

<div class="wrap" style:background={termTheme.background}>
  <div class="term" bind:this={host} oncontextmenu={onContext} role="presentation"></div>
  {#if findOpen}
    <div class="find" role="search">
      <i class="ti ti-search"></i>
      <input
        bind:this={findInput}
        bind:value={findText}
        placeholder={t('find.placeholder')}
        spellcheck="false"
        oninput={() => find(false, true)}
        onkeydown={(e) => {
          if (e.key === 'Enter') find(e.shiftKey);
          else if (e.key === 'Escape') closeFind();
        }}
      />
      <span class="count">{findInfo}</span>
      <button class="opt" class:on={findCase} title={t('find.case')} onclick={() => ((findCase = !findCase), find())}>Aa</button>
      <button class="opt" class:on={findRegex} title={t('find.regex')} onclick={() => ((findRegex = !findRegex), find())}>.*</button>
      <button class="icon-btn" title={t('find.prev')} onclick={() => find(true)}><i class="ti ti-arrow-up"></i></button>
      <button class="icon-btn" title={t('find.next')} onclick={() => find()}><i class="ti ti-arrow-down"></i></button>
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
  }
  .term :global(.xterm) {
    height: 100%;
  }
  .term :global(.xterm-viewport) {
    background: transparent !important;
  }
  .find {
    position: absolute;
    top: 8px;
    right: 18px;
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
