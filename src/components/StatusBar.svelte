<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';

  const tab = $derived(app.activeTab);
  // 연결이 끊긴 탭에는 마지막 수치를 남기지 않는다
  const stats = $derived(tab && tab.status === 'connected' ? app.monitor[tab.id] : undefined);

  const statusIcon = { connecting: 'ti-loader-2', connected: 'ti-circle-check', disconnected: 'ti-plug-x', error: 'ti-alert-circle' };

  function rate(bps: number): string {
    if (bps < 1024) return `${Math.round(bps)} B/s`;
    if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(0)} KB/s`;
    return `${(bps / 1024 / 1024).toFixed(1)} MB/s`;
  }

  function level(p: number): string {
    return p >= 90 ? 'hot' : p >= 70 ? 'warm' : '';
  }
</script>

<footer class="status">
  {#if tab}
    <span class="cell st-{tab.status}">
      <i class="ti {statusIcon[tab.status]}"></i>
      {t(`st.${tab.status}`, { name: tab.title })}
    </span>
    {#if tab.session}
      <span class="cell mono dim">{tab.session.username ? tab.session.username + '@' : ''}{tab.session.host}:{tab.session.port}</span>
    {/if}
  {:else}
    <span class="cell dim">{t('st.idle')}</span>
  {/if}

  {#if stats}
    <span class="sep"></span>
    {#each [['CPU', stats.cpu_percent], ['RAM', stats.mem_percent], ['Disk', stats.disk_percent]] as [label, p]}
      <span class="cell metric">
        {label}
        <b>{Math.round(p as number)}%</b>
        <span class="bar"><span class="fill {level(p as number)}" style:width="{p}%"></span></span>
      </span>
    {/each}
    <span class="cell mono"><i class="ti ti-arrow-down"></i>{rate(stats.net_rx_speed)} <i class="ti ti-arrow-up"></i>{rate(stats.net_tx_speed)}</span>
    {#if stats.load_avg}<span class="cell dim mono">{t('st.load')} {stats.load_avg}</span>{/if}
    {#if stats.uptime}<span class="cell dim">{t('st.up')} {stats.uptime}</span>{/if}
  {/if}

  <span class="grow"></span>

  {#if app.effectiveLayout !== 'single'}
    <span class="cell dim"><i class="ti ti-layout-columns"></i>{t(`layout.${app.effectiveLayout}`)}</span>
  {/if}
  {#if app.broadcast}
    <button class="cell multi" onclick={() => (app.broadcast = false)}><i class="ti ti-broadcast"></i>{t('st.multiOn')}</button>
  {/if}
  <span class="cell dim">{t('st.tabs', { n: app.tabs.length })}</span>
</footer>

<style>
  .status {
    display: flex;
    align-items: center;
    gap: 14px;
    height: 26px;
    padding: 0 10px;
    background: var(--bg-bar);
    border-top: 1px solid var(--border);
    color: var(--text-dim);
    font-size: 11.5px;
    flex: none;
    white-space: nowrap;
    overflow: hidden;
  }
  .cell {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }
  .cell i {
    font-size: 13px;
  }
  .st-connected i {
    color: var(--ok);
  }
  .st-connecting i {
    color: var(--warn);
    animation: spin 1s linear infinite;
  }
  .st-error i,
  .st-disconnected i {
    color: var(--danger);
  }
  .mono {
    font-family: var(--font-mono);
    font-size: 11px;
  }
  .dim {
    color: var(--text-mute);
  }
  .sep {
    width: 1px;
    height: 14px;
    background: var(--border-strong);
  }
  .metric b {
    color: var(--text-strong);
    font-weight: 500;
    min-width: 30px;
    text-align: right;
  }
  .bar {
    width: 42px;
    height: 5px;
    border-radius: 3px;
    background: var(--bg-input);
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 0.4s;
  }
  .fill.warm {
    background: var(--warn);
  }
  .fill.hot {
    background: var(--danger);
  }
  .grow {
    flex: 1;
  }
  .multi {
    color: var(--accent);
  }
</style>
