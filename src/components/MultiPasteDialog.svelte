<script lang="ts">
  // 동시 붙여넣기: 고른 터미널들에 같은 내용을 한 번에 보낸다
  import { onMount } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import Modal from './Modal.svelte';
  import * as api from '../lib/api';
  import { IS_MAC } from '../lib/shortcuts';
  import { tabName } from '../lib/types';

  const terms = app.terminalTabs.filter((x) => x.status === 'connected');
  let text = $state('');
  // 기본 대상: 동시 입력에 들어 있는 탭 (칸에서 뺐거나 분할 화면에서 뺀 탭은 체크 해제)
  let checked = $state<Record<string, boolean>>(Object.fromEntries(terms.map((x) => [x.id, app.inBroadcast(x)])));
  let pressEnter = $state(false);
  let error = $state('');

  const picked = $derived(terms.filter((x) => checked[x.id]).map((x) => x.id));
  const lines = $derived(text ? text.split(/\r?\n/).length : 0);

  onMount(async () => {
    if (!terms.length) return; // 보낼 터미널이 없으면 클립보드도 읽지 않는다
    try {
      const clip = await api.clipboardRead();
      text ||= clip; // 기다리는 사이 친 글을 덮지 않는다
    } catch {
      /* 클립보드 읽기 불가 → 직접 입력 */
    }
  });

  function setAll(v: boolean) {
    for (const x of terms) checked[x.id] = v;
  }

  function send() {
    if (!text) {
      error = t('mp.empty');
      return;
    }
    if (!picked.length) {
      error = t('mp.noTarget');
      return;
    }
    let body = text.replace(/\r?\n$/, '');
    if (pressEnter) body += '\n';
    app.pasteTo(picked, body);
    app.toast(t('mp.sent', { n: picked.length }), 'success');
    app.multiPasteOpen = false;
  }

  // 내용 칸에서 Enter는 줄바꿈, Ctrl(macOS는 Cmd)+Enter는 보내기
  function onTextKey(e: KeyboardEvent) {
    if (e.key !== 'Enter' || e.isComposing || e.shiftKey || e.altKey) return;
    if (IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) {
      e.preventDefault();
      send();
    }
  }
</script>

<Modal title={t('tb.multiPaste')} width={560} onclose={() => (app.multiPasteOpen = false)}>
  {#if terms.length === 0}
    <p class="hint">{t('mp.noTerminals')}</p>
  {:else}
    <label class="field">
      <span>{t('mp.content')} <small>({lines} {t('mp.lines')})</small></span>
      <textarea bind:value={text} rows="7" spellcheck="false" oninput={() => (error = '')} onkeydown={onTextKey}></textarea>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={pressEnter} />
      <span>{t('mp.enter')}</span>
    </label>
    <div class="targets">
      <div class="thead">
        <span>{t('mp.targets')} ({picked.length}/{terms.length})</span>
        <button class="link" onclick={() => setAll(true)}>{t('mp.all')}</button>
        <button class="link" onclick={() => setAll(false)}>{t('mp.none')}</button>
      </div>
      <div class="tlist">
        {#each terms as x (x.id)}
          <label class="check">
            <input type="checkbox" bind:checked={checked[x.id]} />
            <span class="dot {x.status}"></span>
            <span class="tname">{tabName(x)}</span>
            {#if x.session}<span class="host">{x.session.host}</span>{/if}
          </label>
        {/each}
      </div>
    </div>
    {#if error}<p class="error">{error}</p>{/if}
  {/if}

  {#snippet footer()}
    <button class="btn" onclick={() => (app.multiPasteOpen = false)}>{t('dlg.cancel')}</button>
    {#if terms.length}
      <button class="btn primary" onclick={send}><i class="ti ti-clipboard-list"></i>{t('mp.send', { n: picked.length })}</button>
    {/if}
  {/snippet}
</Modal>

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    margin-bottom: 10px;
  }
  .field span {
    font-size: 12px;
    color: var(--text-dim);
  }
  textarea {
    font-family: var(--font-mono);
    font-size: 12.5px;
    resize: vertical;
    min-height: 90px;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .targets {
    margin-top: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .thead {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--border);
    font-size: 12px;
    color: var(--text-dim);
  }
  .thead span {
    flex: 1;
  }
  .link {
    color: var(--accent);
    font-size: 12px;
  }
  .tlist {
    max-height: 180px;
    overflow-y: auto;
    padding: 6px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .tname {
    color: var(--text-strong);
  }
  .host {
    color: var(--text-mute);
    font-family: var(--font-mono);
    font-size: 11px;
  }
  .hint {
    color: var(--text-dim);
  }
  .error {
    color: var(--danger);
    margin: 8px 0 0;
  }
</style>
