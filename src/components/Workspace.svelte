<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { sessionAddr, tabName } from '../lib/types';
  import TerminalPane from './panes/TerminalPane.svelte';
  import ActivityMark from './ActivityMark.svelte';
  import Toasts from './Toasts.svelte';
  import Welcome from './Welcome.svelte';

  // SFTP(FTP 포함)·VNC·RDP 화면은 실제로 열 때 불러온다 (앱 시작을 가볍게, noVNC 등은 필요할 때만 로드)
  const SftpPane = () => import('./panes/SftpPane.svelte');
  const VncPane = () => import('./panes/VncPane.svelte');
  const RdpPane = () => import('./panes/RdpPane.svelte');

  const visible = $derived(app.visibleIds);
  const split = $derived(visible.length > 1);

  // 화면은 늘 같은 순서(id순)로 그리고 자리는 style:order로 정한다.
  // 탭 순서대로 그리면 탭을 옮길 때 화면이 떼였다 붙으면서 포커스와 파일 목록의 위치를 잃는다
  const panes = $derived([...app.tabs].sort((a, b) => (a.id < b.id ? -1 : 1)));

  // 분할 모드에서 격자 크기 계산
  const grid = $derived.by(() => {
    const n = visible.length;
    if (n <= 1) return { cols: 1, rows: 1 };
    if (app.effectiveLayout === 'cols') return { cols: n, rows: 1 };
    if (app.effectiveLayout === 'rows') return { cols: 1, rows: n };
    const cols = Math.ceil(Math.sqrt(n));
    return { cols, rows: Math.ceil(n / cols) };
  });
</script>

<div
  class="workspace"
  class:split
  style:grid-template-columns="repeat({grid.cols}, minmax(0, 1fr))"
  style:grid-template-rows="repeat({grid.rows}, minmax(0, 1fr))"
>
  {#each panes as tab (tab.id)}
    {@const idx = visible.indexOf(tab.id)}
    <div
      class="slot"
      class:hidden={idx === -1}
      class:focused={split && tab.id === app.activeId}
      class:excluded={app.broadcast && tab.excluded}
      style:order={idx}
      role="presentation"
      onpointerdown={() => split && app.activate(tab.id)}
    >
      {#if split}
        <div class="pane-head">
          <span class="dot {tab.status}"></span>
          <span class="title">{tabName(tab)}</span>
          <span class="host">{tab.session ? sessionAddr(tab.session, false) : ''}</span>
          {#if tab.activity}<ActivityMark activity={tab.activity} long />{/if}
          {#if app.broadcast && (tab.kind === 'ssh' || tab.kind === 'local')}
            <button
              class="icon-btn"
              class:bc-on={!tab.excluded}
              title={tab.excluded ? t('term.include') : t('term.exclude')}
              onpointerdown={(e) => e.stopPropagation()}
              onclick={() => app.toggleExcluded(tab)}
            >
              <i class="ti {tab.excluded ? 'ti-broadcast-off' : 'ti-broadcast'}"></i>
            </button>
          {/if}
          <!-- 누른 칸으로 옮겨 가지 않게: 옮겨 갔다가 닫히면 치던 칸이 아니라 닫은 칸의 옆 칸이 이어서 친 글자를 받는다. 포커스도 치던 칸에 남긴다 -->
          <button
            class="icon-btn"
            title={t('menu.close')}
            onpointerdown={(e) => e.stopPropagation()}
            onmousedown={(e) => e.preventDefault()}
            onclick={() => app.closeTab(tab.id)}><i class="ti ti-x"></i></button
          >
        </div>
      {/if}
      <div class="pane-body">
        {#if tab.kind === 'ssh' || tab.kind === 'local' || tab.kind === 'ai'}
          <TerminalPane {tab} visible={idx !== -1} />
        {:else if tab.kind === 'sftp' || tab.kind === 'ftp' || tab.kind === 's3'}
          {#await SftpPane() then m}<m.default {tab} visible={idx !== -1} />{/await}
        {:else if tab.kind === 'vnc'}
          {#await VncPane() then m}<m.default {tab} visible={idx !== -1} />{/await}
        {:else if tab.kind === 'rdp'}
          {#await RdpPane() then m}<m.default {tab} visible={idx !== -1} />{/await}
        {/if}
      </div>
    </div>
  {/each}

  {#if app.tabs.length === 0}
    <Welcome />
  {/if}

  <Toasts />
</div>

<style>
  .workspace {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: grid;
    position: relative;
    background: var(--bg-term);
  }
  .workspace.split {
    gap: 1px;
    background: var(--border);
  }
  .slot {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--bg-term);
    position: relative;
  }
  .slot.hidden {
    display: none;
  }
  .split .slot.focused {
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .slot.excluded .pane-body {
    opacity: 0.55;
  }
  .pane-head {
    display: flex;
    align-items: center;
    gap: 7px;
    height: 28px;
    padding: 0 4px 0 10px;
    background: var(--bg-app);
    border-bottom: 1px solid var(--border);
    color: var(--text-dim);
    font-size: 12px;
    flex: none;
  }
  .focused .pane-head {
    color: var(--text-strong);
  }
  .pane-head .title {
    font-weight: 500;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pane-head .host {
    flex: 1; /* 이름이 다 보이고 남는 자리만 쓴다 */
    color: var(--text-mute);
    font-family: var(--font-mono);
    font-size: 11px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pane-head .icon-btn {
    flex: none;
  }
  .bc-on {
    color: var(--accent);
  }
  .pane-body {
    flex: 1;
    min-height: 0;
    position: relative;
    display: flex;
  }
</style>
