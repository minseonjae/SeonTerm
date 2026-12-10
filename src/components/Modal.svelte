<script lang="ts" module>
  // 열린 대화상자 순서. Esc는 맨 위 창만 닫고, 대화상자가 열려 있으면 전역 단축키를 막는 데 쓴다
  const stack: symbol[] = [];
  export function modalOpen(): boolean {
    return stack.length > 0;
  }
</script>

<script lang="ts">
  import { onMount, type Snippet } from 'svelte';
  import { t } from '../lib/i18n';

  let {
    title,
    width = 460,
    onclose,
    children,
    footer,
  }: { title: string; width?: number; onclose: () => void; children: Snippet; footer?: Snippet } = $props();

  // 바깥을 눌렀다 뗐을 때만 닫기 (입력창에서 드래그하다 바깥에서 놓는 경우 방지)
  let downOnBackdrop = false;

  const me = Symbol();
  onMount(() => {
    stack.push(me);
    return () => {
      const i = stack.indexOf(me);
      if (i >= 0) stack.splice(i, 1);
    };
  });

  // 겹친 창(설정 위의 확인창 등)에서는 맨 위 창만 닫고, 한글 조합 중 Esc는 무시한다
  function onKeydown(e: KeyboardEvent) {
    if (e.key !== 'Escape' || e.isComposing || stack[stack.length - 1] !== me) return;
    onclose();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div
  class="backdrop"
  role="presentation"
  onmousedown={(e) => (downOnBackdrop = e.target === e.currentTarget)}
  onclick={(e) => downOnBackdrop && e.target === e.currentTarget && onclose()}
>
  <div class="modal" role="dialog" aria-modal="true" aria-label={title} style:width="{width}px">
    <header>
      <h3>{title}</h3>
      <button class="icon-btn" aria-label={t('a11y.close')} onclick={onclose}><i class="ti ti-x"></i></button>
    </header>
    <div class="body">{@render children()}</div>
    {#if footer}<footer>{@render footer()}</footer>{/if}
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 50;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    animation: fade 0.12s ease-out;
  }
  .modal {
    max-width: calc(100vw - 32px);
    max-height: calc(100vh - 48px);
    display: flex;
    flex-direction: column;
    background: var(--bg-app);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: 0 20px 60px rgba(0, 0, 0, 0.5);
    animation: pop 0.14s ease-out;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 14px 14px 10px 18px;
  }
  h3 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--text-strong);
  }
  .body {
    padding: 4px 18px 16px;
    overflow-y: auto;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 12px 18px;
    border-top: 1px solid var(--border);
  }
  @keyframes fade {
    from { opacity: 0; }
  }
  @keyframes pop {
    from { opacity: 0; transform: translateY(6px) scale(0.98); }
  }
</style>
