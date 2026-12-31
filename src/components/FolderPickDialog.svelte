<script lang="ts">
  // 세션·폴더를 옮길 폴더를 고르는 창 (폴더가 많아도 검색해서 고른다)
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { folded } from '../lib/types';
  import Modal from './Modal.svelte';

  let { pick }: { pick: NonNullable<typeof app.movePick> } = $props();

  let query = $state('');
  let cursor = $state(0);
  let listEl = $state<HTMLDivElement>();

  type Row = { id: string; label: string; path: string; depth: number };

  // 사이드바와 같은 순서로 펼친 폴더 트리 (맨 앞은 "폴더 없음")
  const rows = $derived.by(() => {
    const out: Row[] = [{ id: '', label: t('sb.root'), path: t('sb.root'), depth: 0 }];
    const walk = (pid: string, depth: number) => {
      for (const f of app.childFolders.get(pid) ?? []) {
        out.push({ id: f.id, label: f.name, path: app.folderPaths.get(f.id) ?? f.name, depth });
        walk(f.id, depth + 1);
      }
    };
    walk('', 0);
    return out;
  });

  const excluded = $derived(new Set(pick.exclude));

  // 검색 중에는 경로 전체를 보여 주고 들여쓰기를 없앤다
  const q = $derived(folded(query.trim()));
  const shown = $derived(rows.filter((r) => !excluded.has(r.id) && folded(r.path).includes(q)));

  // 방향키로 움직이면 고른 줄이 보이게 스크롤
  $effect(() => {
    void cursor;
    listEl?.querySelector('.cur')?.scrollIntoView({ block: 'nearest' });
  });

  const close = () => (app.movePick = null);

  function choose(r: Row) {
    if (r.id === pick.current) return;
    const move = pick.pick; // 창을 닫으면 pick도 없어진다
    close();
    move(r.id);
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      cursor = Math.min(cursor + 1, shown.length - 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      cursor = Math.max(cursor - 1, 0);
    } else if (e.key === 'Enter' && shown[cursor]) {
      e.preventDefault();
      if (!e.repeat) choose(shown[cursor]); // 메뉴에서 이 창을 연 Enter가 이어져 첫 폴더(맨 위)로 옮기지 않게
    }
  }
</script>

<Modal title={pick.title} width={420} onclose={close}>
  <div class="search">
    <i class="ti ti-search"></i>
    <input bind:value={query} placeholder={t('move.search')} spellcheck="false" oninput={() => (cursor = 0)} onkeydown={onKeydown} />
  </div>
  <!-- 목록을 눌러도 포커스가 검색칸에 남게 한다 (빠지면 ↑↓·Enter가 듣지 않는다) -->
  <div class="list" bind:this={listEl} role="listbox" tabindex="-1" onmousedown={(e) => e.preventDefault()}>
    {#each shown as r, i (r.id)}
      <button
        class="opt"
        class:cur={i === cursor}
        class:here={r.id === pick.current}
        style:padding-left="{10 + (q ? 0 : r.depth * 16)}px"
        role="option"
        aria-selected={i === cursor}
        onmousemove={() => (cursor = i)}
        onclick={() => choose(r)}
      >
        <i class="ti {r.id ? 'ti-folder' : 'ti-folder-off'}"></i>
        <span class="name">{q ? r.path : r.label}</span>
        {#if r.id === pick.current}<span class="tag">{t('move.current')}</span>{/if}
      </button>
    {:else}
      <p class="empty">{t('move.none')}</p>
    {/each}
  </div>
</Modal>

<style>
  .search {
    position: relative;
    margin-bottom: 8px;
  }
  .search i {
    position: absolute;
    left: 9px;
    top: 50%;
    transform: translateY(-50%);
    color: var(--text-mute);
  }
  .search input {
    width: 100%;
    padding-left: 30px;
  }
  .list {
    max-height: 340px;
    overflow-y: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 4px 0;
  }
  .opt {
    display: flex;
    align-items: center;
    gap: 7px;
    width: 100%;
    padding: 5px 10px;
    text-align: left;
    color: var(--text);
    border-radius: 0;
  }
  .opt:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .opt.cur {
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .opt.here {
    color: var(--text-mute);
    cursor: default;
  }
  .opt i {
    color: var(--text-dim);
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tag {
    font-size: 11px;
    color: var(--text-mute);
  }
  .empty {
    margin: 8px 10px;
    color: var(--text-mute);
    font-size: 12.5px;
  }
</style>
