<script lang="ts" module>
  /** 메뉴를 열기 전에 포커스가 있던 곳. 메뉴에서 고른 것이 다음 메뉴를 열면(폴더 → 세션 종류) 처음 것을 물려받는다 */
  let origin: HTMLElement | null = null;
</script>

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
  const at = document.activeElement as HTMLElement | null;
  if (!at?.closest('.menu')) origin = at;
  const before = origin;
  $effect(() => {
    el.querySelector<HTMLElement>('.item')?.focus();
    return () => app.returnFocus(before && !el.contains(before) ? before : null);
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
    else if (e.key === 'Enter' || e.key === ' ') {
      if (!e.repeat) (document.activeElement as HTMLElement)?.click(); // 메뉴를 연 Enter가 이어져 첫 항목까지 고르지 않게
    }
    else if (e.key === 'Tab') close();
    else handled = false;
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  }
</script>

<svelte:window onmousedowncapture={onWindowDown} onkeydowncapture={onKeydown} onblur={close} onresize={close} />

<!-- mousedown을 막아 제목이나 구분선을 눌러도 포커스가 항목에 남게 한다 (빠지면 Esc·Enter가 뒤의 터미널로 간다) -->
<div class="menu" bind:this={el} style:left="{x}px" style:top="{y}px" role="menu" tabindex="-1" onmousedown={(e) => e.preventDefault()}>
  {#each menu.items as item}
    {#if item.divider}
      <div class="divider"></div>
    {:else if item.head}
      <div class="head">{item.head}</div>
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
        <i class="ti {item.icon ?? 'ti-point'}{item.tone ? ` kc-${item.tone}` : ''}"></i>
        <span class="label">{item.label}</span>
        {#if item.sub}<span class="sub">{item.sub}</span>{/if}
      </button>
    {/if}
  {/each}
</div>

<style>
  .menu {
    position: fixed;
    z-index: 130; /* 알림(120)보다 위 */
    min-width: 190px;
    max-width: min(460px, 100vw - 12px);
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
  }
  .item i:not([class*='kc-']) {
    color: var(--text-dim);
  }
  .label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub {
    flex: none;
    margin-left: auto;
    padding-left: 20px;
    font-size: 11.5px;
    color: var(--text-mute);
    white-space: nowrap;
  }
  .head {
    padding: 6px 10px 4px;
    font-size: 11px;
    color: var(--text-mute);
  }
  .item:hover,
  .item:focus-visible {
    background: var(--accent-soft);
    color: var(--text-strong);
    outline: none; /* 바탕색으로 보인다 */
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
