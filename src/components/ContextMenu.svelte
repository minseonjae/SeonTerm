<script lang="ts">
  import { app } from '../lib/state.svelte';

  let { menu }: { menu: NonNullable<typeof app.menu> } = $props();
  let el: HTMLDivElement;
  let x = $state(menu.x);
  let y = $state(menu.y);

  // 화면 밖으로 나가지 않게 위치 보정
  $effect(() => {
    const r = el.getBoundingClientRect();
    x = Math.min(menu.x, window.innerWidth - r.width - 6);
    y = Math.min(menu.y, window.innerHeight - r.height - 6);
  });

  function close() {
    app.menu = null;
  }

  function onWindowDown(e: MouseEvent) {
    if (el && !el.contains(e.target as Node)) close();
  }
</script>

<svelte:window onmousedowncapture={onWindowDown} onkeydown={(e) => e.key === 'Escape' && close()} onblur={close} onresize={close} />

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
    z-index: 100;
    min-width: 190px;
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
  .item:hover {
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
