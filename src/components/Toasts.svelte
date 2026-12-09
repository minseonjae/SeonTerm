<script lang="ts">
  import { app } from '../lib/state.svelte';

  const icons = { info: 'ti-info-circle', success: 'ti-circle-check', error: 'ti-alert-circle' };
</script>

<div class="toasts" aria-live="polite">
  {#each app.toasts as toast (toast.id)}
    <div class="toast {toast.kind}">
      <i class="ti {icons[toast.kind]}"></i>
      <span>{toast.text}</span>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    right: 16px;
    bottom: 40px;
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
