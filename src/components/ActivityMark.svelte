<script lang="ts">
  // 터미널 안의 프로그램(Claude Code 등)이 알린 상태 표시. long: "답 기다림"을 글자로 보일 자리가 있는가
  import { t } from '../lib/i18n';
  import type { Activity } from '../lib/progstatus';

  let { activity, long = false }: { activity: Activity; long?: boolean } = $props();
  const text = $derived(long && activity === 'blocked');

  const ICONS = { working: 'ti-loader-2', blocked: 'ti-message-2-question', done: 'ti-check', error: 'ti-alert-circle', stopped: 'ti-bell' } as const;
</script>

<span class="act {activity}" class:text title={t(`act.${activity}`)}>
  {#if text}{t('act.short')}{:else}<i class="ti {ICONS[activity]}"></i>{/if}
</span>

<style>
  .act {
    display: flex;
    align-items: center;
    flex: none;
    font-size: 14px;
  }
  .working i {
    color: var(--text-mute);
    animation: spin 1.2s linear infinite;
  }
  .done {
    color: var(--ok);
  }
  .error {
    color: var(--danger);
  }
  .stopped {
    color: var(--warn);
  }
  .blocked {
    height: 18px;
    padding: 0 2px;
    border-radius: 5px;
    /* 밝은 화면에서도 글자가 또렷하게 */
    color: color-mix(in srgb, var(--warn) 65%, var(--text-strong));
    background: color-mix(in srgb, var(--warn) 18%, transparent);
  }
  .blocked i {
    font-size: 13px;
  }
  .text {
    padding: 0 6px;
    border-radius: 9px;
    font-size: 11px;
    white-space: nowrap;
  }
</style>
