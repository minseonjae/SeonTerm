<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import * as api from '../lib/api';

  const icons = { info: 'ti-info-circle', success: 'ti-circle-check', error: 'ti-alert-circle' };
</script>

<div class="toasts" aria-live="polite">
  {#each app.toasts as toast (toast.id)}
    <div class="toast {toast.kind}">
      <i class="ti {icons[toast.kind]}"></i>
      <span>{toast.text}</span>
      {#if toast.kind === 'error'}
        <!-- 오류는 내용을 복사하거나 직접 닫을 수 있다 -->
        <button class="icon-btn" title={t('menu.copy')} onclick={() => api.clipboardWrite(toast.text).catch(() => {})}><i class="ti ti-copy"></i></button>
        <button class="icon-btn" title={t('menu.close')} onclick={() => app.dismissToast(toast.id)}><i class="ti ti-x"></i></button>
      {/if}
    </div>
  {/each}
</div>

<style>
  .toasts {
    /* 터미널 영역의 오른쪽 아래 (오른쪽 탭 목록을 가리지 않게) */
    position: absolute;
    right: 16px;
    bottom: 14px;
    z-index: 120;
    display: flex;
    flex-direction: column;
    gap: 8px;
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 420px;
    padding: 9px 14px;
    background: var(--bg-bar);
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.4);
    color: var(--text-strong);
    animation: slide 0.16s ease-out;
    user-select: text;
    pointer-events: auto;
  }
  .toast i {
    font-size: 17px;
  }
  .toast span {
    word-break: break-word;
  }
  .toast .icon-btn {
    flex: none;
    width: 24px;
    height: 24px;
  }
  .toast .icon-btn i {
    font-size: 14px;
    color: var(--text-dim);
  }
  .success i {
    color: var(--ok);
  }
  .error i {
    color: var(--danger);
  }
  .info i {
    color: var(--accent);
  }
  @keyframes slide {
    from { opacity: 0; transform: translateY(8px); }
  }
</style>
