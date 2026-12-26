<script lang="ts" module>
  // 열린 대화상자 순서. Esc는 맨 위 창만 닫고, 대화상자가 열려 있으면 전역 단축키를 막는 데 쓴다
  const stack: symbol[] = [];
  export function modalOpen(): boolean {
    return stack.length > 0;
  }
  /** 접속이 끝난 화면(터미널·RDP·VNC)이 스스로 포커스를 가져가도 되는가.
   *  대화상자가 열려 있거나 사용자가 입력칸(검색창 등)에 치고 있으면 안 된다 (치던 글자가 원격으로 넘어감) */
  export function canTakeFocus(): boolean {
    if (modalOpen()) return false;
    const el = document.activeElement;
    return !el?.matches('input, textarea, select, [contenteditable]') || !!el.closest('.xterm');
  }
  /** 탭 이름을 고치는 중인가. 이때는 보는 탭이 바뀌어도 포커스를 가져가지 않는다 (치던 이름이 셸이나 비밀번호 칸에 들어간다) */
  export function namingTab(): boolean {
    return !!document.activeElement?.matches('[role="tab"] input');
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
  let dialog: HTMLDivElement;

  const FOCUSABLE = 'input:not([disabled]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), [tabindex]:not([tabindex="-1"])';

  onMount(() => {
    stack.push(me);
    // 창을 열기 전 포커스(터미널 등)를 기억했다가 닫을 때 돌려준다.
    // 창이 떠 있는 동안 키 입력이 뒤의 터미널로 들어가지 않게 포커스를 창 안으로 옮긴다
    const before = document.activeElement as HTMLElement | null;
    const timer = setTimeout(() => {
      if (dialog.contains(document.activeElement)) return;
      // 입력칸이 있으면 첫 입력칸, 없으면 확인 버튼(맨 오른쪽 버튼)
      const field = dialog.querySelector<HTMLElement>('.body :is(input:not([type=checkbox]):not([disabled]), select, textarea)');
      const buttons = dialog.querySelectorAll<HTMLElement>('footer button:not([disabled])');
      (field ?? buttons[buttons.length - 1] ?? dialog).focus();
    }, 0);
    return () => {
      clearTimeout(timer);
      const i = stack.indexOf(me);
      if (i >= 0) stack.splice(i, 1);
      // 다른 창이 이어서 뜨지 않았을 때만 포커스를 돌려준다
      if (!stack.length && before?.isConnected) setTimeout(() => before.focus(), 0);
    };
  });

  function onKeydown(e: KeyboardEvent) {
    if (stack[stack.length - 1] !== me) return;
    // 겹친 창(설정 위의 확인창 등)에서는 맨 위 창만 닫고, 한글 조합 중 Esc는 무시한다
    if (e.key === 'Escape' && !e.isComposing) {
      // 같은 Esc가 뒤의 터미널로 가서 탭이 닫히는 일이 없게 여기서 끝낸다
      e.preventDefault();
      e.stopPropagation();
      onclose();
      return;
    }
    // Tab은 창 안에서만 돈다
    if (e.key === 'Tab') {
      const items = [...dialog.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.offsetParent !== null);
      if (!items.length) return;
      const first = items[0];
      const last = items[items.length - 1];
      const inside = dialog.contains(document.activeElement);
      if (e.shiftKey && (document.activeElement === first || !inside)) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && (document.activeElement === last || !inside)) {
        e.preventDefault();
        first.focus();
      }
    }
  }

  // Enter로 주 버튼을 누르는 입력칸 종류 (글자를 넣는 한 줄 입력칸만. 체크박스·라디오 등은 제외해 실수로 실행되지 않게 한다)
  const ENTER_TYPES = new Set(['text', 'search', 'url', 'tel', 'email', 'password', 'number']);

  /**
   * 한 줄 입력칸·선택칸에서 Enter를 누르면 창의 주 버튼(맨 뒤의 사용 가능한 primary·danger 버튼)을 누른다.
   * 창 안쪽의 처리기가 먼저 돌도록 버블링 단계에서 받고, 안쪽에서 preventDefault 했으면 건드리지 않는다
   */
  function onEnter(e: KeyboardEvent) {
    if (e.key !== 'Enter' || e.isComposing || e.defaultPrevented) return;
    if (e.altKey || e.shiftKey || e.ctrlKey || e.metaKey) return;
    if (stack[stack.length - 1] !== me) return;
    const el = e.target as HTMLElement | null;
    if (!el) return;
    const ok =
      el instanceof HTMLSelectElement || (el instanceof HTMLInputElement && ENTER_TYPES.has(el.type));
    if (!ok) return; // textarea는 줄바꿈, 버튼·링크는 자기 자신이 눌린다
    const mains = [...dialog.querySelectorAll<HTMLButtonElement>('footer button:is(.primary, .danger):not([disabled])')];
    const main = mains[mains.length - 1];
    if (!main) return;
    e.preventDefault();
    main.click();
  }
</script>

<svelte:window onkeydowncapture={onKeydown} />

<div
  class="backdrop"
  role="presentation"
  onmousedown={(e) => (downOnBackdrop = e.target === e.currentTarget)}
  onclick={(e) => downOnBackdrop && e.target === e.currentTarget && onclose()}
>
  <div class="modal" role="dialog" aria-modal="true" aria-label={title} style:width="{width}px" tabindex="-1" bind:this={dialog} onkeydown={onEnter}>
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
    outline: none;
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
