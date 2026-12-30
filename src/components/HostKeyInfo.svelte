<script lang="ts">
  // 서버의 신원 키가 바뀌었을 때 확인창에 보여 주는 것: 저장된 키와 지금 받은 키 (AskDialog 안에 그린다)
  import { t } from '../lib/i18n';
  import { app, type KeyAsk } from '../lib/state.svelte';

  let { ask }: { ask: KeyAsk } = $props();
  const SHOWN = 4;
  const rest = $derived(ask.old.length - SHOWN);
  const name = $derived(ask.name || ask.server);
</script>

<p>
  <b>{name}</b>{#if name !== ask.server}<span class="mono">{ask.server}</span>{/if}
  {t(ask.jump ? 'hostkey.jumpSent' : 'hostkey.sent')}
</p>
<dl>
  <dt>{t('hostkey.saved')}</dt>
  <dd>
    {#each ask.old.slice(0, SHOWN) as k (k.file + k.line)}
      <div class="mono">{k.fp}<small>{t('hostkey.place', { algo: k.algo, file: app.shortPath(k.file), line: k.line })}</small></div>
    {/each}
    {#if rest > 0}<small>{t('hostkey.more', { n: rest })}</small>{/if}
  </dd>
  <dt>{t('hostkey.now')}</dt>
  <dd class="new mono">{ask.fp}<small>{ask.algo}</small></dd>
</dl>
<p><b>{t('hostkey.ifYou')}</b> {t('hostkey.thenReplace')}<br />{t('hostkey.ifNot')}</p>
{#if ask.kept}<p class="note">{t('hostkey.kept', { n: ask.kept })}</p>{/if}
{#if ask.inTab}<p class="note">{t('hostkey.inTab')}</p>{/if}

<style>
  p {
    margin: 2px 0 12px;
    line-height: 1.6;
  }
  p:last-child {
    margin-bottom: 0;
  }
  b {
    font-weight: 600;
    color: var(--text-strong);
  }
  .mono {
    font-family: var(--font-mono);
    font-size: 12px;
  }
  p .mono {
    margin-left: 7px;
    color: var(--text-dim);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 10px 14px;
    margin: 0 0 14px;
    padding: 12px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-side);
  }
  dt {
    color: var(--text-dim);
  }
  dd {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 0;
    color: var(--text-strong);
    overflow-wrap: anywhere;
    user-select: text;
  }
  dd.new {
    gap: 0;
    color: var(--warn);
  }
  small {
    display: block;
    margin-top: 2px;
    font-family: var(--font-ui);
    font-size: 11.5px;
    color: var(--text-mute);
  }
  .note {
    color: var(--text-dim);
    font-size: 12.5px;
  }
</style>
