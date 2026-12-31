<script lang="ts">
  import { t } from '../../lib/i18n';
  import type { Tab } from '../../lib/types';

  /** closed: 접속된 뒤 끊긴 까닭 (RDP·VNC). RDP는 마지막 화면이 비치게 반투명으로 덮는다 (noVNC는 끊기면 화면을 지운다) */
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
  .overlay,
  .closed {
    position: absolute;
    inset: 0;
    z-index: 5;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
  }
  .overlay {
    background: var(--bg-term);
    color: var(--text-dim);
    padding: 24px;
    text-align: center;
  }
  .closed {
    background: rgba(0, 0, 0, 0.75);
    color: var(--text-strong);
  }
  /* 밝은 테마는 글자가 어두운 색이므로 덮는 색도 밝게 */
  :global(:root[data-theme='light']) .closed {
    background: rgba(255, 255, 255, 0.8);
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
