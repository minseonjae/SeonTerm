<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import HostKeyInfo from './HostKeyInfo.svelte';
  import Modal from './Modal.svelte';

  let { ask }: { ask: NonNullable<typeof app.ask> } = $props();
  let value = $state(ask.value);

  function finish(answer: string | null) {
    const resolve = ask.resolve;
    app.ask = null;
    resolve(answer);
  }

  /** 바뀐 서버 키는 취소에서 시작한다. 치던 중에 뜬 창을 Enter로 모르고 승인하지 않게 */
  function safeFirst(el: HTMLElement) {
    if (ask.key) setTimeout(() => el.focus(), 0);
  }

  function select(el: HTMLInputElement) {
    setTimeout(() => {
      el.focus();
      el.select();
    }, 30);
  }
</script>

<Modal title={ask.title ?? (ask.kind === 'prompt' ? ask.message : t('ok'))} width={ask.key ? 540 : ask.alt ? 440 : 400} icon={ask.key && 'ti-shield-exclamation kc-warn'} onclose={() => finish(null)}>
  {#if ask.kind === 'prompt'}
    <!-- Enter는 Modal이 확인 버튼을 누르는 것으로 처리한다 -->
    <input class="full" bind:value use:select spellcheck="false" />
  {:else if ask.key}
    <HostKeyInfo ask={ask.key} />
  {:else}
    <p>{ask.message}</p>
  {/if}

  {#snippet footer()}
    <button class="btn" use:safeFirst onclick={() => finish(null)}>{t(ask.key ? 'hostkey.keep' : 'dlg.cancel')}</button>
    {#if ask.alt}<button class="btn" onclick={() => finish('alt')}>{ask.alt}</button>{/if}
    <button class="btn" class:primary={!ask.danger} class:danger={ask.danger} onclick={() => finish(value)}>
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
