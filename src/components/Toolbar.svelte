<script lang="ts">
  import { app, type MenuItem } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { shortcutLabel } from '../lib/shortcuts';
  import { AI_TOOLS, lookOf, tabName, type Layout, type Session, type SessionType } from '../lib/types';

  const layouts: { id: Layout; icon: string }[] = [
    { id: 'single', icon: 'ti-square' },
    { id: 'cols', icon: 'ti-layout-columns' },
    { id: 'rows', icon: 'ti-layout-rows' },
    { id: 'grid', icon: 'ti-layout-grid' },
  ];

  const layoutIcon = $derived(layouts.find((l) => l.id === app.effectiveLayout)?.icon ?? 'ti-square');

  /** 하는 일이 같은 종류끼리 한 단추에 묶는다: 파일 화면을 쓰는 것, 원격 화면을 보는 것 */
  const GROUPS: { id: 'files' | 'screens'; icon: string; tone: string; types: SessionType[] }[] = [
    { id: 'files', icon: 'ti-folders', tone: 'sftp', types: ['SFTP', 'FTP', 'S3'] },
    { id: 'screens', icon: 'ti-device-desktop', tone: 'rdp', types: ['RDP', 'VNC'] },
  ];

  /** 세션 ⌄: 목록에 저장할 세션 만들기 */
  function dropNew(e: MouseEvent) {
    app.dropMenu(e, 'new', app.newSessionItems(''));
  }

  /** 파일 ⌄, 원격 화면 ⌄: 고른 종류로 바로 연결 */
  function dropGroup(e: MouseEvent, group: (typeof GROUPS)[number]) {
    app.dropMenu(
      e,
      group.id,
      group.types.map((type) => app.typeItem(type, () => (app.dialog = { mode: 'quick', type }))),
    );
  }

  /** AI ⌄: 저장한 프로젝트(최근에 연 것부터)와 새로 켜기 */
  function dropAi(e: MouseEvent) {
    const age = (id: string) => (app.recent.indexOf(id) + 1 || Infinity);
    const saved = app.sessions.filter((s) => s.session_type === 'AI').sort((a, b) => age(a.id) - age(b.id) || a.order - b.order);
    // 이미 켜 두었으면 그 탭으로 간다 (한 폴더에 둘을 켜면 같은 파일을 함께 고치게 된다. 하나 더 켜기는 탭의 오른쪽 클릭 메뉴에 있다)
    const running = (s: Session) => app.tabs.find((x) => x.session?.id === s.id && x.session.host === s.host && x.status === 'connected' && x.aiOff !== 'over');
    const items: MenuItem[] = saved.map((s) => {
      const { icon, tone } = lookOf('ai', s);
      const action = () => {
        const tab = running(s); // 메뉴를 열어 둔 사이에 닫혔을 수 있다
        if (tab) app.activate(tab.id);
        else app.openSession(s);
      };
      return { label: s.name || s.host, sub: running(s) ? t('ai.opened') : app.shortPath(s.host), icon, tone, action };
    });
    if (saved.length) items.unshift({ head: t('ai.projects') }), items.push({ divider: true });
    for (const tool of AI_TOOLS) {
      items.push({ label: t('ai.openFolder', { name: tool.name }), sub: t('ai.pickFolder'), icon: tool.icon, tone: tool.tone, action: () => app.openAiFolder(tool.id) });
    }
    items.push({ label: t('ai.newSession'), sub: t('ai.saved'), icon: 'ti-plus', action: () => (app.dialog = { mode: 'new', type: 'AI', folder: '' }) });
    app.dropMenu(e, 'ai', items);
  }

  function dropSplit(e: MouseEvent) {
    // 동시입력 중에는 항상 분할되므로 단일 화면은 고를 수 없다
    const list = layouts.filter((l) => !(app.broadcast && l.id === 'single'));
    app.dropMenu(
      e,
      'split',
      list.map((l) => ({ label: t(`layout.${l.id}`), icon: l.id === app.effectiveLayout ? 'ti-check' : l.icon, action: () => (app.layout = l.id) })),
    );
  }

  /** 오른쪽 클릭: 분할 화면에 보일 탭 고르기. 고를 때마다 메뉴를 다시 열어 여러 개를 이어서 고를 수 있다 */
  function openSplitTabsMenu(x: number, y: number) {
    const hidden = app.splitHidden;
    app.menu = {
      x,
      y,
      items: [
        ...app.splitPool.map((tab) => ({
          label: tabName(tab),
          // 뺀 탭이라도 지금 화면에 있으면 체크로 보인다 (보고 있는 탭 등)
          icon: hidden.includes(tab.id) && !app.visibleIds.includes(tab.id) ? 'ti-square' : 'ti-square-check',
          action: () => {
            if (hidden.includes(tab.id) && !app.visibleIds.includes(tab.id)) {
              app.splitHidden = hidden.filter((id) => id !== tab.id);
            } else {
              // 보고 있는 탭을 빼면 남은 탭 중 첫 번째로 옮겨 간다 (남는 탭이 없으면 뺄 수 없음)
              const next = app.splitPool.find((o) => o.id !== tab.id && !hidden.includes(o.id));
              if (!next) {
                app.toast(t('split.keepOne'), 'info');
                openSplitTabsMenu(x, y);
                return;
              }
              app.splitHidden = [...hidden.filter((id) => id !== tab.id), tab.id];
              if (app.activeId === tab.id) app.activeId = next.id;
            }
            // 단일 화면이었다면 고른 탭이 보이게 격자로 나눈다
            if (app.layout === 'single') app.layout = 'grid';
            openSplitTabsMenu(x, y);
          },
        })),
        { divider: true },
        { label: t('split.showAll'), icon: 'ti-eye', action: () => (app.splitHidden = []) },
      ],
    };
  }

  /** 누른 단추가 화면(터미널, 원격)의 포커스를 가져가지 않게 한다. 메뉴를 닫은 뒤 치는 키가 보던 화면으로 가고, Enter가 단추를 다시 누르지 않는다.
   *  입력칸(검색창, 탭 이름)에 치던 중이면 막지 않는다. 포커스가 거기 남으면 새로 연결한 화면이 포커스를 가져가지 않아, 이어서 친 비밀번호가 검색창에 들어간다 */
  function keepFocus(e: MouseEvent) {
    if (document.activeElement?.closest('.xterm, [data-remote-input]')) e.preventDefault();
  }
</script>

<!-- 눌러서 드롭다운을 여는 단추 -->
{#snippet drop(key: string, icon: string, label: string, title: string, onclick: (e: MouseEvent) => void)}
  <button class="tool drop" class:open={app.menu?.key === key} {title} aria-haspopup="menu" aria-expanded={app.menu?.key === key} data-drop={key} onmousedown={keepFocus} {onclick}>
    <span class="face"><i class="ti {icon}"></i><span>{label}</span></span>
    <i class="ti ti-chevron-down"></i>
  </button>
{/snippet}

<header class="toolbar">
  {@render drop('new', 'ti-plus', t('tb.session'), t('sb.newSession'), dropNew)}
  <div class="sep"></div>
  <!-- 로컬은 누르면 바로 기본 셸이 열린다. 오른쪽 클릭·화살표: 셸 고르기 -->
  <div class="split-tool">
    <button
      class="tool"
      title={t('tb.localTip')}
      onmousedown={keepFocus}
      onclick={() => app.openLocal()}
      oncontextmenu={(e) => {
        e.preventDefault();
        app.openShellMenu(e.clientX, e.clientY);
      }}
    >
      <i class="ti ti-prompt kc-local"></i><span>{t('tb.local')}</span>
    </button>
    <button
      class="tool caret"
      class:open={app.menu?.key === 'local'}
      title={t('tb.shellMenuTip')}
      aria-label={t('tb.shellMenuTip')}
      aria-haspopup="menu"
      aria-expanded={app.menu?.key === 'local'}
      data-drop="local"
      onmousedown={keepFocus}
      onclick={(e) => app.dropShellMenu(e, e.currentTarget.parentElement!)}
    >
      <i class="ti ti-chevron-down"></i>
    </button>
  </div>
  {@render drop('ai', 'ti-sparkles kc-ai', 'AI', t('ai.tip', { names: AI_TOOLS.map((x) => x.name).join(', ') }), dropAi)}
  <div class="sep"></div>
  <button
    class="tool"
    title="{t('tb.quickTip', { type: 'SSH' })} ({shortcutLabel('newSession', app.settings.shortcuts)})"
    onmousedown={keepFocus}
    onclick={() => (app.dialog = { mode: 'quick', type: 'SSH' })}
  >
    <i class="ti ti-terminal-2 kc-ssh"></i><span>SSH</span>
  </button>
  {#each GROUPS as g (g.id)}
    {@render drop(g.id, `${g.icon} kc-${g.tone}`, t(`tb.${g.id}`), t('tb.quickTip', { type: g.types.join(' · ') }), (e) => dropGroup(e, g))}
  {/each}
  <div class="sep"></div>
  <button
    class="tool drop"
    class:on={app.effectiveLayout !== 'single'}
    class:open={app.menu?.key === 'split'}
    title={t('tb.splitTip')}
    aria-haspopup="menu"
    aria-expanded={app.menu?.key === 'split'}
    data-drop="split"
    onmousedown={keepFocus}
    onclick={dropSplit}
    oncontextmenu={(e) => {
      e.preventDefault();
      if (!app.tabs.length) return;
      const r = e.currentTarget.getBoundingClientRect();
      openSplitTabsMenu(r.left, r.bottom + 4);
    }}
  >
    <span class="face"><i class="ti {layoutIcon}"></i><span>{t('tb.split')}</span></span>
    <i class="ti ti-chevron-down"></i>
  </button>
  <button class="tool" class:on={app.broadcast} title={t('tb.multiTip')} onclick={() => app.toggleBroadcast()}>
    <i class="ti ti-broadcast"></i><span>{t('tb.multi')}</span>
  </button>
  <!-- 동시 붙여넣기는 동시 입력을 켰을 때만 보인다 -->
  {#if app.broadcast}
    <button
      class="tool"
      title={t('tb.multiPasteTip', { key: shortcutLabel('multiPaste', app.settings.shortcuts) })}
      onmousedown={keepFocus}
      onclick={() => (app.multiPasteOpen = true)}
    >
      <i class="ti ti-clipboard-list"></i><span>{t('tb.multiPaste')}</span>
    </button>
  {/if}
  <div class="spacer"></div>
  <button class="tool" title={t('tb.settings')} onmousedown={keepFocus} onclick={() => (app.settingsOpen = true)}>
    <i class="ti ti-settings"></i><span>{t('tb.settings')}</span>
  </button>
</header>

<style>
  .toolbar {
    display: flex;
    align-items: stretch;
    gap: 2px;
    padding: 6px 8px;
    background: var(--bg-bar);
    border-bottom: 1px solid var(--border);
    flex: none;
  }
  .tool,
  .face {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 3px;
  }
  .tool {
    min-width: 54px;
    padding: 5px 8px;
    border-radius: var(--radius);
    color: var(--text-dim);
    transition: background 0.12s, color 0.12s;
  }
  .tool i {
    font-size: 20px;
  }
  .tool span {
    font-size: 11px;
    white-space: nowrap;
  }
  .tool:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .tool:hover,
  .tool.open {
    background: var(--bg-hover);
    color: var(--text-strong);
  }
  .tool.on {
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .tool.on i {
    color: var(--accent);
  }
  .drop {
    flex-direction: row;
    gap: 2px;
    padding-right: 3px;
  }
  .face {
    min-width: 38px;
  }
  .split-tool {
    display: flex;
    align-items: stretch;
  }
  .split-tool .tool:first-child {
    border-top-right-radius: 0;
    border-bottom-right-radius: 0;
    padding-right: 0;
    min-width: 46px;
  }
  .tool.caret {
    min-width: 0;
    padding: 5px 3px 5px 2px;
    border-top-left-radius: 0;
    border-bottom-left-radius: 0;
  }
  .drop > i,
  .caret i {
    font-size: 12px;
  }
  .sep {
    width: 1px;
    background: var(--border);
    margin: 6px 6px;
  }
  .spacer {
    flex: 1;
  }
</style>
