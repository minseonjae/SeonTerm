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
  /** 창 안에서 누른 Enter로 run을 한다 (단추 위에서는 그 단추가 눌린다). 창 안쪽을 감싼 요소에 달아 아래의 onEnter(주 버튼 누르기)보다 먼저 받는다 */
  export const enterRuns = (run: () => void) => (e: KeyboardEvent) => {
    if (e.key !== 'Enter' || e.isComposing || e.defaultPrevented || (e.target as HTMLElement).closest('button')) return;
    e.preventDefault();
    if (!e.repeat) run();
  };
</script>

<script lang="ts">
  import { onMount, type Snippet } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { t } from '../lib/i18n';

  let {
    title,
    icon,
    onpick,
    width = 460,
    safe = false,
    onclose,
    children,
    footer,
  }: {
    title: string;
    /** 제목 앞 아이콘의 클래스 ("ti-terminal-2 kc-ssh") */
    icon?: string;
    /** 있으면 제목이 드롭다운 단추가 된다 */
    onpick?: (e: MouseEvent) => void;
    width?: number;
    /** 입력칸이 없을 때 맨 앞 단추(취소)에서 시작한다. 치던 중에 뜬 창을 Enter로 모르고 승인하지 않게 */
    safe?: boolean;
    onclose: () => void;
    children: Snippet;
    footer?: Snippet;
  } = $props();

  // 바깥을 눌렀다 뗐을 때만 닫기 (입력창에서 드래그하다 바깥에서 놓는 경우 방지).
  // 창 안에서 연 드롭다운을 닫으려고 바깥을 누른 것이면 창은 그대로 둔다 (적던 내용이 사라지지 않게). mousedown 때는 이미 닫혀 있어 pointerdown에 본다
  let downOnBackdrop = false;
  let menuOpen = false;

  const me = Symbol();
  let dialog: HTMLDivElement;

  const FOCUSABLE = 'input:not([disabled]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), [tabindex]:not([tabindex="-1"])';

  onMount(() => {
    stack.push(me);
    // 창을 열기 전 포커스(터미널 등)를 기억했다가 닫을 때 돌려준다.
    // 창이 떠 있는 동안 키 입력이 뒤의 터미널로 들어가지 않게 포커스를 창 안으로 옮긴다
    const before = document.activeElement as HTMLElement | null;
    const viewed = app.activeId;
    const tick = app.focusTick;
    const timer = setTimeout(() => {
      if (dialog.contains(document.activeElement)) return;
      // 입력칸이 있으면 첫 입력칸, 없으면 확인 버튼(맨 오른쪽 버튼. safe면 맨 왼쪽)
      const field = dialog.querySelector<HTMLElement>('.body :is(input:not([type=checkbox]):not([disabled]), select, textarea)');
      const buttons = dialog.querySelectorAll<HTMLElement>('footer button:not([disabled])');
      (field ?? buttons[safe ? 0 : buttons.length - 1] ?? dialog).focus();
    }, 0);
    return () => {
      clearTimeout(timer);
      stack.splice(stack.indexOf(me), 1);
      setTimeout(() => {
        if (stack.length) {
          // 아래에 창이 남아 있으면 그 창에서 치던 칸으로 (그 위에 스스로 뜬 확인창에 답한 뒤)
          if (before?.closest('.modal')) before.focus();
          return;
        }
        // 이 창에서 새 탭을 열었으면 앞의 곳으로 돌려주지 않는다: 이어서 친 ID나 비밀번호가 새 탭 대신 앞의 터미널이나 검색창에 들어간다
        // 보던 탭으로 가기로 답했을 때([열린 탭으로 가기])도 같다: 터미널이 가져간 포커스를 목록으로 되돌리면 이어서 누른 Enter가 창을 또 띄운다
        app.returnFocus(app.activeId === viewed && app.focusTick === tick ? before : null);
      }, 0);
    };
  });

  function onKeydown(e: KeyboardEvent) {
    if (stack[stack.length - 1] !== me || app.menu) return; // 드롭다운이 떠 있으면 키는 드롭다운의 것이다
    // 겹친 창(설정 위의 확인창 등)에서는 맨 위 창만 닫고, 한글 조합 중 Esc는 무시한다
    if (e.key === 'Escape' && !e.isComposing) {
      if ((e.target as HTMLElement)?.dataset?.shortcutInput) return; // 단축키를 받는 칸의 Esc는 그 칸을 그만두는 것이다
      // 같은 Esc가 뒤의 터미널로 가서 탭이 닫히는 일이 없게 여기서 끝낸다. 누르고 있는 Esc는 창 하나만 닫는다
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) onclose();
      return;
    }
    // 누르고 있는 Enter·Space는 단추를 누르지 않는다: 위의 창에 답한 키가 이어져 아래 창이나 다음에 뜬 확인창(서버 신원 확인 등)까지 승인하지 않게
    if (e.repeat && (e.key === 'Enter' || e.key === ' ') && (e.target as HTMLElement)?.closest?.('button')) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    // Tab은 창 안에서만 돈다. macOS의 WebKit은 '키보드 탐색'이 꺼져 있으면(기본값) 단추를 건너뛰고 창 뒤의 터미널로 나가서,
    // 이어서 친 글자가 셸에 들어간다. 그래서 옮기는 것까지 여기서 한다
    if (e.key === 'Tab' && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      const items = [...dialog.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => el.offsetParent !== null && el.tabIndex >= 0);
      if (!items.length) return;
      const at = items.indexOf(document.activeElement as HTMLElement);
      const step = e.shiftKey ? -1 : 1;
      const next = items[at < 0 ? (e.shiftKey ? items.length - 1 : 0) : (at + step + items.length) % items.length];
      next.focus();
      if (next instanceof HTMLInputElement) next.select(); // 브라우저의 Tab처럼 적힌 글을 고른 채로 둔다
    }
  }

  // Enter로 주 버튼을 누르는 입력칸 종류 (글자를 넣는 한 줄 입력칸만. 체크박스·라디오 등은 제외해 실수로 실행되지 않게 한다)
  const ENTER_TYPES = new Set(['text', 'search', 'url', 'tel', 'email', 'password', 'number']);

  /**
   * 한 줄 입력칸·선택칸에서 Enter를 누르면 창의 주 버튼(맨 뒤의 사용 가능한 primary·danger 버튼)을 누른다.
   * 창 안쪽의 처리기가 먼저 돌도록 버블링 단계에서 받고, 안쪽에서 preventDefault 했으면 건드리지 않는다
   */
  function onEnter(e: KeyboardEvent) {
    // 누르고 있는 Enter는 받지 않는다 (위에 뜬 확인창에 답한 Enter가 이어져 이 창까지 저장되지 않게)
    if (e.key !== 'Enter' || e.repeat || e.isComposing || e.defaultPrevented) return;
    if (e.altKey || e.shiftKey || e.ctrlKey || e.metaKey) return;
    if (stack[stack.length - 1] !== me) return;
    const el = e.target;
    if (!(el instanceof HTMLSelectElement || (el instanceof HTMLInputElement && ENTER_TYPES.has(el.type)))) return; // textarea는 줄바꿈, 버튼·링크는 자기 자신이 눌린다
    const main = [...dialog.querySelectorAll<HTMLButtonElement>('footer button:is(.primary, .danger):not([disabled])')].pop();
    if (!main) return;
    e.preventDefault();
    main.click();
  }
</script>

<svelte:window onkeydowncapture={onKeydown} />

<div
  class="backdrop"
  role="presentation"
  onpointerdown={() => (menuOpen = !!app.menu)}
  onmousedown={(e) => {
    // 더블클릭의 두 번째는 바깥을 누른 것으로 치지 않는다 (단추를 더블클릭하면 첫 누름에 뜬 이 창의 바탕을 두 번째가 누른다)
    const keep = menuOpen || e.detail > 1;
    downOnBackdrop = e.target === e.currentTarget && !keep;
    if (keep && e.target === e.currentTarget) e.preventDefault(); // 치던 칸에 포커스를 남긴다
  }}
  onclick={(e) => downOnBackdrop && e.target === e.currentTarget && onclose()}
>
  <div class="modal" role="dialog" aria-modal="true" aria-label={title} style:width="{width}px" tabindex="-1" bind:this={dialog} onkeydown={onEnter}>
    <header>
      <h3>
        {#if icon}<i class="ti {icon}"></i>{/if}
        {#if onpick}
          <!-- 포커스를 치던 칸에 남긴다 -->
          <button class="pick" type="button" aria-haspopup="menu" onmousedown={(e) => e.preventDefault()} onclick={onpick}>{title}<i class="ti ti-chevron-down"></i></button>
        {:else}{title}{/if}
      </h3>
      <button class="icon-btn" aria-label={t('menu.close')} onclick={onclose}><i class="ti ti-x"></i></button>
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
  header > .icon-btn {
    flex: none;
  }
  h3 {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    overflow-wrap: anywhere; /* 띄어쓰기 없는 긴 파일 이름이 ✕를 창 밖으로 밀어내지 않게 */
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--text-strong);
  }
  h3 > i {
    font-size: 19px;
  }
  .pick {
    display: flex;
    align-items: center;
    gap: 5px;
    margin: -3px 0 -3px -6px;
    padding: 3px 6px;
    border-radius: 5px;
    font: inherit;
    color: inherit;
  }
  .pick:hover {
    background: var(--bg-hover);
  }
  .pick:focus-visible {
    outline: 2px solid var(--accent);
  }
  .pick i {
    font-size: 12px;
    color: var(--text-dim);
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
