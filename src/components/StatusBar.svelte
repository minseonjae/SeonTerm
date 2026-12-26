<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { describeForward, validForwards } from '../lib/forward';
  import { sessionAddr, tabName } from '../lib/types';
  import ActivityMark from './ActivityMark.svelte';

  const tab = $derived(app.activeTab);
  // 긴 이름이 오른쪽의 동시 입력 버튼을 밀어내지 않게 줄인다
  const name = $derived(tab ? tabName(tab).replace(/^(.{24}).+$/u, '$1…') : '');
  // 연결이 끊긴 탭에는 마지막 수치를 남기지 않는다
  const stats = $derived(tab && tab.status === 'connected' ? app.monitor[tab.id] : undefined);

  // 연결된 SSH 탭의 포트 포워딩 (개수와 목록 풍선 도움말). 접속 때와 같이 잘못된 값은 빼고 센다
  const forwards = $derived(tab?.kind === 'ssh' && tab.status === 'connected' ? validForwards(tab.session?.forwards).valid : []);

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
  <!-- 창이 좁으면 왼쪽이 줄어든다: 주소가 먼저 짧아지고, 그래도 모자라면 맨 뒤의 가동 시간부터 잘린다. 오른쪽의 단추는 늘 보인다 -->
  <div class="left">
    {#if tab}
      <span class="cell st-{tab.status}">
        <i class="ti {statusIcon[tab.status]}"></i>
        {tab.kind === 'ai' && tab.status === 'connected' ? name : t(`st.${tab.status}`, { name })}
      </span>
      {#if tab.activity}
        <span class="cell"><ActivityMark activity={tab.activity} />{t(`act.${tab.activity}`)}</span>
      {/if}
      {#if tab.session}
        <span class="addr mono dim" title={sessionAddr(tab.session)}>{tab.kind === 'ai' ? app.shortPath(tab.session.host) : sessionAddr(tab.session)}</span>
      {/if}
      {#if forwards.length}
        <span class="cell dim" title={`${t('fwd.statusTip', { n: forwards.length })}\n${forwards.map(describeForward).join('\n')}`}>
          <i class="ti ti-arrows-exchange"></i>{forwards.length}
        </span>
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
  </div>

  {#if app.waitingTabs.length}
    <button class="cell wait" title={app.waitingTabs.map(tabName).join('\n')} onclick={() => app.showWaiting()}>
      <ActivityMark activity="blocked" />{t('st.waiting', { n: app.waitingTabs.length })}
    </button>
  {/if}

  {#if app.effectiveLayout !== 'single'}
    <span class="cell dim"><i class="ti ti-layout-columns"></i>{t(`layout.${app.effectiveLayout}`)}</span>
  {/if}
  {#if app.broadcast}
    <button class="cell multi" onclick={() => app.toggleBroadcast()}><i class="ti ti-broadcast"></i>{t('st.multiOn')}</button>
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
  .left {
    display: flex;
    align-items: center;
    gap: 14px;
    flex: 1;
    min-width: 0;
    overflow: hidden;
  }
  .cell {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    flex: none;
  }
  .addr {
    min-width: 40px;
    overflow: hidden;
    text-overflow: ellipsis;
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
  .multi {
    color: var(--accent);
  }
  .wait {
    color: var(--text-strong);
  }
</style>
