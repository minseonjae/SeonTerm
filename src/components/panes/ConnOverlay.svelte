<script lang="ts">
  import { t } from '../../lib/i18n';
  import type { Tab } from '../../lib/types';

  /** closed: 접속된 뒤 끊긴 까닭. 마지막 화면이 비치게 그 위에 보여 준다 (RDP·VNC) */
  let { tab, closed = null, onretry }: { tab: Tab; closed?: string | null; onretry: () => void } = $props();
</script>

{#if tab.status === 'connecting'}
  <div class="overlay">
    <div class="spinner"></div>
    <span>{t('conn.connecting', { host: tab.session?.host ?? tab.title })}</span>
  </div>
{:else if tab.status === 'error'}
  <div class="overlay">
    <i class="ti ti-plug-connected-x err"></i>
    <strong>{t('conn.failed')}</strong>
    {#if tab.error}<code>{tab.error}</code>{/if}
    <button class="btn" onclick={onretry}><i class="ti ti-refresh"></i>{t('conn.retry')}</button>
  </div>
{:else if closed}
  <div class="closed">
    <span>{closed}</span>
    <button class="btn" onclick={onretry}><i class="ti ti-refresh"></i>{t('conn.retry')}</button>
  </div>
{/if}

<style>
  .overlay {
    position: absolute;
    inset: 0;
    z-index: 5;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    background: var(--bg-term);
    color: var(--text-dim);
    padding: 24px;
    text-align: center;
  }
  .closed {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    background: rgba(0, 0, 0, 0.75);
    color: var(--text-strong);
    z-index: 4;
  }
  .err {
    font-size: 36px;
    color: var(--danger);
  }
  strong {
    color: var(--text-strong);
    font-weight: 500;
  }
  code {
    max-width: 560px;
    font-family: var(--font-mono);
    font-size: 12px;
    color: var(--danger);
    background: var(--danger-soft);
    padding: 8px 12px;
    border-radius: var(--radius);
    user-select: text;
    word-break: break-word;
  }
</style>
