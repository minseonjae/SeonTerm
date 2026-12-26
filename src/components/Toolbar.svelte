<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import * as api from '../lib/api';
  import { shortcutLabel } from '../lib/shortcuts';
  import { SESSION_TYPES, tabName, type Layout } from '../lib/types';

  const layouts: { id: Layout; icon: string }[] = [
    { id: 'single', icon: 'ti-square' },
    { id: 'cols', icon: 'ti-layout-columns' },
    { id: 'rows', icon: 'ti-layout-rows' },
    { id: 'grid', icon: 'ti-layout-grid' },
  ];

  const layoutIcon = $derived(layouts.find((l) => l.id === app.effectiveLayout)?.icon ?? 'ti-square');

  function openSplitMenu(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    app.menu = {
      x: r.left,
      y: r.bottom + 4,
      // 동시입력 중에는 항상 분할되므로 단일 화면은 고를 수 없다
      items: layouts
        .filter((l) => !(app.broadcast && l.id === 'single'))
        .map((l) => ({
          label: t(`layout.${l.id}`),
          icon: l.id === app.effectiveLayout ? 'ti-check' : l.icon,
          action: () => (app.layout = l.id),
        })),
    };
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

  function openShellMenu(e: MouseEvent) {
    const r = ((e.currentTarget as HTMLElement).parentElement ?? (e.currentTarget as HTMLElement)).getBoundingClientRect();
    app.openShellMenu(r.left, r.bottom + 4);
  }

  async function openLogs() {
    try {
      await api.openLogDirectory('ssh');
    } catch (e) {
      app.toast(`${t('log.failed')}: ${e}`, 'error');
    }
  }
</script>

<header class="toolbar">
  <button class="tool" title={t('tb.newSessionTip', { key: shortcutLabel('newSession', app.settings.shortcuts) })} onclick={() => (app.dialog = { mode: 'new', type: 'SSH', folder: '' })}>
    <i class="ti ti-plus"></i><span>{t('tb.session')}</span>
  </button>
  <div class="sep"></div>
  <!-- 클릭: 기본 셸 / 오른쪽 클릭·화살표: 셸 고르기 -->
  <div class="split-tool">
    <button class="tool" title={t('tb.localTip')} onclick={() => app.openLocal()} oncontextmenu={(e) => { e.preventDefault(); app.openShellMenu(e.clientX, e.clientY); }}>
      <i class="ti ti-prompt kc-local"></i><span>{t('tb.local')}</span>
    </button>
    <button class="tool caret" title={t('tb.shellMenuTip')} aria-label={t('tb.shellMenuTip')} onclick={openShellMenu}>
      <i class="ti ti-chevron-down"></i>
    </button>
  </div>
  {#each SESSION_TYPES as q}
    <button class="tool" title={t('tb.quickTip', { type: q.type })} onclick={() => (app.dialog = { mode: 'quick', type: q.type })}>
      <i class="ti {q.icon} kc-{q.type.toLowerCase()}"></i><span>{q.type}</span>
    </button>
  {/each}
  <div class="sep"></div>
  <button class="tool" class:on={app.effectiveLayout !== 'single'} title={t('tb.splitTip')}
    onclick={openSplitMenu}
    oncontextmenu={(e) => {
      e.preventDefault();
      if (!app.tabs.length) return;
      const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
      openSplitTabsMenu(r.left, r.bottom + 4);
    }}
  >
    <i class="ti {layoutIcon}"></i><span>{t('tb.split')}</span>
  </button>
  <button class="tool" class:on={app.broadcast} title={t('tb.multiTip')} onclick={() => app.toggleBroadcast()}>
    <i class="ti ti-broadcast"></i><span>{t('tb.multi')}</span>
  </button>
  <!-- 동시 붙여넣기는 동시 입력을 켰을 때만 보인다 -->
  {#if app.broadcast}
    <button
      class="tool"
      title={t('tb.multiPasteTip', { key: shortcutLabel('multiPaste', app.settings.shortcuts) })}
      onclick={() => (app.multiPasteOpen = true)}
    >
      <i class="ti ti-clipboard-list"></i><span>{t('tb.multiPaste')}</span>
    </button>
  {/if}
  <button class="tool" title={t('tb.logTip')} onclick={openLogs}>
    <i class="ti ti-file-text"></i><span>{t('tb.log')}</span>
  </button>
  <div class="spacer"></div>
  <button class="tool" title={t('tb.settings')} onclick={() => (app.settingsOpen = true)}>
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
  .tool {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 3px;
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
  .tool:hover {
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
  .split-tool {
    display: flex;
    align-items: stretch;
  }
  .split-tool .tool:first-child {
    border-top-right-radius: 0;
    border-bottom-right-radius: 0;
  }
  .tool.caret {
    min-width: 0;
    padding: 5px 2px;
    border-top-left-radius: 0;
    border-bottom-left-radius: 0;
  }
  .tool.caret i {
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
