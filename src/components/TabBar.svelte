<script lang="ts">
  import { app, type MenuItem } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { lookOf, sessionAddr, tabName, type Tab } from '../lib/types';
  import ActivityMark from './ActivityMark.svelte';
  import { modalOpen } from './Modal.svelte';
  import TabList from './TabList.svelte';

  /** width: 탭을 옆에 세로로 둘 때의 너비 */
  let { width }: { width: number } = $props();
  /** 탭을 옆에 두면 그쪽, 위쪽이면 null */
  const side = $derived(app.tabSide);

  function menu(e: MouseEvent, tab: Tab) {
    if (tab.id === naming) return; // 이름 칸에서는 OS의 붙여넣기 메뉴
    endDrag(false);
    const idx = app.tabs.findIndex((x) => x.id === tab.id);
    const prev = app.tabs[idx - 1];
    const next = app.tabs[idx + 1];
    const [back, ahead] = side ? (['Up', 'Down'] as const) : (['Left', 'Right'] as const);
    const items: MenuItem[] = [
      { label: t(tab.kind === 'ai' ? 'ai.again' : 'menu.reconnect'), icon: tab.kind === 'ai' ? 'ti-message-plus' : 'ti-refresh', action: () => app.reconnect(tab.id) },
      ...(tab.kind === 'ssh'
        ? [{ label: t('menu.reconnectAs'), icon: 'ti-user-question', action: () => app.reconnectAs(tab.id) }]
        : []),
      { divider: true },
      { label: t('menu.rename'), icon: 'ti-edit', action: () => (naming = tab.id) },
    ];
    if (prev) items.push({ label: t(`menu.move${back}`), icon: `ti-arrow-${back.toLowerCase()}`, action: () => move(tab.id, prev.id, 'before') });
    if (next) items.push({ label: t(`menu.move${ahead}`), icon: `ti-arrow-${ahead.toLowerCase()}`, action: () => move(tab.id, next.id, 'after') });
    items.push({ divider: true }, { label: t('menu.close'), icon: 'ti-x', action: () => app.closeTab(tab.id) });
    if (app.tabs.length > 1) items.push({ label: t('menu.closeOthers'), icon: 'ti-layers-subtract', action: () => app.closeOthers(tab.id) });
    if (prev) items.push({ label: t(`menu.close${back}`), icon: `ti-arrow-bar-to-${back.toLowerCase()}`, action: () => app.closeSide(tab.id, -1) });
    if (next) items.push({ label: t(`menu.close${ahead}`), icon: `ti-arrow-bar-to-${ahead.toLowerCase()}`, action: () => app.closeSide(tab.id, 1) });
    if (app.tabs.length > 1) items.push({ label: t('menu.closeAll'), icon: 'ti-square-x', action: () => app.closeAll() });
    app.openMenu(e, items);
  }

  function onAux(e: MouseEvent, tab: Tab) {
    if (e.button === 1 && tab.id !== naming) {
      e.preventDefault();
      app.closeTab(tab.id);
    }
  }

  /** 풍선 도움말: 이름(잘려 보일 때가 있다), 이름을 바꾼 탭이면 원래 제목도, 접속 주소, 프로그램이 알린 상태 */
  const tip = (tab: Tab) => [tab.name, tab.title, tab.session && sessionAddr(tab.session), tab.activity && t(`act.${tab.activity}`), tab.aiOff === 'later' && t('ai.pending')].filter(Boolean).join('\n');

  /** 탭을 만진 뒤 키보드를 보고 있는 화면으로 돌려준다 (닫히는 메뉴가 옮기는 포커스보다 늦게).
   *  화면이 받지 못하면(연결 전의 RDP, SFTP 등) 보고 있는 탭에 둔다. 끈 탭에 남으면 이어서 친 스페이스가 그 탭을 고른다 */
  function backToPane() {
    requestAnimationFrame(() => {
      if (modalOpen()) return;
      app.focusActivePane();
      if (!document.activeElement?.closest('.workspace')) strip?.querySelector<HTMLElement>('.tab.active')?.focus({ preventScroll: true });
    });
  }

  /** 메뉴로 한 칸 옮기기 */
  function move(id: string, targetId: string, position: 'before' | 'after') {
    app.moveTab(id, targetId, position);
    backToPane();
    requestAnimationFrame(() => show(id));
  }

  // ── 이름 바꾸기 (더블클릭 · 오른쪽 클릭 메뉴) ─────────────
  /** 이름을 고치는 탭 */
  let naming = $state<string | null>(null);
  /** 이어서 누르기(더블클릭)의 첫 누름: 어느 층이었는지, 누른 탭(✕ 등 단추면 없음), 그때 보고 있던 탭인지 */
  let start: { layer: string; tab?: string; viewed: boolean; button: number; x: number; y: number; at: number } | null = null;
  /** 지금 누름이 두 번째 이후인가 */
  let again = false;
  /** 뒤따르는 클릭을 버린다 */
  let swallowClick = false;

  const layerOf = (el: Element) => (el.closest('.menu, .tablist') ? 'menu' : el.closest('.tabbar') ? 'tabs' : 'rest');

  // 첫 클릭으로 탭이 바뀌면 줄이 밀리거나 RDP 단추가 나타나고, 메뉴나 대화상자는 사라져서, 두 번째 클릭이 옆 탭·Ctrl+Alt+Del·
  // 메뉴 뒤의 탭에 떨어질 수 있다 → 첫 누름이 탭이었거나 다른 층이었으면 버리고, 이름은 처음 누른 탭을 고친다
  function onDown(e: MouseEvent) {
    const el = e.target as Element;
    const layer = layerOf(el);
    again = e.detail > 1 && e.button === start?.button;
    if (!again || !start) {
      const tab = el.closest('button, input') ? undefined : el.closest<HTMLElement>('.tab')?.dataset.tab;
      start = { layer, tab, viewed: tab === app.activeId, button: e.button, x: e.clientX, y: e.clientY, at: e.timeStamp };
    }
    swallowClick = again && (!!start.tab || layer !== start.layer);
    if (layer !== start.layer) {
      e.preventDefault(); // 메뉴로 연 이름 칸이 포커스를 잃지 않게
      e.stopPropagation();
    }
    if (e.button === 1 && el.closest('.tab')) e.preventDefault(); // Windows: 닫으려고 누른 가운데 버튼이 자동 스크롤을 켜지 않게
  }

  /** RDP 화면과 분할 칸은 mousedown보다 먼저 오는 pointerdown에 움직인다. 몇 번째 누름인지 알려 주지 않으므로 시간과 거리로 본다 */
  function onPointer(e: PointerEvent) {
    if (!start || e.timeStamp - start.at > 500 || Math.hypot(e.clientX - start.x, e.clientY - start.y) > 5) return;
    if (layerOf(e.target as Element) !== start.layer) e.stopPropagation();
  }

  function onClick(e: MouseEvent) {
    if (swallowClick && e.detail) e.stopPropagation(); // detail 0은 키보드로 누른 것
    swallowClick = false;
  }

  function onDouble(e: MouseEvent) {
    if (start?.layer === 'menu') return e.stopPropagation(); // 메뉴 뒤의 세션이 열리지 않게
    const tab = again && app.tabs.find((x) => x.id === start?.tab);
    if (!tab) return;
    // 원격 화면은 잠겨 있는지 알 수 없으니 보고 있던 것만 (탭을 고르려고 두 번 누른 뒤 친 비밀번호가 이름이 되지 않게)
    const remote = tab.kind === 'rdp' || tab.kind === 'vnc';
    if (app.canRename(tab) && (start?.viewed || !remote)) naming = tab.id;
    else backToPane();
    again = false;
  }

  function nameField(node: HTMLInputElement, name: string) {
    node.defaultValue = name; // value로 묶으면 치는 도중에 셸 이름이 정해질 때 덮인다
    node.focus();
    node.select();
  }

  function endNaming(input: HTMLInputElement, save: boolean) {
    const id = naming;
    naming = null; // 입력칸이 사라지면서 또 오는 blur에 저장하지 않게 먼저 비운다
    if (id && save && input.value !== input.defaultValue) app.setTabName(id, input.value);
  }

  function nameKey(e: KeyboardEvent & { currentTarget: HTMLInputElement }) {
    if (e.isComposing || e.keyCode === 229) return; // 한글 조합을 끝내는 키
    if (!['Enter', 'Escape', 'Tab'].includes(e.key)) return;
    e.preventDefault(); // 같은 키가 셸에도 들어가지 않게 (치다 만 명령이 실행된다)
    if (e.repeat) return; // 메뉴에서 누른 Enter를 아직 떼지 않았다
    endNaming(e.currentTarget, e.key !== 'Escape');
    window.addEventListener('keydown', muteHeld, true);
    backToPane();
  }

  /** 끝낸 키를 계속 누르고 있어도 포커스를 돌려받은 셸에 들어가지 않게 반복을 버린다. 새로 누르면 풀린다 */
  function muteHeld(e: KeyboardEvent) {
    if (!e.repeat) return window.removeEventListener('keydown', muteHeld, true);
    e.preventDefault();
    e.stopImmediatePropagation();
  }

  // ── 끌어서 순서 바꾸기 (포인터 이벤트를 쓰는 까닭은 사이드바와 같다) ────
  /** 줄 방향으로 이만큼 움직여야 끌기다. 탭은 뗄 때 골라지므로, 밀리면서 누른 것이 끌기가 되지 않게 넉넉히 둔다 (사이드바와 같은 값) */
  const DRAG_START_PX = 15;
  const SCROLL_EDGE_PX = 32;
  /** 탭 목록에서 옆으로 이만큼 벗어나면 놓아도 옮기지 않는다 */
  const FAR_PX = 60;
  let press: { id: string; x: number; y: number; pointerId: number; el: HTMLElement } | null = null;
  /** 끌고 있는 탭 */
  let dragId = $state<string | null>(null);
  /** 놓을 자리: 이 탭의 앞이나 뒤 */
  let drop = $state<{ id: string; position: 'before' | 'after' } | null>(null);
  let pointer = { x: 0, y: 0 };
  let scrollRaf = 0;

  function pressTab(e: PointerEvent, tab: Tab) {
    if (e.button !== 0 || press || app.tabs.length < 2 || (e.target as Element).closest('button, input')) return;
    press = { id: tab.id, x: e.clientX, y: e.clientY, pointerId: e.pointerId, el: e.currentTarget as HTMLElement };
    window.addEventListener('pointermove', onDragMove);
    window.addEventListener('pointerup', onDragUp);
    window.addEventListener('pointercancel', cancelDrag);
    window.addEventListener('keydown', onDragKey, true);
    window.addEventListener('blur', cancelDrag);
  }

  function onDragMove(e: PointerEvent) {
    if (!press || e.pointerId !== press.pointerId) return;
    if ((e.buttons & 1) === 0) return endDrag(false); // 창 밖에서 뗐다
    pointer = { x: e.clientX, y: e.clientY };
    if (!dragId) {
      if (Math.abs(side ? pointer.y - press.y : pointer.x - press.x) < DRAG_START_PX) return;
      press.el.setPointerCapture(press.pointerId); // 옆의 원격 화면으로 움직임이 가지 않게. 떼면 저절로 풀린다
      dragId = press.id;
      scrollRaf = requestAnimationFrame(autoScroll);
    }
    e.preventDefault();
    findDrop();
  }

  /** 포인터가 가리키는 틈을 찾는다: 가운데가 포인터보다 뒤에 있는 첫 탭의 앞, 없으면 맨 뒤 */
  function findDrop() {
    drop = null;
    if (!strip) return;
    const box = strip.getBoundingClientRect();
    const off = side ? Math.max(box.left - pointer.x, pointer.x - box.right) : Math.max(box.top - pointer.y, pointer.y - box.bottom);
    if (off > FAR_PX) return;
    const at = side ? pointer.y : pointer.x;
    const i = [...strip.querySelectorAll('.tab')].findIndex((el) => {
      const r = el.getBoundingClientRect();
      return (side ? r.top + r.height / 2 : r.left + r.width / 2) > at;
    });
    const from = app.tabs.findIndex((x) => x.id === dragId);
    const gap = i === -1 ? app.tabs.length : i;
    if (gap === from || gap === from + 1) return; // 제자리
    drop = i === -1 ? { id: app.tabs[gap - 1].id, position: 'after' } : { id: app.tabs[gap].id, position: 'before' };
  }

  /** 목록 끝에 가까이 끌고 가면 스크롤한다 */
  function autoScroll() {
    if (!dragId || !strip) return;
    const r = strip.getBoundingClientRect();
    const [at, lo, hi] = side ? [pointer.y, r.top, r.bottom] : [pointer.x, r.left, r.right];
    const over = Math.min(0, at - lo - SCROLL_EDGE_PX) + Math.max(0, at - hi + SCROLL_EDGE_PX);
    if (over) {
      const before = strip.scrollTop + strip.scrollLeft;
      strip[side ? 'scrollTop' : 'scrollLeft'] += Math.max(-20, Math.min(20, Math.round(over / 3) || Math.sign(over)));
      if (strip.scrollTop + strip.scrollLeft !== before) findDrop();
    }
    scrollRaf = requestAnimationFrame(autoScroll);
  }

  function onDragUp(e: PointerEvent) {
    if (press && e.pointerId === press.pointerId) endDrag(true);
  }

  function onDragKey(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    if (dragId) {
      e.preventDefault();
      e.stopPropagation();
      window.addEventListener('keydown', muteHeld, true);
    }
    endDrag(false);
  }

  const cancelDrag = () => endDrag(false);

  function endDrag(apply: boolean) {
    if (!press) return;
    window.removeEventListener('pointermove', onDragMove);
    window.removeEventListener('pointerup', onDragUp);
    window.removeEventListener('pointercancel', cancelDrag);
    window.removeEventListener('keydown', onDragKey, true);
    window.removeEventListener('blur', cancelDrag);
    cancelAnimationFrame(scrollRaf);
    const [id, to] = [dragId, drop];
    press = dragId = drop = null;
    if (!id) return; // 끌지 않았으면 평소 클릭이다
    start = null; // 더블클릭의 두 번째 누름에서 끈 것이면 이름 칸이 열리지 않게
    swallowClick = true; // 끈 탭을 고른 것이 되면 동시 입력이 치는 곳까지 바뀐다
    if (apply && to) app.moveTab(id, to.id, to.position);
    backToPane();
  }

  // ── 넘치는 탭: 좌우 스크롤 · 휠 · 선택한 탭 자동 표시 · 전체 목록 ─────
  let strip = $state<HTMLDivElement>();
  let canLeft = $state(false);
  let canRight = $state(false);

  function updateScroll() {
    if (!strip) return;
    canLeft = strip.scrollLeft > 1;
    canRight = strip.scrollLeft + strip.clientWidth < strip.scrollWidth - 1;
  }

  function scrollBy(dir: -1 | 1) {
    strip?.scrollBy({ left: dir * strip.clientWidth * 0.7, behavior: 'smooth' });
  }

  // 마우스 휠(세로)을 가로 스크롤로
  function onWheel(e: WheelEvent) {
    if (side || !strip || strip.scrollWidth <= strip.clientWidth) return;
    e.preventDefault();
    strip.scrollLeft += Math.abs(e.deltaY) > Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
  }

  // 탭 줄 크기·탭 개수가 바뀌면 스크롤 버튼 상태 갱신.
  // 줄이 짧아지면(RDP 버튼이 나타날 때, 창을 줄일 때 등) 보고 있는 탭이 가려지지 않게 스크롤한다
  $effect(() => {
    if (!strip) return;
    let room = 0;
    const ro = new ResizeObserver(() => {
      updateScroll();
      const now = strip?.[side ? 'clientHeight' : 'clientWidth'] ?? 0;
      if (now < room && app.activeId) show(app.activeId);
      room = now;
    });
    ro.observe(strip);
    return () => ro.disconnect();
  });
  $effect(() => {
    void app.tabs.length;
    requestAnimationFrame(updateScroll);
  });

  /** 탭이 가려져 있으면 보이는 곳까지 스크롤 */
  function show(id: string) {
    strip?.querySelector<HTMLElement>(`[data-tab="${id}"]`)?.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
  }
  $effect(() => {
    const id = app.activeId;
    void side; // 자리를 바꾼 뒤에도 보이게
    if (!strip || !id) return;
    requestAnimationFrame(() => show(id));
  });

  // 탭 키보드 조작: Enter·Space = 선택, ←/→(세로 목록이면 ↑/↓) = 옆 탭으로 포커스 이동, Home/End = 처음·끝 탭
  function onTabKey(e: KeyboardEvent, tab: Tab) {
    if (e.target !== e.currentTarget || e.isComposing) return; // 닫기 버튼 등 안쪽 요소는 스스로 처리
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      app.activate(tab.id);
      return;
    }
    const tabs = [...(strip?.querySelectorAll<HTMLElement>('.tab') ?? [])];
    const i = tabs.indexOf(e.currentTarget as HTMLElement);
    let next = -1;
    if (e.key === (side ? 'ArrowDown' : 'ArrowRight')) next = (i + 1) % tabs.length;
    else if (e.key === (side ? 'ArrowUp' : 'ArrowLeft')) next = (i - 1 + tabs.length) % tabs.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = tabs.length - 1;
    if (next < 0 || !tabs[next]) return;
    e.preventDefault();
    tabs[next].focus();
    tabs[next].scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }

  function openList(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    app.tabList = app.tabList ? null : { x: side === 'left' ? r.left : r.right - 370, y: r.bottom + 4 };
  }
</script>

{#snippet buttons()}
  <button
    class="add icon-btn"
    title={t('tb.localTip')}
    onclick={() => app.openLocal()}
    oncontextmenu={(e) => {
      e.preventDefault();
      app.openShellMenu(e.clientX, e.clientY);
    }}><i class="ti ti-plus"></i></button
  >
  {#if app.tabs.length > 1}
    <button class="list icon-btn" class:on={!!app.tabList} title={t(side ? 'tabs.search' : 'tabs.all')} data-tablist-toggle onclick={openList}>
      <i class="ti {side ? 'ti-search' : 'ti-chevron-down'}"></i>{#if canLeft || canRight}<span class="n">{app.tabs.length}</span>{/if}
    </button>
  {/if}
{/snippet}

<!-- 다른 앱에 다녀오면 첫 누름을 잊는다: Mac은 창을 앞으로 가져오는 클릭을 앱에 주지 않고, 이어서 누른 것을 두 번째로 센다 -->
<svelte:window onpointerdowncapture={onPointer} onmousedowncapture={onDown} onclickcapture={onClick} ondblclickcapture={onDouble} onblur={() => (start = null)} />

<div class="tabbar {side ? `side ${side}` : 'top'}" style:width={side ? `${width}px` : undefined}>
  {#if side}
    <div class="head"><span class="count">{t('st.tabs', { n: app.tabs.length })}</span>{@render buttons()}</div>
  {:else if canLeft || canRight}
    <button class="nav icon-btn" disabled={!canLeft} title={t('tabs.left')} onclick={() => scrollBy(-1)}><i class="ti ti-chevron-left"></i></button>
  {/if}
  <!-- 위쪽과 옆을 오갈 때 목록을 새로 만든다: WebKit(Mac)은 가려 두었던 스크롤 막대를 되살리지 않을 때가 있다 -->
  {#key !side}
    <div class="tabs" role="tablist" aria-label={t('tabs.all')} aria-orientation={side ? 'vertical' : 'horizontal'} bind:this={strip} onscroll={updateScroll} onwheel={onWheel}>
      {#each app.tabs as tab (tab.id)}
        {@const look = lookOf(tab.kind, tab.session)}
        <div
          class="tab"
          data-tab={tab.id}
          class:active={tab.id === app.activeId}
          class:dragging={tab.id === dragId}
          class:drop-before={drop?.id === tab.id && drop.position === 'before'}
          class:drop-after={drop?.id === tab.id && drop.position === 'after'}
          role="tab"
          tabindex={tab.id === app.activeId || (!app.activeId && tab === app.tabs[0]) ? 0 : -1}
          aria-selected={tab.id === app.activeId}
          title={tip(tab)}
          onpointerdown={(e) => pressTab(e, tab)}
          onclick={() => tab.id !== naming && app.activate(tab.id)}
          onkeydown={(e) => onTabKey(e, tab)}
          onauxclick={(e) => onAux(e, tab)}
          oncontextmenu={(e) => menu(e, tab)}
        >
          <!-- 위쪽에서는 상태가 점 자리에 나온다 (탭이 좁아도 이름이 밀려나지 않게. 끊긴 것은 점으로). 옆 목록에서는 오른쪽에 -->
          {#if tab.activity && !side && tab.status === 'connected'}<ActivityMark activity={tab.activity} />
          {:else}<span class="dot {tab.aiOff === 'later' ? '' : tab.status}"></span>{/if}
          <i class="ti {look.icon} kc-{look.tone}"></i>
          {#if tab.id === naming}
            <!-- data-shortcut-input: 치는 동안 앱 단축키(탭 닫기 등)가 듣지 않는다 (App.svelte)
                 blur: 다른 앱에 다녀오는 것이면(activeElement가 그대로) 열어 둔다 -->
            <input
              class="name"
              placeholder={tab.title}
              aria-label={t('tabs.name')}
              autocomplete="off"
              spellcheck="false"
              data-shortcut-input="1"
              use:nameField={tabName(tab)}
              onkeydown={nameKey}
              onblur={(e) => document.activeElement !== e.currentTarget && endNaming(e.currentTarget, true)}
            />
          {:else}
            <span class="title">{tabName(tab)}</span>
            {#if tab.activity && side}<span class="mark"><ActivityMark activity={tab.activity} long={width >= 180} /></span>{/if}
            {#if app.receivesBroadcast(tab)}
              <i class="ti ti-broadcast bc" title={t('st.multiOn')}></i>
            {/if}
            <!-- 다른 탭을 닫아도 보던 화면에 포커스가 남게 -->
            <button
              class="close"
              aria-label={t('menu.close')}
              onmousedown={(e) => e.preventDefault()}
              onclick={(e) => {
                e.stopPropagation();
                app.closeTab(tab.id);
              }}><i class="ti ti-x"></i></button
            >
          {/if}
        </div>
      {/each}
    </div>
  {/key}
  {#if !side}
    {#if canLeft || canRight}
      <button class="nav icon-btn" disabled={!canRight} title={t('tabs.right')} onclick={() => scrollBy(1)}><i class="ti ti-chevron-right"></i></button>
    {/if}
    {@render buttons()}
  {/if}
  {#if app.tabList}
    <TabList x={app.tabList.x} y={app.tabList.y} onclose={() => (app.tabList = null)} />
  {/if}
  <!-- 선택한 탭 전용 도구 버튼 (예: RDP의 Ctrl+Alt+Del · Win · 전체 화면) -->
  {#if app.activeId && app.paneActions[app.activeId]?.length}
    <div class="pane-actions">
      {#each app.paneActions[app.activeId] as a (a.id)}
        <button class="pa" title={a.title ?? a.label} onclick={a.run}><i class="ti {a.icon}"></i>{a.label}</button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .tabbar {
    display: flex;
    align-items: stretch;
    background: var(--bg-app);
    flex: none;
  }
  .top {
    border-bottom: 1px solid var(--border);
    height: 36px;
  }
  .side {
    flex-direction: column;
    /* 창이 좁으면 터미널 자리를 먼저 남긴다 */
    max-width: max(140px, 100% - 566px);
  }
  .left {
    border-right: 1px solid var(--border);
  }
  .right {
    border-left: 1px solid var(--border);
  }
  .head {
    display: flex;
    align-items: center;
    flex: none;
    height: 36px;
    padding-left: 12px;
    border-bottom: 1px solid var(--border);
    color: var(--text-mute);
    font-size: 12px;
  }
  .count {
    flex: 1;
    white-space: nowrap;
  }
  .pane-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex: none;
  }
  .top .pane-actions {
    margin-left: auto;
    padding: 0 8px;
    border-left: 1px solid var(--border);
  }
  .side .pane-actions {
    flex-wrap: wrap;
    padding: 6px;
    border-top: 1px solid var(--border);
  }
  .pa {
    display: flex;
    align-items: center;
    gap: 5px;
    height: 26px;
    padding: 0 10px;
    border-radius: var(--radius);
    font-size: 12px;
    color: var(--text-dim);
    white-space: nowrap;
  }
  .pa:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .pa:hover {
    background: var(--bg-hover);
    color: var(--text-strong);
  }
  .pa i {
    font-size: 15px;
  }
  .tabs {
    display: flex;
  }
  .top .tabs {
    overflow-x: auto;
    scrollbar-width: none;
    min-width: 0;
    flex: 0 1 auto;
  }
  .side .tabs {
    flex-direction: column;
    overflow: hidden auto;
    min-height: 0;
    flex: 1;
  }
  .nav {
    flex: none;
    margin: 5px 2px;
  }
  .nav:disabled {
    opacity: 0.3;
    cursor: default;
  }
  .list {
    flex: none;
    width: auto;
    padding: 0 6px;
    gap: 3px;
    margin: 5px 2px;
  }
  .list.on {
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .list .n {
    font-size: 11px;
  }
  .top .tabs::-webkit-scrollbar {
    display: none;
  }
  .tab {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 0 8px 0 12px;
    color: var(--text-dim);
    cursor: default;
    outline: none;
    position: relative;
    -webkit-user-select: none;
    user-select: none;
  }
  .top .tab {
    /* 탭이 많아지면 200px → 96px까지 줄어들고, 그 이상은 스크롤 */
    width: 200px;
    min-width: 96px;
    border-right: 1px solid var(--border);
  }
  .side .tab {
    flex: none;
    height: 30px;
  }
  .tab:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .tab:hover {
    background: var(--bg-bar);
    color: var(--text);
  }
  .tab.active {
    background: var(--bg-term);
    color: var(--text-strong);
  }
  .tab.active::after {
    content: '';
    position: absolute;
    inset: 0;
    background: var(--accent);
  }
  .top .tab.active::after {
    top: auto;
    bottom: -1px;
    height: 2px;
  }
  .side .tab.active::after {
    right: auto;
    width: 2px;
  }
  .tab.dragging {
    opacity: 0.45;
  }
  /* 끌어 온 탭이 놓일 자리 */
  .tab.drop-before::before,
  .tab.drop-after::before {
    content: '';
    position: absolute;
    inset: 0;
    background: var(--accent);
    z-index: 1;
  }
  .top .tab::before {
    width: 2px;
  }
  .top .drop-after::before {
    left: auto;
  }
  .side .tab::before {
    height: 2px;
  }
  .side .drop-after::before {
    top: auto;
  }
  .tab i {
    font-size: 15px;
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name {
    flex: 1;
    min-width: 0;
    height: 24px;
    padding: 0 5px;
    border-radius: 4px;
    border-color: var(--accent);
    -webkit-user-select: text;
    user-select: text;
  }
  .side .name {
    margin-left: -6px; /* 글자가 이름이 있던 자리에 그대로 놓이게 */
  }
  /* 탭이 좁아도 칠 자리가 있게 옆 탭 위로 겹친다 (탭 너비를 늘리면 다른 탭을 눌러 끝낼 때 그 탭이 밀려난다) */
  .top .name {
    position: absolute;
    z-index: 2;
    left: 41px;
    width: max(100% - 47px, 150px);
  }
  .top .tab:last-child .name {
    left: auto;
    right: 6px;
  }
  .bc {
    color: var(--accent);
    font-size: 13px !important;
  }
  /* 이름이 길게 보이도록 ✕는 가리킨 탭(위쪽에서는 보고 있는 탭도)에만 자리를 준다 */
  .close {
    display: none;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 20px;
    height: 20px;
    border-radius: 4px;
    color: var(--text-mute);
  }
  .tab:hover .close,
  .top .active .close {
    display: flex;
  }
  /* 옆 목록에서는 ✕가 상태 자리에 나온다 */
  .side .tab:hover .mark {
    display: none;
  }
  .close:hover {
    background: var(--bg-hover);
    color: var(--text-strong);
  }
  .add {
    flex: none;
    margin: 5px 6px;
  }
  .side .add {
    order: 1; /* 탭이 둘이 되어 검색 버튼이 생겨도 + 자리가 바뀌지 않게 */
  }
</style>
