<script lang="ts">
  // IP 범위로 여러 세션을 한 번에 만든다 (예: 10.0.0.11 ~ 10.0.0.18 → CVM-01 ~ CVM-08)
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { DEFAULT_PORTS, DEFAULT_RDP, SESSION_TYPES, type Session, type SessionType } from '../lib/types';
  import Modal from './Modal.svelte';
  import * as api from '../lib/api';

  let { folder: initFolder = '' }: { folder?: string } = $props();

  let type = $state<SessionType>('SSH');
  // svelte-ignore state_referenced_locally
  let folder = $state(initFolder);
  let startIp = $state('');
  let endIp = $state('');
  let pattern = $state('{ip}');
  let startNo = $state(1);
  let port = $state(22);
  let username = $state('');
  let password = $state('');
  let tmux = $state(false);
  let error = $state('');
  let busy = $state(false);

  const MAX = 256;
  // S3는 IP 범위로 만들 대상이 아니므로(엔드포인트·키로 접속) 종류 목록에서 뺀다
  const BULK_TYPES = SESSION_TYPES.filter((tp) => tp.type !== 'S3');

  function parseIp(s: string): number[] | null {
    const parts = s.trim().split('.');
    if (parts.length !== 4 || !parts.every((x) => /^\d{1,3}$/.test(x))) return null;
    const p = parts.map(Number);
    return p.every((n) => n <= 255) ? p : null;
  }
  const toInt = (p: number[]) => ((p[0] << 24) >>> 0) + (p[1] << 16) + (p[2] << 8) + p[3];
  const toIp = (n: number) => [n >>> 24, (n >>> 16) & 255, (n >>> 8) & 255, n & 255].join('.');

  /** 만들어질 (이름, IP) 목록 */
  const preview = $derived.by(() => {
    const a = parseIp(startIp);
    if (!a) return { list: [] as { name: string; host: string }[], err: startIp ? t('bulk.badStart') : '' };
    const b = endIp.trim() ? parseIp(endIp) : a;
    if (!b) return { list: [], err: t('bulk.badEnd') };
    const from = toInt(a);
    const to = toInt(b);
    if (to < from) return { list: [], err: t('bulk.order') };
    if (to - from + 1 > MAX) return { list: [], err: t('bulk.tooMany', { n: MAX }) };
    const list = [];
    for (let n = from, i = 0; n <= to; n++, i++) {
      const ip = toIp(n);
      const no = Number(startNo) + i;
      const name = pattern
        .replaceAll('{ip}', ip)
        .replaceAll('{last}', String(n & 255))
        .replaceAll('{nn}', String(no).padStart(2, '0'))
        .replaceAll('{n}', String(no));
      list.push({ name: name.trim() || ip, host: ip });
    }
    return { list, err: '' };
  });


  function pickType(next: SessionType) {
    if (port === DEFAULT_PORTS[type]) port = DEFAULT_PORTS[next];
    type = next;
  }

  async function create() {
    if (!preview.list.length) {
      error = preview.err || t('bulk.badStart');
      return;
    }
    // 포트 칸을 비우면 기본 포트를 쓰고, 적은 값은 1~65535 정수여야 한다
    const blank = port == null || (port as unknown) === '';
    const p = Number(port);
    if (!blank && !(Number.isInteger(p) && p >= 1 && p <= 65535)) {
      error = t('dlg.badPort');
      return;
    }
    error = '';
    busy = true;
    try {
      // 파일은 한 번만 저장한다 (예전에는 세션마다 sessions.json 전체를 다시 씀)
      const list: Session[] = preview.list.map((x) => ({
          id: '',
          name: x.name,
          session_type: type,
          host: x.host,
          port: Number(port) || DEFAULT_PORTS[type],
          username: username.trim(),
          password,
          folder,
          order: 0,
          rdp: { ...DEFAULT_RDP },
          tmux: type === 'SSH' && tmux,
        }));
      await api.saveSessions(list);
      await app.reloadSessions();
      app.toast(t('bulk.done', { n: preview.list.length }), 'success');
      app.bulkOpen = null;
    } catch (e) {
      error = String(e);
      await app.reloadSessions();
    } finally {
      busy = false;
    }
  }
</script>

<Modal title={t('bulk.title')} width={560} onclose={() => (app.bulkOpen = null)}>
  <div class="form">
    <div class="types" role="radiogroup">
      {#each BULK_TYPES as tp}
        <button class="type" class:on={type === tp.type} role="radio" aria-checked={type === tp.type} onclick={() => pickType(tp.type)}>{tp.type}</button>
      {/each}
    </div>
    <div class="row">
      <label class="grow"><span>{t('bulk.start')}</span><input bind:value={startIp} placeholder="10.0.0.11" spellcheck="false" /></label>
      <label class="grow"><span>{t('bulk.end')}</span><input bind:value={endIp} placeholder="10.0.0.18" spellcheck="false" /></label>
      <label class="port"><span>{t('dlg.port')}</span><input type="number" bind:value={port} min="1" max="65535" /></label>
    </div>
    <div class="row">
      <label class="grow">
        <span>{t('bulk.pattern')}</span>
        <input bind:value={pattern} placeholder="CVM-{'{nn}'}" spellcheck="false" />
      </label>
      <label class="port"><span>{t('bulk.startNo')}</span><input type="number" bind:value={startNo} /></label>
    </div>
    <small>{t('bulk.patternHelp')}</small>
    <div class="row">
      <label class="grow"><span>{t('dlg.user')}</span><input bind:value={username} spellcheck="false" /></label>
      <label class="grow"><span>{t('dlg.password')}</span><input type="password" bind:value={password} autocomplete="off" /></label>
    </div>
    <div class="row">
      <label class="grow">
        <span>{t('dlg.folder')}</span>
        <select bind:value={folder}>
          <option value="">{t('sb.root')}</option>
          {#each app.folderOptions as f (f.id)}<option value={f.id}>{f.label}</option>{/each}
        </select>
      </label>
      {#if type === 'SSH'}
        <label class="check"><input type="checkbox" bind:checked={tmux} /><span>tmux</span></label>
      {/if}
    </div>

    <div class="preview">
      <div class="phead">{t('bulk.preview', { n: preview.list.length })}</div>
      {#if preview.err}
        <p class="error">{preview.err}</p>
      {:else}
        <div class="plist">
          {#each preview.list.slice(0, 50) as x}
            <div><span class="pname">{x.name}</span><span class="phost">{x.host}</span></div>
          {/each}
          {#if preview.list.length > 50}<div class="more">… +{preview.list.length - 50}</div>{/if}
        </div>
      {/if}
    </div>
    {#if error}<p class="error">{error}</p>{/if}
  </div>

  {#snippet footer()}
    <button class="btn" onclick={() => (app.bulkOpen = null)}>{t('dlg.cancel')}</button>
    <button class="btn primary" disabled={busy || !preview.list.length} onclick={create}>
      <i class="ti ti-list-check"></i>{t('bulk.create', { n: preview.list.length })}
    </button>
  {/snippet}
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .types {
    display: grid;
    grid-template-columns: repeat(5, 1fr);
    gap: 6px;
  }
  .type {
    padding: 7px 0;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--text-dim);
  }
  .type:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .type.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .row {
    display: flex;
    gap: 10px;
    align-items: flex-end;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  label > span {
    font-size: 12px;
    color: var(--text-dim);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .port {
    width: 90px;
  }
  .check {
    flex-direction: row;
    align-items: center;
    gap: 6px;
    padding-bottom: 8px;
  }
  small {
    color: var(--text-mute);
    font-size: 11.5px;
    margin-top: -4px;
  }
  .preview {
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .phead {
    padding: 6px 10px;
    font-size: 12px;
    color: var(--text-dim);
    border-bottom: 1px solid var(--border);
  }
  .plist {
    max-height: 150px;
    overflow-y: auto;
    padding: 6px 10px;
    font-size: 12px;
  }
  .plist div {
    display: flex;
    justify-content: space-between;
    padding: 2px 0;
  }
  .pname {
    color: var(--text-strong);
  }
  .phost,
  .more {
    color: var(--text-mute);
    font-family: var(--font-mono);
  }
  .error {
    color: var(--danger);
    margin: 6px 10px;
    font-size: 12.5px;
  }
  .btn:disabled {
    opacity: 0.5;
  }
</style>
