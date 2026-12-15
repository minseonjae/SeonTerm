<script lang="ts">
  import { app, type MenuItem } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { KIND_ICONS, sessionAddr, type Tab } from '../lib/types';
  import TabList from './TabList.svelte';

  function menu(e: MouseEvent, tab: Tab) {
    const idx = app.tabs.findIndex((x) => x.id === tab.id);
    const items: MenuItem[] = [
      { label: t('menu.reconnect'), icon: 'ti-refresh', action: () => app.reconnect(tab.id) },
      ...(tab.kind === 'ssh'
        ? [{ label: t('menu.reconnectAs'), icon: 'ti-user-question', action: () => app.reconnectAs(tab.id) }]
        : []),
      { divider: true },
      { label: t('menu.close'), icon: 'ti-x', action: () => app.closeTab(tab.id) },
    ];
    if (app.tabs.length > 1) items.push({ label: t('menu.closeOthers'), icon: 'ti-layers-subtract', action: () => app.closeOthers(tab.id) });
    if (idx > 0) items.push({ label: t('menu.closeLeft'), icon: 'ti-arrow-bar-to-left', action: () => app.closeSide(tab.id, -1) });
    if (idx < app.tabs.length - 1) items.push({ label: t('menu.closeRight'), icon: 'ti-arrow-bar-to-right', action: () => app.closeSide(tab.id, 1) });
    if (app.tabs.length > 1) items.push({ label: t('menu.closeAll'), icon: 'ti-square-x', action: () => app.closeAll() });
    app.openMenu(e, items);
  }

  function onAux(e: MouseEvent, tab: Tab) {
    if (e.button === 1) {
      e.preventDefault();
      app.closeTab(tab.id);
    }
  }

  // ── 넘치는 탭: 좌우 스크롤 · 휠 · 선택한 탭 자동 표시 · 전체 목록 ─────
  let strip = $state<HTMLDivElement>();
  let canLeft = $state(false);
  let canRight = $state(false);
  let listPos = $state<{ x: number; y: number } | null>(null);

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
    if (!strip || strip.scrollWidth <= strip.clientWidth) return;
    e.preventDefault();
    strip.scrollLeft += Math.abs(e.deltaY) > Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
  }

  // 탭 줄 크기·탭 개수가 바뀌면 스크롤 버튼 상태 갱신
  $effect(() => {
    if (!strip) return;
    const ro = new ResizeObserver(updateScroll);
    ro.observe(strip);
    return () => ro.disconnect();
  });
  $effect(() => {
    void app.tabs.length;
    requestAnimationFrame(updateScroll);
  });

  // 선택한 탭이 가려져 있으면 보이는 곳까지 스크롤
  $effect(() => {
    const id = app.activeId;
    if (!strip || !id) return;
    requestAnimationFrame(() => {
      strip?.querySelector<HTMLElement>(`[data-tab="${id}"]`)?.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
    });
  });

  // 탭 키보드 조작: Enter·Space = 선택, ←/→ = 옆 탭으로 포커스 이동, Home/End = 처음·끝 탭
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
    if (e.key === 'ArrowRight') next = (i + 1) % tabs.length;
    else if (e.key === 'ArrowLeft') next = (i - 1 + tabs.length) % tabs.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = tabs.length - 1;
    if (next < 0 || !tabs[next]) return;
    e.preventDefault();
    tabs[next].focus();
    tabs[next].scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }

  function openList(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    listPos = listPos ? null : { x: r.right - 370, y: r.bottom + 4 };
  }
</script>

<div class="tabbar">
  {#if canLeft || canRight}
    <button class="nav icon-btn" disabled={!canLeft} title={t('tabs.left')} onclick={() => scrollBy(-1)}><i class="ti ti-chevron-left"></i></button>
  {/if}
  <div class="tabs" role="tablist" aria-label={t('tabs.all')} bind:this={strip} onscroll={updateScroll} onwheel={onWheel}>
    {#each app.tabs as tab (tab.id)}
      <div
        class="tab"
        data-tab={tab.id}
        class:active={tab.id === app.activeId}
        role="tab"
        tabindex={tab.id === app.activeId || (!app.activeId && tab === app.tabs[0]) ? 0 : -1}
        aria-selected={tab.id === app.activeId}
        title={tab.session ? sessionAddr(tab.session) : tab.title}
        onclick={() => app.activate(tab.id)}
        onkeydown={(e) => onTabKey(e, tab)}
        onauxclick={(e) => onAux(e, tab)}
        oncontextmenu={(e) => menu(e, tab)}
      >
        <span class="dot {tab.status}"></span>
        <i class="ti {KIND_ICONS[tab.kind]} kc-{tab.kind}"></i>
        <span class="title">{tab.title}</span>
        {#if app.receivesBroadcast(tab)}
          <i class="ti ti-broadcast bc" title={t('st.multiOn')}></i>
        {/if}
        <button
          class="close"
          aria-label={t('menu.close')}
          onclick={(e) => {
            e.stopPropagation();
            app.closeTab(tab.id);
          }}><i class="ti ti-x"></i></button
        >
      </div>
    {/each}
  </div>
  {#if canLeft || canRight}
    <button class="nav icon-btn" disabled={!canRight} title={t('tabs.right')} onclick={() => scrollBy(1)}><i class="ti ti-chevron-right"></i></button>
  {/if}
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
    <button class="list icon-btn" class:on={!!listPos} title={t('tabs.all')} data-tablist-toggle onclick={openList}>
      <i class="ti ti-chevron-down"></i>{#if canLeft || canRight}<span class="n">{app.tabs.length}</span>{/if}
    </button>
  {/if}
  {#if listPos}
    <TabList x={listPos.x} y={listPos.y} onclose={() => (listPos = null)} />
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
    border-bottom: 1px solid var(--border);
    flex: none;
    height: 36px;
  }
  .pane-actions {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 8px;
    border-left: 1px solid var(--border);
    flex: none;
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
    overflow-x: auto;
    scrollbar-width: none;
    min-width: 0;
    flex: 0 1 auto;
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
  .tabs::-webkit-scrollbar {
    display: none;
  }
  .tab {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 0 8px 0 12px;
    /* 탭이 많아지면 200px → 96px까지 줄어들고, 그 이상은 스크롤 */
    flex: 0 1 200px;
    min-width: 96px;
    max-width: 220px;
    border-right: 1px solid var(--border);
    color: var(--text-dim);
    cursor: default;
    outline: none;
    position: relative;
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
    left: 0;
    right: 0;
    bottom: -1px;
    height: 2px;
    background: var(--accent);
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
  .bc {
    color: var(--accent);
    font-size: 13px !important;
  }
  .close {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    border-radius: 4px;
    color: var(--text-mute);
    opacity: 0;
  }
  .tab:hover .close,
  .tab.active .close {
    opacity: 1;
  }
  .close:hover {
    background: var(--bg-hover);
    color: var(--text-strong);
  }
  .add {
    margin: 5px 6px;
  }
</style>
