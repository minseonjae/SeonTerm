<script lang="ts">
  import { onMount, tick } from 'svelte';
  import {
    getCurrentWindow,
    availableMonitors,
    currentMonitor,
    LogicalSize,
    PhysicalPosition,
  } from '@tauri-apps/api/window';
  import { app, localStore, SOFT_ENTER } from './lib/state.svelte';
  import * as api from './lib/api';
  import { IS_MAC, matchAction } from './lib/shortcuts';
  import { modalOpen } from './components/Modal.svelte';
  import { resolveTheme } from './lib/theme';
  import MultiPasteDialog from './components/MultiPasteDialog.svelte';
  import BulkCreateDialog from './components/BulkCreateDialog.svelte';
  import ImportDialog from './components/ImportDialog.svelte';
  import FolderPickDialog from './components/FolderPickDialog.svelte';
  import Toolbar from './components/Toolbar.svelte';
  import Sidebar from './components/Sidebar.svelte';
  import TabBar from './components/TabBar.svelte';
  import Workspace from './components/Workspace.svelte';
  import StatusBar from './components/StatusBar.svelte';
  import SessionDialog from './components/SessionDialog.svelte';
  import AiDialog from './components/AiDialog.svelte';
  import SettingsDialog from './components/SettingsDialog.svelte';
  import ContextMenu from './components/ContextMenu.svelte';
  import AskDialog from './components/AskDialog.svelte';
  import QuitDialog from './components/QuitDialog.svelte';

  let sidebarWidth = $state(Number(localStore.get('sidebarWidth')) || 240);
  /** 탭을 옆에 둘 때 탭 목록의 너비 */
  let tabsWidth = $state(Number(localStore.get('tabsWidth')) || 200);

  onMount(() => {
    app.init();
    restoreWindow();
  });

  // 열린 탭·사이드바 폭 저장 (탭은 다시 열기를 켜 두었을 때만, 초기 복원이 끝난 뒤부터)
  $effect(() => {
    if (app.ready && app.settings.restore_tabs) app.persistTabs();
  });
  $effect(() => {
    localStore.set('sidebarWidth', String(sidebarWidth));
  });
  $effect(() => {
    localStore.set('tabsWidth', String(tabsWidth));
  });

  // 창이 열리면 떠 있던 메뉴와 탭 목록을 닫는다. 창보다 위에 그려지고 Enter를 가로채, 스스로 뜬 확인창(서버 신원 확인 등)을 모르고 누를 수 있다
  $effect(() => {
    if (app.windows) app.menu = app.tabList = null;
  });

  // 앱을 끄면 끊길 것이 있는지 Rust에 미리 알려 둔다. 끄려는 것은 Rust가 먼저 받고, 화면이 멎어 있어도 물어야 하는지 알아야 한다
  $effect(() => {
    const live = app.liveTabs.length > 0;
    api.quitGuard(live, live && app.settings.confirm_close).catch(() => {});
  });
  onMount(() => {
    const off = [api.onQuitRequest((key) => app.askQuit(key)), api.onQuitCancel(() => app.cancelQuit())];
    return () => off.forEach((o) => void o.then((f) => f()));
  });

  // 문서 언어를 앱 언어 설정에 맞춘다 (화면 읽기 프로그램 발음·맞춤법 검사 등이 따라감)
  $effect(() => {
    document.documentElement.lang = app.settings.language === 'en' ? 'en' : 'ko';
  });

  // 테마 적용 ('system'이면 OS 설정이 바뀔 때도 따라감)
  $effect(() => {
    document.documentElement.dataset.theme = resolveTheme(app.settings.theme);
  });

  // ── 창 크기·위치 기억 ─────────────────────────────
  // 첫 실행 때 터미널 영역(Workspace) 크기. 툴바·탭바·상태바·사이드바는 이 크기에 더해진다
  const FIRST_WORKSPACE = { w: 1280, h: 720 };

  async function restoreWindow() {
    const win = getCurrentWindow();
    try {
      // 창이 놓인 모니터의 작업 영역(메뉴 막대·Dock·작업 표시줄 제외)을 논리 크기로 구한다
      const mon = await currentMonitor();
      // 화면보다 큰 창이 되지 않게 줄인다 (창 테두리·제목 표시줄 여유 40px)
      const fitTo = (m: typeof mon) => {
        const area = m
          ? m.workArea.size.toLogical(m.scaleFactor)
          : { width: window.screen.availWidth, height: window.screen.availHeight };
        return (w: number, h: number) => new LogicalSize(Math.min(w, area.width), Math.min(h, area.height - 40));
      };

      // v2: 크기를 논리 크기로 저장 (예전 물리 크기 저장값은 Retina↔일반 모니터에서 크기가 틀어져 버림)
      const saved = JSON.parse(localStore.get('window') || 'null');
      if (saved?.v === 2 && saved.w > 400 && saved.h > 300) {
        // 저장된 위치가 지금 연결된 모니터 안에 있을 때만 옮긴다 (모니터를 뺀 경우 대비)
        const monitors = await availableMonitors();
        const target = monitors.find(
          (m) =>
            saved.x + 50 >= m.position.x &&
            saved.y + 20 >= m.position.y &&
            saved.x + 50 <= m.position.x + m.size.width &&
            saved.y + 20 <= m.position.y + m.size.height,
        );
        // 크기는 옮겨 갈 모니터 기준으로 맞춘다 (시작 모니터가 더 작으면 잘린 크기가 저장돼 버리던 문제)
        await win.setSize(fitTo(target ?? mon)(saved.w, saved.h));
        if (target) await win.setPosition(new PhysicalPosition(saved.x, saved.y));
        else await win.center();
        if (saved.max) await win.maximize();
      } else {
        // 첫 실행: 지금 창에서 터미널 영역을 뺀 나머지(툴바·사이드바 등) 크기를 재서 더한다
        await tick();
        const ws = document.querySelector('.workspace');
        const chromeW = ws ? window.innerWidth - ws.clientWidth : sidebarWidth;
        const chromeH = ws ? window.innerHeight - ws.clientHeight : 120;
        await win.setSize(fitTo(mon)(FIRST_WORKSPACE.w + chromeW, FIRST_WORKSPACE.h + chromeH));
        await win.center();
        // 첫 실행 뒤 최대화한 채로 껐으면 크기 기록 없이 최대화만 저장돼 있다
        if (saved?.max) await win.maximize();
      }
    } catch {
      /* 복원 실패 시 tauri.conf.json의 기본 크기로 둔다 */
    } finally {
      // 창은 숨긴 채로 시작한다(tauri.conf.json visible: false). 크기를 맞춘 뒤 보여 줘서 튀는 모습을 없앤다
      await win.show().catch(() => {});
      await win.setFocus().catch(() => {});
    }
    let timer: ReturnType<typeof setTimeout> | undefined;
    const save = () => {
      clearTimeout(timer);
      timer = setTimeout(async () => {
        try {
          // 최소화 중에는 크기 0×0, 위치 -32000(Windows)이 들어오므로 저장하지 않는다
          if (await win.isMinimized()) return;
          if (await win.isMaximized()) {
            const prev = JSON.parse(localStore.get('window') || '{}');
            localStore.set('window', JSON.stringify({ ...prev, max: true }));
          } else {
            const pos = await win.outerPosition();
            const size = (await win.innerSize()).toLogical(await win.scaleFactor());
            if (size.width <= 400 || size.height <= 300) return;
            localStore.set(
              'window',
              JSON.stringify({ v: 2, x: pos.x, y: pos.y, w: Math.round(size.width), h: Math.round(size.height), max: false }),
            );
          }
        } catch {
          /* 무시 */
        }
      }, 500);
    };
    win.onResized(save);
    win.onMoved(save);
  }

  /** 누르고 있는 키를 처음 누른 곳과 그때 보던 탭, 창이나 메뉴가 떠 있었는지 */
  let held = { el: null as HTMLElement | null, tab: null as string | null, over: false };
  const overlay = () => modalOpen() || !!app.menu || !!app.tabList;

  /** 새로 고침(F5, Ctrl+R), 찾기(F3, Ctrl+F·G), 커서 탐색(F7), 인쇄(Ctrl+P), 소스 보기(Ctrl+U), 내려받기 목록(Ctrl+J) */
  const isBrowserKey = (e: KeyboardEvent) => ['F3', 'F5', 'F7'].includes(e.code) || (e.ctrlKey && !e.altKey && /^Key[RFGPUJ]$/.test(e.code));

  // ── 단축키 (설정에서 바꿀 수 있음) ─────────────────
  function onKeydown(e: KeyboardEvent) {
    // 아래에서 되돌아가는 키(한글 조합 중 등)도 모두 적는다. 빠뜨리면 조합한 뒤 누르고 있는 백스페이스가 앞 탭에서 누른 것으로 보인다
    if (!e.repeat) held = { el: e.target as HTMLElement, tab: app.activeId, over: overlay() };
    // Windows의 Alt+F4. 여기서 받으면 키로 끄는 것이 틀림없다 (창에 닫으라는 뜻만 전해지면 X를 누른 것과 가려내기 어렵다)
    if (!IS_MAC && e.altKey && e.code === 'F4' && !(e.target as HTMLElement)?.closest?.('[data-remote-input]')) {
      e.preventDefault();
      e.stopPropagation();
      if (e.repeat) return;
      if (app.liveTabs.length) app.askQuit(true);
      else api.quitApp().catch(() => {});
      return;
    }
    // Windows의 WebView2는 브라우저 단축키를 그대로 갖고 있다. 새로 고침이면 열린 탭이 모두 사라진다. 터미널은 이 키들을 스스로 받아 처리한다
    if (!IS_MAC && isBrowserKey(e) && !(e.target as HTMLElement)?.closest?.('.xterm, [data-remote-input]')) e.preventDefault();
    // 단축키 입력 칸에서는 가로채지 않는다
    if ((e.target as HTMLElement)?.dataset?.shortcutInput) return;
    // 한글 조합 중에는 단축키로 보지 않는다
    if (e.isComposing) return;
    // 목록·단추·입력칸에서 누른 Enter·Space로 포커스가 옮겨 갔으면, 떼지 않은 그 반복은 버린다 (새로 연 터미널의 로그인 물음, 비밀번호 칸, 원격에 이어서 들어간다)
    const moved = e.repeat && held.el && held.el !== e.target && !held.el.closest?.('.xterm, [data-remote-input]');
    if (moved && (e.key === 'Enter' || e.key === ' ') && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    // RDP·VNC 화면에서는 키를 모두 원격으로 보낸다 (원격의 Ctrl+Shift+W 등이 SeonTerm 탭을 닫지 않게)
    if ((e.target as HTMLElement)?.closest?.('[data-remote-input]')) return;
    const action = matchAction(e, app.settings.shortcuts);
    if (!action) {
      // 누르고 있는 키로 탭이 닫혔거나(끊긴 탭의 Esc, 셸을 끝내는 Ctrl+D) 창이나 메뉴가 닫혔으면, 그 반복이 터미널에 들어가지 않게 버린다.
      // 보는 탭이 바뀌기만 한 것은 그대로 둔다 (동시 입력에서 뺀 칸에 치면 첫 글자에 앱이 다른 칸으로 옮긴다)
      const closed = held.over ? !overlay() : !!held.tab && !app.tabs.some((t) => t.id === held.tab);
      if (e.repeat && closed && (e.target === document.body || (e.target as HTMLElement)?.closest?.('.xterm'))) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      typeIntoActivePane(e);
      return;
    }
    // 대화상자가 열려 있으면 화면 확대·축소만 허용 (편집 중인 내용이 사라지거나 뒤의 탭이 닫히지 않게)
    const blocked = () => modalOpen() && !action.startsWith('zoom');
    if (blocked()) return;
    e.preventDefault();
    e.stopPropagation();
    // 방금 조합이 끝난 글자는 xterm이 타이머로 조금 뒤에 보낸다. 그 글자가 제자리에 들어간 뒤에 움직인다 (먼저 탭을 닫으면 남은 탭에 들어간다)
    if (app.composing) setTimeout(() => blocked() || app.runAction(action)); // 그사이 창이 떴을 수 있다
    else app.runAction(action);
  }

  /** 창의 다른 곳(버튼, 빈 곳, 사이드바 등)을 누른 뒤 친 글자는 지금 보는 탭(터미널·RDP·VNC)으로 보낸다.
   *  입력칸·대화상자·메뉴는 그대로 두고, 사이드바·탭 줄·파일 목록의 조작키(방향키·Enter·Delete 등)도 그대로 둔다 */
  function typeIntoActivePane(e: KeyboardEvent) {
    if (modalOpen() || app.menu || e.ctrlKey || e.metaKey || e.altKey) return;
    const el = e.target as HTMLElement | null;
    if (el?.closest?.('input, textarea, select, [contenteditable], [role="menu"], [role="search"], .xterm')) return;
    // 사이드바·탭 줄·파일 목록은 Space·Enter·Backspace를 자기 조작에 쓴다
    const navArea = !!el?.closest?.('[role="tree"], [role="tablist"], [role="listbox"], [role="grid"]');
    // Windows 입력기(한글 등)는 조합을 시작하는 글자 키를 'Process'로 알린다 → 글자 키와 같이 포커스만 옮긴다
    const imeLetter = e.key === 'Process' && /^Key[A-Z]$/.test(e.code);
    const printable = (e.key.length === 1 && !(navArea && e.key === ' ')) || imeLetter;
    // 글자가 아닌 키는 Enter·Backspace만, 조작 영역이 아닐 때만 보낸다. AI 탭은 Esc도 (하던 일을 멈추는 키)
    const keys: Record<string, string> = { Enter: '\r', Backspace: '\x7f', ...(app.activeTab?.kind === 'ai' && { Escape: '\x1b' }) };
    const special = e.key in keys && !navArea;
    if (!printable && !special) return;
    const tab = app.focusActivePane();
    if (!tab) return;
    held.el = null; // 보는 탭에 넘긴 키다. 이어지는 반복도 그리로 간다
    if (printable) return; // 포커스만 옮기면 이 글자는 새로 포커스된 곳으로 들어간다 (기본 동작을 막지 않음)
    // Enter·Backspace는 글자 입력 이벤트가 없어서 직접 보낸다 (버튼이 Enter로 눌리지 않게 막는다)
    e.preventDefault();
    if (tab.kind === 'ai' && e.key === 'Enter' && e.shiftKey && tab.aiOff !== 'over') app.sendInput(tab.id, SOFT_ENTER);
    else if (tab.kind === 'ssh' || tab.kind === 'local' || tab.kind === 'ai') app.sendInput(tab.id, keys[e.key]);
  }

  // 입력창 밖에서는 브라우저 기본 우클릭 메뉴를 막는다
  function onContextMenu(e: MouseEvent) {
    const el = e.target as HTMLElement;
    if (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA') e.preventDefault();
  }

  /** 끌기 시작한 너비에서 포인터 자리를 뺀 값 */
  let resizeFrom = 0;
  const clamp = (w: number, min: number, max: number) => Math.round(Math.min(max, Math.max(min, w)));
</script>

<svelte:window onkeydowncapture={onKeydown} oncontextmenu={onContextMenu} onpointerdowncapture={() => app.notePress()} />

<!-- 바로 앞 요소(사이드바, 탭 목록)의 너비를 끌어서 바꾸는 경계선. dir: 오른쪽으로 끌 때 넓어지면 1, 좁아지면 -1.
     끄는 동안의 움직임이 옆의 원격 화면으로 가지 않게 포인터를 붙잡고, 보고 있던 화면이 포커스를 잃지 않게 mousedown을 막는다 -->
{#snippet divider(dir: number, set: (w: number) => void)}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div
    class="resizer"
    role="separator"
    aria-orientation="vertical"
    onmousedown={(e) => e.preventDefault()}
    onpointerdown={(e) => {
      if (e.button !== 0) return;
      e.currentTarget.setPointerCapture(e.pointerId);
      resizeFrom = e.currentTarget.previousElementSibling!.getBoundingClientRect().width - dir * e.clientX;
    }}
    onpointermove={(e) => e.currentTarget.hasPointerCapture(e.pointerId) && set(resizeFrom + dir * e.clientX)}
  ></div>
{/snippet}

<div class="shell">
  <Toolbar />
  <div class="main">
    <aside style:width="{sidebarWidth}px">
      <Sidebar />
    </aside>
    {@render divider(1, (w) => (sidebarWidth = clamp(w, 170, 420)))}
    <!-- 탭을 옆에 둘 때도 놓는 방향만 바꾼다 (Workspace를 다시 만들면 접속이 모두 끊긴다) -->
    <section class="content {app.tabSide ?? ''}">
      <TabBar width={tabsWidth} />
      {#if app.tabSide}
        {@render divider(app.tabSide === 'left' ? 1 : -1, (w) => (tabsWidth = clamp(w, 140, 400)))}
      {/if}
      <Workspace />
    </section>
  </div>
  <StatusBar />
</div>

<!-- {#key}: 내용이 바뀌면 새로 그려서 열릴 때 값으로 다시 초기화 -->
{#key app.dialog}
  {#if app.dialog}
    {#if (app.dialog.mode === 'edit' ? app.dialog.session.session_type : app.dialog.type) === 'AI'}
      <AiDialog dlg={app.dialog} />
    {:else}
      <SessionDialog dlg={app.dialog} />
    {/if}
  {/if}
{/key}
{#if app.settingsOpen}
  <SettingsDialog />
{/if}
{#if app.multiPasteOpen}
  <MultiPasteDialog />
{/if}
{#if app.bulkOpen}
  <BulkCreateDialog folder={app.bulkOpen.folder} />
{/if}
{#if app.importOpen}
  <ImportDialog />
{/if}
{#if app.movePick}
  <FolderPickDialog pick={app.movePick} />
{/if}
{#key app.ask}
  {#if app.ask}<AskDialog ask={app.ask} />{/if}
{/key}
{#if app.quitAsk}
  <QuitDialog />
{/if}
{#key app.menu}
  {#if app.menu}<ContextMenu menu={app.menu} />{/if}
{/key}

<style>
  .shell {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .main {
    flex: 1;
    display: flex;
    min-height: 0;
  }
  aside {
    flex: none;
    background: var(--bg-side);
    border-right: 1px solid var(--border);
    min-width: 0;
  }
  .resizer {
    width: 4px;
    margin-left: -2px;
    margin-right: -2px;
    cursor: col-resize;
    z-index: 2;
  }
  .resizer:hover {
    background: var(--accent-soft);
  }
  .content {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
    background: var(--bg-term);
  }
  .content.left {
    flex-direction: row;
  }
  .content.right {
    flex-direction: row-reverse;
  }
  /* 탭 목록 쪽에만 걸친다 (화면 쪽은 터미널 스크롤 막대나 로그인 창에 가려 잡히지 않는다) */
  .left .resizer {
    margin: 0 0 0 -4px;
  }
  .right .resizer {
    margin: 0 -4px 0 0;
  }
</style>
