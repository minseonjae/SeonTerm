<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import * as api from '../lib/api';
  import { shortcutLabel } from '../lib/shortcuts';
  import type { Layout, SessionType } from '../lib/types';

  const quick: { type: SessionType; icon: string }[] = [
    { type: 'SSH', icon: 'ti-terminal-2' },
    { type: 'SFTP', icon: 'ti-folders' },
    { type: 'RDP', icon: 'ti-device-desktop' },
    { type: 'VNC', icon: 'ti-screen-share' },
  ];

  const layouts: { id: Layout; icon: string }[] = [
    { id: 'single', icon: 'ti-square' },
    { id: 'cols', icon: 'ti-layout-columns' },
    { id: 'rows', icon: 'ti-layout-rows' },
    { id: 'grid', icon: 'ti-layout-grid' },
  ];

  const layoutIcon = $derived(layouts.find((l) => l.id === app.layout)?.icon ?? 'ti-square');

  function openSplitMenu(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    app.menu = {
      x: r.left,
      y: r.bottom + 4,
      items: layouts.map((l) => ({
        label: t(`layout.${l.id}`),
        icon: l.id === app.layout ? 'ti-check' : l.icon,
        action: () => (app.layout = l.id),
      })),
    };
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
  <button class="tool" title={t('tb.localTip')} onclick={() => app.openLocal()}>
    <i class="ti ti-prompt kc-local"></i><span>{t('tb.local')}</span>
  </button>
  {#each quick as q}
    <button class="tool" title={t('tb.quickTip', { type: q.type })} onclick={() => (app.dialog = { mode: 'quick', type: q.type })}>
      <i class="ti {q.icon} kc-{q.type.toLowerCase()}"></i><span>{q.type}</span>
    </button>
  {/each}
  <div class="sep"></div>
  <button class="tool" class:on={app.layout !== 'single'} title={t('tb.splitTip')} onclick={openSplitMenu}>
    <i class="ti {layoutIcon}"></i><span>{t('tb.split')}</span>
  </button>
  <button class="tool" class:on={app.broadcast} title={t('tb.multiTip')} onclick={() => app.toggleBroadcast()}>
    <i class="ti ti-broadcast"></i><span>{t('tb.multi')}</span>
  </button>
  <button class="tool" title={t('tb.multiPasteTip', { key: shortcutLabel('multiPaste', app.settings.shortcuts) })} onclick={() => (app.multiPasteOpen = true)}>
    <i class="ti ti-clipboard-list"></i><span>{t('tb.multiPaste')}</span>
  </button>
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
  .sep {
    width: 1px;
    background: var(--border);
    margin: 6px 6px;
  }
  .spacer {
    flex: 1;
  }
</style>
