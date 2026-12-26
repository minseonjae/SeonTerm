<script lang="ts">
  // 비밀번호(또는 사용자)가 저장되지 않은 SFTP·FTP·S3·RDP·VNC 세션에서 접속 전에 입력받는 폼
  // (S3는 사용자 = Access Key, 비밀번호 = Secret Key)
  // passwordOnly: VNC처럼 비밀번호만 묻는 경우
  import { t } from '../../lib/i18n';
  import { sessionAddr, type Session } from '../../lib/types';
  import { modalOpen, namingTab } from '../Modal.svelte';

  let {
    session,
    onsubmit,
    passwordOnly = false,
  }: { session: Session; onsubmit: (username: string, password: string) => void; passwordOnly?: boolean } = $props();

  // svelte-ignore state_referenced_locally
  let username = $state(session.username);
  let password = $state('');
  const isS3 = $derived(session.session_type === 'S3');

  function submit(e: Event) {
    e.preventDefault();
    if (!passwordOnly && !username.trim()) return;
    // S3는 Secret Key 없이는 서명할 수 없다
    if (isS3 && !password.trim()) return;
    onsubmit(username.trim(), password);
  }

  function focus(el: HTMLInputElement) {
    setTimeout(() => namingTab() || modalOpen() || el.focus(), 30);
  }
</script>

<div class="wrap">
  <form onsubmit={submit}>
    <div class="head">
      <i class="ti ti-lock"></i>
      <div>
        <strong>{session.name || session.host}</strong>
        <span>{isS3 ? sessionAddr(session) : `${session.host}:${session.port}`}</span>
      </div>
    </div>
    {#if !passwordOnly}
      <label>
        <span>{isS3 ? t('s3.accessKeyShort') : t('dlg.user')}</span>
        {#if session.username}
          <input bind:value={username} spellcheck="false" />
        {:else}
          <input bind:value={username} spellcheck="false" use:focus />
        {/if}
      </label>
    {/if}
    <label>
      <span>{isS3 ? t('s3.secretKeyShort') : t('dlg.password')}</span>
      {#if session.username || passwordOnly}
        <input type="password" bind:value={password} use:focus />
      {:else}
        <input type="password" bind:value={password} />
      {/if}
    </label>
    <button class="btn primary" type="submit" disabled={(!passwordOnly && !username.trim()) || (isS3 && !password.trim())}><i class="ti ti-plug-connected"></i>{t('dlg.connect')}</button>
  </form>
</div>

<style>
  .wrap {
    position: absolute;
    inset: 0;
    z-index: 6;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-term);
  }
  form {
    width: 320px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 22px;
    background: var(--bg-app);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 4px;
  }
  .head i {
    font-size: 26px;
    color: var(--accent);
  }
  .head div {
    display: flex;
    flex-direction: column;
  }
  .head strong {
    color: var(--text-strong);
    font-weight: 600;
  }
  .head span {
    color: var(--text-mute);
    font-family: var(--font-mono);
    font-size: 11.5px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  label span {
    font-size: 12px;
    color: var(--text-dim);
  }
  .btn {
    justify-content: center;
    margin-top: 4px;
  }
</style>
