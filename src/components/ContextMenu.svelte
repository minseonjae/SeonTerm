<script lang="ts">
  import { app } from '../lib/state.svelte';

  let { menu }: { menu: NonNullable<typeof app.menu> } = $props();
  let el: HTMLDivElement;
  let x = $state(menu.x);
  let y = $state(menu.y);

  // 화면 밖으로 나가지 않게 위치 보정
  $effect(() => {
    const r = el.getBoundingClientRect();
    x = Math.max(6, Math.min(menu.x, window.innerWidth - r.width - 6));
    y = Math.max(6, Math.min(menu.y, window.innerHeight - r.height - 6));
  });

  // 메뉴를 열기 전 포커스(터미널 등)를 기억했다가 닫을 때 돌려준다
  const before = document.activeElement as HTMLElement | null;
  $effect(() => {
    el.querySelector<HTMLElement>('.item')?.focus();
    return () => {
      if (before?.isConnected && !el.contains(before)) before.focus();
    };
  });

  function close() {
    app.menu = null;
  }

  function onWindowDown(e: MouseEvent) {
    if (el && !el.contains(e.target as Node)) close();
  }

  // 메뉴가 떠 있는 동안 키는 메뉴가 받는다 (뒤의 터미널로 Esc 등이 가지 않게)
  function onKeydown(e: KeyboardEvent) {
    const items = [...el.querySelectorAll<HTMLElement>('.item')];
    const i = items.indexOf(document.activeElement as HTMLElement);
    let handled = true;
    if (e.key === 'Escape') close();
    else if (e.key === 'ArrowDown') items[(i + 1) % items.length]?.focus();
    else if (e.key === 'ArrowUp') items[(i - 1 + items.length) % items.length]?.focus();
    else if (e.key === 'Home') items[0]?.focus();
    else if (e.key === 'End') items[items.length - 1]?.focus();
    else if (e.key === 'Enter' || e.key === ' ') (document.activeElement as HTMLElement)?.click();
    else if (e.key === 'Tab') close();
    else handled = false;
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  }
</script>

<svelte:window onmousedowncapture={onWindowDown} onkeydowncapture={onKeydown} onblur={close} onresize={close} />

<div class="menu" bind:this={el} style:left="{x}px" style:top="{y}px" role="menu">
  {#each menu.items as item}
    {#if item.divider}
      <div class="divider"></div>
    {:else}
      <button
        class="item"
        class:danger={item.danger}
        role="menuitem"
        onclick={() => {
          close();
          item.action?.();
        }}
      >
        <i class="ti {item.icon ?? 'ti-point'}"></i>
        <span>{item.label}</span>
      </button>
    {/if}
  {/each}
</div>

<style>
  .menu {
    position: fixed;
    z-index: 130; /* 알림(120)보다 위 */
    min-width: 190px;
    /* 항목이 많아 창보다 길면(탭 고르기 등) 메뉴 안에서 스크롤 */
    max-height: calc(100vh - 12px);
    overflow-y: auto;
    padding: 4px;
    background: var(--bg-bar);
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.45);
  }
  .item {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    height: 30px;
    padding: 0 10px;
    border-radius: 5px;
    text-align: left;
    color: var(--text);
  }
  .item i {
    font-size: 15px;
    color: var(--text-dim);
  }
  .item:hover,
  .item:focus-visible {
    background: var(--accent-soft);
    color: var(--text-strong);
  }
  .item.danger,
  .item.danger i {
    color: var(--danger);
  }
  .item.danger:hover {
    background: var(--danger-soft);
  }
  .divider {
    height: 1px;
    background: var(--border);
    margin: 4px 2px;
  }
</style>
