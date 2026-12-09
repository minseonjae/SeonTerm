<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  let { ask }: { ask: NonNullable<typeof app.ask> } = $props();
  let value = $state(ask.value);

  function finish(ok: boolean) {
    const resolve = ask.resolve;
    app.ask = null;
    resolve(ok ? value : null);
  }

  function select(el: HTMLInputElement) {
    setTimeout(() => {
      el.focus();
      el.select();
    }, 30);
  }
</script>

<Modal title={ask.kind === 'prompt' ? ask.message : t('ok')} width={400} onclose={() => finish(false)}>
  {#if ask.kind === 'prompt'}
    <input
      class="full"
      bind:value
      use:select
      spellcheck="false"
      onkeydown={(e) => e.key === 'Enter' && !e.isComposing && finish(true)}
    />
  {:else}
    <p>{ask.message}</p>
  {/if}

  {#snippet footer()}
    <button class="btn" onclick={() => finish(false)}>{t('dlg.cancel')}</button>
    <button class="btn" class:primary={!ask.danger} class:danger={ask.danger} onclick={() => finish(true)}>
      {ask.okLabel ?? (ask.danger ? t('menu.delete') : t('ok'))}
    </button>
  {/snippet}
</Modal>

<style>
  .full {
    width: 100%;
  }
  p {
    margin: 4px 0 0;
    color: var(--text);
    line-height: 1.6;
    white-space: pre-line;
    user-select: text;
  }
</style>
