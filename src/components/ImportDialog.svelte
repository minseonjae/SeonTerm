<script lang="ts">
  // 다른 앱의 세션 가져오기: 어디에서 가져올지 고르고(1), 찾은 목록에서 고른다(2). 읽는 일은 Rust(import/)가 한다
  import { onDestroy } from 'svelte';
  import { open } from '@tauri-apps/plugin-dialog';
  import * as api from '../lib/api';
  import { t } from '../lib/i18n';
  import { IS_MAC } from '../lib/shortcuts';
  import { app } from '../lib/state.svelte';
  import { sessionAddr } from '../lib/types';
  import Modal from './Modal.svelte';

  type App = api.ImportSource['app'];
  const NAMES: Record<App, string> = { ssh: 'SSH', putty: 'PuTTY', kitty: 'KiTTY', moba: 'MobaXterm' };

  let found = $state<api.ImportSource[]>([]);
  let looking = $state(true);
  let busy = $state(false);
  let error = $state('');
  /** 목록을 보고 있는 출처. null이면 출처를 고르는 화면 */
  let view = $state.raw<{ app: App; place: string; sources: api.ImportSource[]; items: api.ImportItem[] } | null>(null);
  let on = $state<boolean[]>([]);
  /** 넣을 폴더: 'new'(앱 이름으로 새로), ''(맨 위), 폴더 id */
  let into = $state('new');

  let closed = false;
  onDestroy(() => (closed = true));
  const close = () => (app.importOpen = false);

  api
    .importFind()
    .then((s) => !closed && (found = s))
    .catch((e) => !closed && (error = String(e)))
    .finally(() => (looking = false));

  const cards = $derived.by(() => {
    const list: { app: App | 'seonterm'; icon: string; name: string; sub: string }[] = [
      { app: 'ssh', icon: 'ti-file-code', name: t('imp.ssh'), sub: '~/.ssh/config' },
      { app: 'putty', icon: 'ti-device-desktop-code', name: 'PuTTY', sub: t(IS_MAC ? 'imp.puttyFile' : 'imp.puttyWin') },
      { app: 'moba', icon: 'ti-apps', name: 'MobaXterm', sub: t('imp.mobaFile') },
      { app: 'seonterm', icon: 'ti-terminal-2', name: 'SeonTerm', sub: t('imp.ownFile') },
    ];
    if (found.some((s) => s.app === 'kitty')) list.splice(2, 0, { app: 'kitty', icon: 'ti-device-desktop-code', name: 'KiTTY', sub: '' });
    return list.map((c) => ({ ...c, source: found.find((s) => s.app === c.app) }));
  });

  function show(sources: api.ImportSource[]) {
    const full = sources.filter((s) => s.items.length);
    const items = full.flatMap((s) => s.items);
    view = { app: full[0].app, place: full[0].place, sources: full, items };
    on = items.map((i) => i.checked);
    into = 'new';
    error = '';
  }

  async function pick() {
    if (busy) return;
    busy = true;
    try {
      // 확장자로 거르지 않는다: SSH 설정 파일에는 확장자가 없다
      const path = await open({ multiple: false });
      if (typeof path !== 'string' || closed) return;
      const read = await api.importRead(path);
      if (!closed) show(read);
    } catch (e) {
      error = String(e) === 'IMPORT_UNKNOWN' ? t('imp.unknown') : String(e);
    } finally {
      busy = false;
    }
  }

  async function choose(c: (typeof cards)[number]) {
    if (busy) return;
    if (c.source) return show([c.source]);
    if (c.app !== 'seonterm') return pick();
    if (await app.importSessions()) close();
  }

  // ── 목록 ──
  type Row = { folder: string; depth: number; items: number[] } | { item: number; depth: number };
  /** 폴더마다 묶어서 (파일에 나온 차례대로). items: 그 폴더와 하위 폴더에 든 고를 수 있는 것 */
  const rows = $derived.by(() => {
    const out: Row[] = [];
    if (!view) return out;
    interface Node {
      dirs: Map<string, Node>;
      items: number[];
    }
    const make = (): Node => ({ dirs: new Map(), items: [] });
    const root = make();
    view.items.forEach((x, i) => {
      let at = root;
      for (const name of x.folder) {
        if (!at.dirs.has(name)) at.dirs.set(name, make());
        at = at.dirs.get(name)!;
      }
      at.items.push(i);
    });
    const all = (n: Node): number[] => [...n.items, ...[...n.dirs.values()].flatMap(all)];
    const walk = (n: Node, depth: number) => {
      for (const [folder, child] of n.dirs) {
        out.push({ folder, depth, items: all(child).filter(can) });
        walk(child, depth + 1);
      }
      for (const item of n.items) out.push({ item, depth });
    };
    walk(root, 0);
    return out;
  });
  const can = (i: number) => !view!.items[i].blocked && !view!.items[i].have;
  const able = $derived(view ? view.items.map((_, i) => i).filter(can) : []);
  const count = $derived(able.filter((i) => on[i]).length);
  const secrets = $derived(view?.sources.reduce((n, s) => n + s.secrets, 0) ?? 0);
  const missing = $derived(view?.sources.flatMap((s) => s.missing) ?? []);
  const badLines = $derived(view?.sources.reduce((n, s) => n + s.bad_lines, 0) ?? 0);
  const some = (list: number[]) => list.some((i) => on[i]);
  const every = (list: number[]) => list.length > 0 && list.every((i) => on[i]);
  function set(list: number[], v: boolean) {
    for (const i of list) on[i] = v;
  }

  const say = (prefix: 'imp.n' | 'imp.b', [code, v]: [string, string]) => t(`${prefix}_${code}` as Parameters<typeof t>[0], { v });

  async function add() {
    if (!view || !count || busy) return;
    busy = true;
    error = '';
    try {
      const items = able.filter((i) => on[i]).map((i) => ({ session: { ...view!.items[i].session, name: view!.items[i].session.name.normalize('NFC') }, folder: view!.items[i].folder.map((f) => f.normalize('NFC')) }));
      const r = await api.importAdd(items, into === 'new' ? '' : into, into === 'new' ? NAMES[view.app] : '');
      await app.reloadSessions();
      app.toast(t('xfer.imported', { n: r.added, f: r.folders_added }) + (r.skipped ? ` (${t('xfer.skipped', { n: r.skipped })})` : ''), 'success');
      close();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if !view}
  <Modal title={t('imp.title')} icon="ti-file-import" width={540} onclose={close}>
    <p>{t('imp.choose')}</p>
    <div class="apps">
      {#each cards as c (c.app)}
        <button class:found={!!c.source} disabled={looking || busy} onclick={() => choose(c)}>
          <i class="ti {c.icon}"></i>
          <span class="t"><b>{c.name}</b><small>{c.source?.place ? app.shortPath(c.source.place) : c.source ? t('imp.registry') : c.sub}</small></span>
          <span class="s">
            {#if c.source}<i class="ti ti-circle-check"></i>{t('imp.found', { n: c.source.items.length })}{:else}{t('imp.pickFile')}{/if}
            <i class="ti ti-chevron-right"></i>
          </span>
        </button>
      {/each}
    </div>
    {#if error}<p class="error">{error}</p>{/if}
    <ul class="how">
      <li><b>PuTTY</b> {t('imp.howPutty')}</li>
      <li><b>MobaXterm</b> {t('imp.howMoba')}</li>
    </ul>
    {#snippet footer()}<button class="btn" onclick={close}>{t('dlg.cancel')}</button>{/snippet}
  </Modal>
{:else}
  <Modal title={t('imp.from', { app: view.app === 'ssh' ? t('imp.ssh') : NAMES[view.app] })} icon="ti-file-import" width={680} onclose={close}>
    <div class="top">
      <label><input type="checkbox" checked={every(able)} indeterminate={some(able) && !every(able)} disabled={!able.length} onchange={(e) => set(able, e.currentTarget.checked)} /><span>{t('imp.all')}</span></label>
      <span class="place" title={view.place}>{view.place ? app.shortPath(view.place) : ''}</span>
      <span class="cnt">{able.length ? t('imp.count', { n: count, all: view.items.length }) : t('imp.nothing')}</span>
    </div>
    <div class="list">
      {#each rows as r, i (i)}
        {#if 'folder' in r}
          <label class="row dir" class:off={!r.items.length} style:padding-left="{12 + r.depth * 22}px">
            <input type="checkbox" checked={every(r.items)} indeterminate={some(r.items) && !every(r.items)} disabled={!r.items.length} onchange={(e) => set(r.items, e.currentTarget.checked)} />
            <i class="ti ti-folder"></i><b>{r.folder}</b>
          </label>
        {:else}
          {@const x = view.items[r.item]}
          <label class="row" class:off={!can(r.item)} style:padding-left="{12 + r.depth * 22}px">
            <input type="checkbox" bind:checked={on[r.item]} disabled={!can(r.item)} />
            <span class="n" title={[x.session.name, ...x.aliases].join(', ')}>{x.session.name}</span>
            <span class="kind-tag k-{x.blocked ? 'none' : x.session.session_type.toLowerCase()}">{x.kind}</span>
            <span class="a" title={sessionAddr(x.session)}>{x.session.host ? sessionAddr(x.session, x.blocked === null) : ''}</span>
            <span class="note">{x.blocked ? say('imp.b', x.blocked) : x.have ? t('imp.have') : x.same ? t('imp.same', { name: x.same }) : x.session.jump_host ? t('imp.via', { jump: x.session.jump_host }) : ''}</span>
            {#if !x.blocked && x.notes.length}<small>{x.notes.map((n) => say('imp.n', n)).join(' · ')}</small>{/if}
          </label>
        {/if}
      {/each}
    </div>
    <label class="into">
      <span>{t('imp.into')}</span>
      <select bind:value={into}>
        <option value="new">{t('imp.newFolder', { name: NAMES[view.app] })}</option>
        <option value="">{t('sb.root')}</option>
        {#each app.folderOptions as f (f.id)}<option value={f.id}>{f.label}</option>{/each}
      </select>
    </label>
    <p class="pw"><i class="ti ti-lock"></i>{secrets ? t('imp.secrets', { n: secrets }) : t('imp.noPassword')}</p>
    {#if missing.length}<p class="pw"><i class="ti ti-alert-triangle"></i>{t('imp.missing', { files: missing.join(', ') })}</p>{/if}
    {#if badLines}<p class="pw"><i class="ti ti-alert-triangle"></i>{t('imp.badLines', { n: badLines })}</p>{/if}
    {#if error}<p class="error">{error}</p>{/if}
    {#snippet footer()}
      <button class="btn back" onclick={() => ((view = null), (error = ''))}><i class="ti ti-chevron-left"></i>{t('imp.back')}</button>
      <button class="btn" disabled={busy} onclick={pick}>{t('imp.other')}</button>
      <button class="btn" onclick={close}>{t('dlg.cancel')}</button>
      <button class="btn primary" disabled={!count || busy} onclick={add}>{t('imp.add', { n: count })}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  p {
    margin: 2px 0 12px;
    line-height: 1.6;
  }
  .apps {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .apps button {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 11px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    text-align: left;
    background: var(--bg-side);
  }
  .apps button:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  .apps button:disabled {
    opacity: 0.6;
  }
  .apps button > i {
    font-size: 22px;
    color: var(--text-dim);
  }
  .apps .found,
  .apps .found:hover:not(:disabled) {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .apps .found > i {
    color: var(--accent);
  }
  .t {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .t b {
    font-weight: 600;
    color: var(--text-strong);
  }
  .t small {
    font-size: 11.5px;
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }
  .s {
    flex: none;
    display: flex;
    align-items: center;
    gap: 5px;
    margin-left: auto;
    font-size: 12px;
    color: var(--text-dim);
  }
  .found .s {
    color: var(--ok);
  }
  .how {
    margin: 14px 0 0;
    padding: 0;
    list-style: none;
    font-size: 12px;
    line-height: 1.6;
    color: var(--text-dim);
  }
  .how b {
    font-weight: 600;
    color: var(--text);
  }
  .top {
    display: flex;
    align-items: center;
    gap: 14px;
    margin: 2px 0 8px;
  }
  .top label {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .place {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    text-align: center;
    font-size: 12px;
    color: var(--text-mute);
  }
  .cnt {
    flex: none;
    font-size: 12px;
    color: var(--text-dim);
  }
  .list {
    max-height: min(380px, 100vh - 380px);
    min-height: 90px;
    overflow-y: auto;
    padding: 4px 0;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--bg-side);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px 9px;
    min-height: 30px;
    padding: 3px 12px 3px 0;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row b {
    font-weight: 500;
    color: var(--text-strong);
  }
  .row > i {
    font-size: 15px;
    color: var(--warn);
  }
  .row input {
    flex: none;
  }
  .n,
  .a,
  .note {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .n {
    flex: none;
    width: 130px;
    color: var(--text-strong);
  }
  .kind-tag {
    min-width: 48px;
    text-align: center;
  }
  .k-none {
    color: var(--text-mute);
    background: var(--bg-active);
  }
  .a {
    flex: 1;
    min-width: 90px;
    font-family: var(--font-mono);
    font-size: 12px;
    color: var(--text-dim);
  }
  .note {
    max-width: 46%;
    font-size: 11.5px;
    color: var(--text-mute);
  }
  .row small {
    flex-basis: 100%;
    padding-left: 24px;
    font-size: 11.5px;
    line-height: 1.5;
    color: var(--warn);
  }
  .off .n,
  .off .kind-tag,
  .off b,
  .off i {
    opacity: 0.55;
  }
  .into {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 12px;
  }
  .into span {
    font-size: 12px;
    color: var(--text-dim);
  }
  .into select {
    flex: 1;
    min-width: 0;
  }
  .pw {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 10px 0 0;
    font-size: 12px;
    color: var(--text-dim);
  }
  .error {
    margin: 10px 0 0;
    font-size: 12.5px;
    color: var(--danger);
  }
  .back {
    margin-right: auto;
  }
</style>
