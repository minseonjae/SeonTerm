<script lang="ts">
  // 파일 칸 위쪽 막대 (서버 칸·내 PC 칸 공용): 경로 칸, 숨김 파일 보기, 읽는 중 표시. 양옆의 단추는 부모가 넣는다
  import type { Snippet } from 'svelte';
  import { t } from '../../lib/i18n';

  let {
    pathInput = $bindable(),
    showHidden = $bindable(),
    loading,
    ongo,
    lead,
    tail,
  }: {
    pathInput: string;
    showHidden: boolean;
    loading: boolean;
    /** 경로 칸에서 Enter를 누름 (앞뒤 공백은 뺀 값) */
    ongo: (path: string) => unknown;
    /** 경로 칸 왼쪽: 제목, 위로, 새로 고침 등 */
    lead: Snippet;
    /** 오른쪽 끝: 새 폴더, 올리기, 받기 등 */
    tail: Snippet;
  } = $props();
</script>

<div class="bar">
  {@render lead()}
  <div class="path">
    <i class="ti ti-folder"></i>
    <input bind:value={pathInput} spellcheck="false" onkeydown={(e) => e.key === 'Enter' && !e.repeat && !e.isComposing && ongo(pathInput.trim())} />
  </div>
  <button class="icon-btn" class:on={showHidden} title={showHidden ? t('sftp.hideHidden') : t('sftp.showHidden')} onclick={() => (showHidden = !showHidden)}>
    <i class="ti {showHidden ? 'ti-eye' : 'ti-eye-off'}"></i>
  </button>
  {@render tail()}
  {#if loading}
    <div class="busy"><div class="spinner small"></div></div>
  {/if}
</div>

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 8px;
    border-bottom: 1px solid var(--border);
    flex-wrap: wrap;
    position: relative;
  }
  .path {
    flex: 1;
    min-width: 120px;
    display: flex;
    align-items: center;
    gap: 6px;
    background: var(--bg-input);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding-left: 8px;
    color: var(--warn);
    margin: 0 4px;
  }
  .path:focus-within {
    border-color: var(--accent);
  }
  .path input {
    flex: 1;
    min-width: 0;
    border: none;
    background: none;
    font-family: var(--font-mono);
    font-size: 12px;
    padding: 6px 8px 6px 0;
  }
  /* 막대 바로 아래. 목록의 고정된 머리글(FileList의 .head)에 가리지 않게 그보다 위에 */
  .busy {
    position: absolute;
    right: 12px;
    top: calc(100% + 4px);
    z-index: 2;
    display: flex;
    align-items: center;
    padding: 6px;
    background: var(--bg-bar);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .spinner.small {
    width: 14px;
    height: 14px;
    border-width: 2px;
  }
  /* 부모가 넣은 제목과 단추 */
  .bar :global(.title) {
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 12px;
    color: var(--text-dim);
    margin-right: 4px;
    white-space: nowrap;
  }
  .bar :global(.icon-btn.on) {
    color: var(--accent);
  }
  .bar :global(.btn.small) {
    height: 28px;
    padding: 0 10px;
    font-size: 12px;
  }
  .bar :global(button:disabled) {
    opacity: 0.45;
    cursor: default;
  }
</style>
