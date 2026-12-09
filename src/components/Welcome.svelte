<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';

  const recent = $derived(app.sessions.slice(0, 8));
</script>

<div class="welcome">
  <div class="logo"><i class="ti ti-terminal-2"></i></div>
  <h1>SeonTerm</h1>
  <p class="sub">{t('welcome.sub')}</p>
  <div class="actions">
    <button class="btn primary" onclick={() => (app.dialog = { mode: 'quick', type: 'SSH' })}>
      <i class="ti ti-plus"></i>{t('welcome.new')}
    </button>
    <button class="btn" onclick={() => app.openLocal()}><i class="ti ti-prompt"></i>{t('welcome.local')}</button>
  </div>

  {#if recent.length}
    <div class="recent">
      <h2>{t('welcome.recent')}</h2>
      <div class="grid">
        {#each recent as s (s.id)}
          <button class="card" onclick={() => app.openSession(s)}>
            <span class="kind-tag k-{s.session_type.toLowerCase()}">{s.session_type}</span>
            <span class="name">{s.name || s.host}</span>
            <span class="host">{s.host}</span>
          </button>
        {/each}
      </div>
    </div>
  {/if}

  <p class="keys">{t('welcome.keys')}</p>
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
