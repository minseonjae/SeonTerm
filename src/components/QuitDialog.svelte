<script lang="ts">
  // 앱을 끄기 전에 끊길 것을 보여 주고 묻는다. 묻는 때는 Rust의 quit.rs가 정한다
  import { onMount } from 'svelte';
  import * as api from '../lib/api';
  import { t } from '../lib/i18n';
  import { app } from '../lib/state.svelte';
  import { KIND_ICONS, tabName, type Tab, type TabKind } from '../lib/types';
  import Modal from './Modal.svelte';

  let never = $state(false);
  onMount(() => void api.quitSeen().catch(() => {}));

  interface Row {
    icon: string;
    tone: string;
    head: string;
    text: string;
  }
  const ORDER: TabKind[] = ['ssh', 'sftp', 'ftp', 's3', 'rdp', 'vnc', 'local', 'ai'];

  /** 끊길 것. 묻는 동안에도 전송이 끝나거나 탭이 끊기면 따라 바뀐다 */
  const rows = $derived.by(() => {
    const out: Row[] = [];
    const names = (tabs: Tab[]) => tabs.map(tabName).join(', ');
    const files = app.liveTabs.flatMap((x) => app.moving.get(x.id)?.() ?? []);
    for (const upload of [true, false]) {
      const list = files.filter((f) => f.upload === upload);
      if (!list.length) continue;
      const head = t(upload ? 'quit.uploads' : 'quit.downloads', { n: list.length });
      out.push({ icon: upload ? 'ti-upload' : 'ti-download', tone: 'warn', head, text: list.map((f) => `${f.label} · ${f.percent}%`).join(', ') });
    }
    const working = app.liveTabs.filter((x) => x.activity === 'working');
    if (working.length) out.push({ icon: 'ti-sparkles', tone: 'warn', head: t('quit.working', { n: working.length }), text: names(working) });
    // 도구가 끝나 셸만 남은 AI 탭은 로컬 터미널과 같다
    const kindOf = (x: Tab) => (x.kind === 'ai' && x.aiOff === 'over' ? 'local' : x.kind);
    for (const kind of ORDER) {
      const tabs = app.liveTabs.filter((x) => kindOf(x) === kind && !(kind === 'ai' && working.includes(x)));
      const name = kind === 'local' ? t('quit.local') : kind.toUpperCase();
      if (tabs.length) out.push({ icon: KIND_ICONS[kind], tone: `kc-${kind}`, head: t('quit.tabs', { kind: name, n: tabs.length }), text: names(tabs) });
    }
    return out;
  });

  /** Codex는 화면이 닫혀도 뒤의 서버가 하던 일을 끝까지 한다 (Claude Code는 멈춘다) */
  const codex = $derived(app.liveTabs.some((x) => x.session?.tool === 'codex' && x.aiOff !== 'over'));

  /** 치던 중에 Enter가 눌려도 꺼지지 않게 [취소]에서 시작한다 */
  function focusFirst(el: HTMLElement) {
    setTimeout(() => el.focus(), 0);
  }
</script>

<Modal title={t('quit.title')} width={430} onclose={() => app.cancelQuit()}>
  {#if rows.length}
    <p>{t('quit.body')}{#if app.settings.restore_tabs}<br />{t('quit.restore')}{/if}{#if codex}<br />{t('quit.codex')}{/if}</p>
    <ul>
      {#each rows as r (r.icon + r.head)}
        <li class={r.tone}><i class="ti {r.icon}"></i><b>{r.head}</b><span title={r.text}>{r.text}</span></li>
      {/each}
    </ul>
  {:else}
    <p>{t('quit.none')}</p>
  {/if}
  <!-- 키로 끌 때는 늘 묻는다 (실수로 눌리기 쉽다) -->
  {#if !app.quitAsk?.key}
    <label><input type="checkbox" bind:checked={never} /><span>{t('quit.never')}</span></label>
  {/if}

  {#snippet footer()}
    <button class="btn" use:focusFirst onclick={() => app.cancelQuit()}>{t('dlg.cancel')}</button>
    <button class="btn danger" onclick={() => app.quitApp(never)}>{t('quit.ok')}</button>
  {/snippet}
</Modal>

<style>
  p {
    margin: 2px 0 12px;
    line-height: 1.6;
  }
  ul {
    max-height: 50vh;
    overflow-y: auto;
    margin: 0;
    padding: 4px 0;
    list-style: none;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-side);
  }
  li {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 6px 12px;
  }
  li i {
    font-size: 16px;
  }
  li b {
    flex: none;
    font-weight: 500;
    color: var(--text-strong);
  }
  li span {
    min-width: 0;
    margin-left: auto;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-dim);
  }
  .warn i,
  .warn b {
    color: var(--warn);
  }
  label {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 14px;
    color: var(--text-dim);
  }
</style>
