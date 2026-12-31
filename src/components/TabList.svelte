<script lang="ts">
  // 전체 탭 목록 (탭이 많을 때 검색해서 바로 이동)
  import { untrack } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';
  import { folded, lookOf, sessionAddr, tabName, type Tab } from '../lib/types';
  import ActivityMark from './ActivityMark.svelte';

  let { x, y, onclose }: { x: number; y: number; onclose: () => void } = $props();

  let query = $state('');
  let cursor = $state(0);
  let el: HTMLDivElement;
  let listEl = $state<HTMLDivElement>();

  const filtered = $derived.by(() => {
    const q = folded(query.trim());
    if (!q) return app.tabs;
    return app.tabs.filter((tab) =>
      [tab.name, tab.title, tab.session?.host, tab.session?.username, lookOf(tab.kind, tab.session).tag].some((v) => v && folded(v).includes(q)),
    );
  });

  // 검색어가 바뀌면 첫 항목, 처음 열 때는 지금 탭에 커서. 탭이 닫힐 때는 있던 자리에 둔다 (여러 개를 이어서 닫을 수 있게)
  $effect(() => {
    const searching = !!query;
    untrack(() => (cursor = searching ? 0 : Math.max(0, filtered.findIndex((tab) => tab.id === app.activeId))));
  });
  $effect(() => {
    if (cursor >= filtered.length) cursor = Math.max(0, filtered.length - 1);
  });

  $effect(() => {
    void cursor;
    listEl?.querySelector('.item.cur')?.scrollIntoView({ block: 'nearest' });
  });

  function go(tab: Tab | undefined) {
    if (!tab) return;
    app.activate(tab.id);
    onclose();
  }

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return; // 한글 조합 중의 Enter는 글자 확정용
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      cursor = Math.min(filtered.length - 1, cursor + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      cursor = Math.max(0, cursor - 1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      go(filtered[cursor]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onclose();
    }
  }

  function onWindowDown(e: MouseEvent) {
    // 목록 여는 버튼은 버튼의 클릭이 열고 닫기를 맡는다 (여기서 닫으면 클릭이 다시 연다)
    if ((e.target as Element | null)?.closest?.('[data-tablist-toggle]')) return;
    if (el && !el.contains(e.target as Node)) onclose();
  }

  function focus(node: HTMLInputElement) {
    setTimeout(() => node.focus(), 10);
  }
  // 닫히면 보는 화면으로 돌려준다
  $effect(() => () => void setTimeout(() => app.returnFocus(null), 0));

  // 화면 오른쪽 밖으로 나가지 않게
  const left = $derived(Math.max(8, Math.min(x, window.innerWidth - 380)));
</script>

<svelte:window onmousedowncapture={onWindowDown} onblur={onclose} />

<!-- 입력칸 밖을 눌러도 포커스가 입력칸에 남게 한다 (빠지면 Esc·Enter가 뒤의 터미널로 간다) -->
<div
  class="tablist"
  bind:this={el}
  style:left="{left}px"
  style:top="{y}px"
  role="dialog"
  aria-label={t('tabs.all')}
  tabindex="-1"
  onmousedown={(e) => !(e.target instanceof HTMLInputElement) && e.preventDefault()}
>
  <div class="search">
    <i class="ti ti-search"></i>
    <input bind:value={query} placeholder={t('tabs.search')} spellcheck="false" use:focus onkeydown={onKey} />
    <span class="count">{filtered.length}/{app.tabs.length}</span>
  </div>
  <div class="list" bind:this={listEl} role="listbox">
    {#each filtered as tab, i (tab.id)}
      {@const look = lookOf(tab.kind, tab.session)}
      <div
        class="item"
        class:cur={i === cursor}
        class:active={tab.id === app.activeId}
        role="option"
        tabindex="-1"
        aria-selected={tab.id === app.activeId}
        onclick={() => go(tab)}
        onkeydown={(e) => {
          if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return;
          e.preventDefault();
          go(tab);
        }}
        onmousemove={() => (cursor = i)}
      >
        <span class="dot {tab.aiOff === 'later' ? '' : tab.status}"></span>
        <i class="ti {look.icon} kc-{look.tone}"></i>
        <span class="title">{tabName(tab)}</span>
        {#if tab.activity}<ActivityMark activity={tab.activity} long />
        {:else if tab.session}<span class="host">{sessionAddr(tab.session, false)}</span>{/if}
        <button
          class="close"
          aria-label={t('menu.close')}
          onclick={(e) => {
            e.stopPropagation();
            app.closeTab(tab.id);
          }}><i class="ti ti-x"></i></button
        >
      </div>
    {:else}
      <p class="empty">{t('sb.noMatch')}</p>
    {/each}
  </div>
</div>

<style>
  .tablist {
    position: fixed;
    z-index: 90;
    width: 370px;
    max-height: min(480px, 70vh);
    display: flex;
    flex-direction: column;
    background: var(--bg-bar);
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.4);
  }
  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border-bottom: 1px solid var(--border);
    color: var(--text-mute);
  }
  .search input {
    flex: 1;
    border: none;
    background: none;
    padding: 4px 0;
  }
  .count {
    font-size: 11px;
  }
  .list {
    overflow-y: auto;
    padding: 4px;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 6px 0 10px;
    border-radius: 5px;
    cursor: default;
    color: var(--text);
  }
  .item.cur {
    background: var(--accent-soft);
  }
  .item:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .item.active .title {
    font-weight: 600;
    color: var(--text-strong);
  }
  .item i {
    font-size: 15px;
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .host {
    max-width: 140px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-mute);
  }
  .close {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    border-radius: 4px;
    color: var(--text-mute);
    opacity: 0;
  }
  .item.cur .close {
    opacity: 1;
  }
  .close:hover {
    background: var(--bg-hover);
    color: var(--text-strong);
  }
  .empty {
    text-align: center;
    color: var(--text-mute);
    margin: 16px 0;
  }
</style>
