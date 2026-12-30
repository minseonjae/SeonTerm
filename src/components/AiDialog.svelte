<script lang="ts">
  // AI 세션(Claude Code 등) 만들기·편집. 서버 세션과 겹치는 항목이 이름과 폴더뿐이라 창을 따로 둔다
  import { onDestroy } from 'svelte';
  import { open } from '@tauri-apps/plugin-dialog';
  import * as api from '../lib/api';
  import { t } from '../lib/i18n';
  import { app, type DialogState } from '../lib/state.svelte';
  import { AI_TOOLS, baseName } from '../lib/types';
  import Modal from './Modal.svelte';

  let { dlg }: { dlg: DialogState } = $props();

  // 대화상자가 열릴 때의 값으로 폼을 한 번만 채운다
  const init = dlg.mode === 'edit' ? dlg.session : null;
  const made = dlg.mode === 'new' ? dlg : null;

  let tool = $state(init?.tool || made?.tool || AI_TOOLS[0].id);
  let dir = $state(init?.host ?? '');
  let start = $state(init?.ai_start ?? '');
  let remote = $state(init?.ai_remote ?? false);
  let name = $state(init?.name ?? '');
  let folder = $state(init?.folder ?? made?.folder ?? '');
  let error = $state('');

  const info = $derived(AI_TOOLS.find((x) => x.id === tool));
  const toolName = $derived(info?.name ?? tool);

  async function browse() {
    const picked = await open({ directory: true, multiple: false, defaultPath: dir.trim() || undefined });
    if (typeof picked !== 'string') return;
    dir = picked;
    error = '';
  }

  /** 도구가 둘 이상이면 제목을 눌러 바꾼다 */
  function pickTool(e: MouseEvent) {
    app.dropMenu(
      e,
      'type',
      AI_TOOLS.map((x) => ({ label: x.name, icon: x.id === tool ? 'ti-check' : x.icon, tone: x.tone, action: () => void (tool = x.id) })),
    );
  }

  // 저장이 끝나기 전에 다시 눌러 같은 세션이 여러 개 생기지 않게 한다
  let saving = $state(false);
  // 네트워크 폴더는 확인이 늦을 수 있다. 기다리다 창을 닫았으면 저장하지도 켜지도 않는다 (치던 비밀번호가 뒤늦게 뜬 AI 탭에 들어간다)
  let closed = false;
  onDestroy(() => (closed = true));
  async function submit(run: boolean) {
    const host = dir.trim().replace(/^"(.*)"$/, '$1'); // Windows 탐색기의 [경로로 복사]는 큰따옴표로 감싸서 준다
    if (saving) return;
    if (!host) {
      error = t('ai.dirRequired');
      return;
    }
    saving = true;
    try {
      // 이름만 고칠 때는 폴더를 따지지 않는다 (다른 PC에서 가져와 폴더가 아직 없을 수 있다)
      if (run || host !== init?.host) await api.checkProjectDir(host);
      if (closed) return;
      const session = await app.saveSession({
        id: init?.id ?? '',
        name: name.trim() || baseName(host) || host,
        session_type: 'AI',
        host,
        port: 0,
        username: '',
        password: '',
        folder,
        order: init?.order ?? 0,
        favorite: init?.favorite ?? false,
        tool,
        ai_start: start,
        ai_remote: !!info?.remote && remote,
      });
      if (closed) return;
      app.dialog = null;
      if (run) void app.launch([session]);
    } catch (e) {
      error = String(e).startsWith('AI_NO_FOLDER') ? t('ai.noFolder', { path: host }) : String(e);
    } finally {
      saving = false;
    }
  }

  // Enter는 저장만 한다 (Modal의 기본 Enter(주 버튼 = 저장 후 켜기)보다 먼저 처리)
  function onKeydown(e: KeyboardEvent) {
    if (e.key !== 'Enter' || e.isComposing || e.defaultPrevented || (e.target as HTMLElement).closest('button')) return;
    e.preventDefault();
    if (!e.repeat) submit(false);
  }

  function focusFirst(el: HTMLInputElement) {
    setTimeout(() => el.focus(), 30);
  }
</script>

<Modal
  title={t(init ? 'dlg.editOf' : 'dlg.newOf', { type: toolName })}
  icon="{info?.icon ?? 'ti-sparkles'} kc-{info?.tone ?? 'ai'}"
  onpick={AI_TOOLS.length > 1 ? pickTool : undefined}
  width={480}
  onclose={() => (app.dialog = null)}
>
  <div class="form" role="presentation" onkeydown={onKeydown}>
    <label>
      <span>{t('ai.dir')}</span>
      <div class="inline">
        <input bind:value={dir} use:focusFirst placeholder={t('ai.dirHint')} spellcheck="false" class:invalid={!!error} oninput={() => (error = '')} />
        <button class="btn" type="button" onclick={browse}><i class="ti ti-folder-search"></i>{t('set.browse')}</button>
      </div>
    </label>
    <div class="group" role="radiogroup" aria-label={t('ai.start')}>
      <span>{t('ai.start')}</span>
      <div class="seg">
        {#each [['', 'ti-message-plus', 'ai.startNew'], ['pick', 'ti-history', 'ai.startPick']] as const as [v, icon, label]}
          <button type="button" class:on={start === v} role="radio" aria-checked={start === v} onclick={() => (start = v)}><i class="ti {icon}"></i>{t(label)}</button>
        {/each}
      </div>
    </div>
    {#if info?.remote}
      <label class="check">
        <input type="checkbox" bind:checked={remote} />
        <span>{t('ai.remote')}</span>
      </label>
      {#if remote}<small>{t('ai.remoteHelp')}</small>{/if}
    {/if}
    <div class="row">
      <label>
        <span>{t('dlg.name')}</span>
        <input bind:value={name} placeholder={baseName(dir) || t('ai.nameHint')} />
      </label>
      <label>
        <span>{t('ai.listFolder')}</span>
        <select bind:value={folder}>
          <option value="">{t('sb.root')}</option>
          {#each app.folderOptions as f (f.id)}
            <option value={f.id}>{f.label}</option>
          {/each}
        </select>
      </label>
    </div>
    {#if error}<p class="error">{error}</p>{/if}
  </div>

  {#snippet footer()}
    <button class="btn" onclick={() => (app.dialog = null)}>{t('dlg.cancel')}</button>
    <button class="btn" disabled={saving} onclick={() => submit(false)}>{t('dlg.save')}</button>
    <button class="btn primary" disabled={saving} onclick={() => submit(true)}><i class="ti ti-player-play"></i>{t('ai.saveRun')}</button>
  {/snippet}
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  label,
  .group {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  label > span,
  .group > span {
    font-size: 12px;
    color: var(--text-dim);
  }
  .inline {
    display: flex;
    gap: 6px;
  }
  .inline input {
    flex: 1;
    min-width: 0;
  }
  .inline .btn {
    height: auto;
  }
  .seg {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
  }
  .seg button {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    padding: 7px 0;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--text-dim);
  }
  .seg button.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .seg button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .check {
    flex-direction: row;
    align-items: center;
    gap: 8px;
  }
  .check span {
    color: var(--text);
    font-size: 13px;
  }
  small {
    margin-top: -6px;
    padding-left: 23px;
    color: var(--text-mute);
    font-size: 11.5px;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
  }
  .row input,
  .row select {
    min-width: 0;
    width: 100%;
  }
  .invalid {
    border-color: var(--danger) !important;
  }
  .error {
    margin: 0;
    color: var(--danger);
    font-size: 12.5px;
  }
</style>
