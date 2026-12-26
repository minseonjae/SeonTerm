<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { shortcutLabel } from '../lib/shortcuts';
  import { kindOf, lookOf, type Session } from '../lib/types';

  // 최근 접속 8개, 기록이 없으면 저장된 세션 앞 8개
  const recentList = $derived.by(() => {
    const byId = new Map(app.sessions.map((s) => [s.id, s]));
    return app.recent.map((id) => byId.get(id)).filter((s): s is Session => !!s).slice(0, 8);
  });
  const recent = $derived(recentList.length ? recentList : app.sessions.slice(0, 8));
  const keys = $derived({
    new: shortcutLabel('newSession', app.settings.shortcuts),
    close: shortcutLabel('closeTab', app.settings.shortcuts),
    next: shortcutLabel('nextTab', app.settings.shortcuts),
  });
</script>

<div class="welcome">
  <div class="logo"><i class="ti ti-terminal-2"></i></div>
  <h1>SeonTerm</h1>
  <p class="sub">{t('welcome.sub')}</p>
  <div class="actions">
    <button class="btn primary" aria-haspopup="menu" onclick={(e) => app.dropMenu(e, 'welcome', app.newSessionItems('', 'quick'))}>
      <i class="ti ti-plus"></i>{t('welcome.new')}<i class="ti ti-chevron-down"></i>
    </button>
    <button class="btn" onclick={() => app.openLocal()}><i class="ti ti-prompt"></i>{t('welcome.local')}</button>
  </div>

  {#if recent.length}
    <div class="recent">
      <h2>{t(recentList.length ? 'welcome.recent' : 'welcome.saved')}</h2>
      <div class="grid">
        {#each recent as s (s.id)}
          {@const look = lookOf(kindOf(s.session_type), s)}
          <button class="card" onclick={() => app.openSession(s)}>
            <span class="kind-tag k-{look.tone}">{look.tag}</span>
            <span class="name">{s.name || s.host}</span>
            <span class="host">{s.session_type === 'AI' ? app.shortPath(s.host) : s.host}</span>
          </button>
        {/each}
      </div>
    </div>
  {/if}

  <p class="keys">{t('welcome.keys', keys)}</p>
</div>

<style>
  .welcome {
    grid-column: 1 / -1;
    grid-row: 1 / -1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 32px;
    gap: 6px;
    overflow: auto;
  }
  .logo {
    width: 64px;
    height: 64px;
    border-radius: 16px;
    background: var(--accent);
    display: flex;
    align-items: center;
    justify-content: center;
    color: #fff;
    font-size: 34px;
    margin-bottom: 8px;
  }
  h1 {
    margin: 0;
    font-size: 24px;
    font-weight: 600;
    color: var(--text-strong);
  }
  .sub {
    margin: 0 0 18px;
    color: var(--text-dim);
  }
  .actions {
    display: flex;
    gap: 8px;
  }
  .recent {
    margin-top: 32px;
    width: min(640px, 100%);
  }
  h2 {
    font-size: 12px;
    font-weight: 500;
    color: var(--text-mute);
    margin: 0 0 8px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: 8px;
  }
  .card {
    display: grid;
    grid-template-columns: auto 1fr;
    grid-template-rows: auto auto;
    column-gap: 8px;
    align-items: center;
    text-align: left;
    padding: 10px 12px;
    border-radius: var(--radius-lg);
    background: var(--bg-app);
    border: 1px solid var(--border);
  }
  .card:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .card:hover {
    border-color: var(--border-strong);
    background: var(--bg-bar);
  }
  .card .name {
    color: var(--text-strong);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .card .host {
    grid-column: 2;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-mute);
    font-family: var(--font-mono);
    font-size: 11px;
  }
  .keys {
    margin-top: 32px;
    color: var(--text-mute);
    font-size: 12px;
  }
</style>
