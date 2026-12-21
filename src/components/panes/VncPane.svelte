<script lang="ts">
  // noVNC로 VNC 화면 표시. Rust가 WebSocket ↔ VNC(TCP) 중계를 맡는다.
  import { onMount } from 'svelte';
  import RFB from '@novnc/novnc';
  import { app } from '../../lib/state.svelte';
  import { canTakeFocus } from '../Modal.svelte';
  import * as api from '../../lib/api';
  import { t } from '../../lib/i18n';
  import type { Tab } from '../../lib/types';
  import ConnOverlay from './ConnOverlay.svelte';
  import CredentialsForm from './CredentialsForm.svelte';

  let { tab, visible }: { tab: Tab; visible: boolean } = $props();
  // svelte-ignore state_referenced_locally
  const id = tab.id; // 탭 id는 바뀌지 않음
  let screen: HTMLDivElement;
  let rfb: RFB | null = null;
  let disposed = false;
  // 비밀번호를 저장하지 않은 세션: 서버가 물으면 입력창을 띄우고, 입력한 값으로 답한다
  let askPw = $state<RFB | null>(null);
  let typedPw = '';
  // 접속된 뒤 끊겼을 때 보여 줄 안내 (RDP 화면과 같은 방식: 안내와 다시 연결 버튼)
  let closedReason = $state<string | null>(null);

  function submitPw(_user: string, pw: string) {
    typedPw = pw;
    const r = askPw;
    askPw = null;
    r?.sendCredentials({ username: tab.session?.username ?? '', password: pw, target: '' });
  }

  /** 접속 전에 끊겼을 때 이유를 알아낸다 (noVNC는 중계가 닫힌 이유를 알려 주지 않음) */
  async function failReason(fallback: string): Promise<string> {
    const s = tab.session!;
    try {
      await api.checkTcp(s.host, s.port);
      return fallback;
    } catch (e) {
      return `${s.host}:${s.port} — ${e}`;
    }
  }

  async function connect() {
    const s = tab.session!;
    closedReason = null;
    app.setStatus(id, 'connecting');
    askPw = null;
    try {
      rfb?.disconnect();
    } catch {
      /* ignore */
    }
    rfb = null;
    try {
      const endpoint = await api.startVncProxy(id, s.host, s.port);
      // 프록시를 여는 사이에 탭이 닫혔으면 방금 연 프록시를 닫는다
      if (disposed) {
        api.stopVncProxy(id).catch(() => {});
        return;
      }
      await new Promise<void>((resolve, reject) => {
        let connected = false;
        const r = new RFB(screen, api.wsUrl(endpoint), { wsProtocols: ['binary'] });
        // 10초 안에 접속되지 않으면 실패로 처리하고 연결도 끊는다 (나중에 뒤늦게 붙는 것 방지)
        const stop = () => {
          try {
            r.disconnect();
          } catch {
            /* ignore */
          }
        };
        const timer = setTimeout(() => {
          stop();
          reject(new Error(t('vnc.timeout')));
        }, 10000);
        rfb = r;
        r.scaleViewport = true;
        r.resizeSession = false;
        r.addEventListener('connect', () => {
          connected = true;
          clearTimeout(timer);
          app.setStatus(id, 'connected');
          // 접속을 기다리는 사이 다른 탭·입력칸·대화상자로 옮겨 갔으면 포커스를 빼앗지 않는다
          if (app.activeId === id && canTakeFocus()) r.focus();
          resolve();
        });
        r.addEventListener('credentialsrequired', () => {
          const pw = s.password || typedPw;
          if (pw) r.sendCredentials({ username: s.username, password: pw, target: '' });
          else {
            // 사용자가 입력하는 동안은 시간 제한을 두지 않는다
            clearTimeout(timer);
            askPw = r;
          }
        });
        r.addEventListener('securityfailure', (e: any) => {
          clearTimeout(timer);
          typedPw = ''; // 틀린 비밀번호는 다시 묻는다
          stop();
          reject(new Error(t('vnc.authFailed', { reason: e.detail?.reason || '?' })));
        });
        r.addEventListener('disconnect', async () => {
          clearTimeout(timer);
          askPw = null;
          if (!connected) reject(new Error(await failReason(t('vnc.closed'))));
          else {
            app.setStatus(id, 'disconnected');
            // 지금 쓰는 연결이 끊긴 것이면 안내를 띄운다 (탭을 닫는 중이거나 이미 다시 연결하는 중이면 띄우지 않음)
            if (rfb === r && !disposed) closedReason = t('vnc.closed');
          }
        });
        // 서버 클립보드 → 로컬
        r.addEventListener('clipboard', (e: any) => {
          if (e.detail?.text) api.clipboardWrite(e.detail.text).catch(() => {});
        });
      });
    } catch (e: any) {
      if (disposed) return;
      app.setStatus(id, 'error', e?.message ?? String(e));
    }
  }

  // 로컬 클립보드 → 서버. Ctrl+V 키는 바로 서버로 가므로, 화면에 들어오거나 포커스를 받을 때 미리 보내 둔다
  // (키를 누른 뒤에 보내면 서버가 예전 클립보드를 붙여넣음)
  let lastClip = '';
  /** 클립보드를 읽는 중 (포커스와 마우스 진입이 겹쳐도 한 번만 읽는다) */
  let syncing = false;
  async function syncClipboard() {
    if (!rfb || syncing) return;
    syncing = true;
    try {
      const text = await api.clipboardRead();
      if (text && text !== lastClip && rfb) {
        lastClip = text;
        rfb.clipboardPasteFrom(text);
      }
    } catch {
      /* ignore */
    } finally {
      syncing = false;
    }
  }
  function onKeydown(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v') syncClipboard();
  }

  // 창의 다른 곳을 누른 뒤 친 키를 이 화면으로
  onMount(() => {
    app.registerFocus(id, () => rfb?.focus());
    return () => app.unregisterFocus(id);
  });

  onMount(() => {
    connect();
    return () => {
      disposed = true;
      try {
        rfb?.disconnect();
      } catch {
        /* ignore */
      }
      api.stopVncProxy(id).catch(() => {});
    };
  });

  $effect(() => {
    if (visible && rfb && app.activeId === id) {
      requestAnimationFrame(() => {
        window.dispatchEvent(new Event('resize'));
        if (canTakeFocus()) rfb?.focus();
      });
    }
  });
</script>

<div class="vnc" role="presentation" data-remote-input={tab.status === 'connected' ? '' : undefined} onkeydowncapture={onKeydown} onfocusin={syncClipboard} onmouseenter={syncClipboard}>
  <div class="screen" bind:this={screen}></div>
  {#if closedReason}
    <div class="closed">
      <span>{closedReason}</span>
      <button class="btn" onclick={connect}><i class="ti ti-refresh"></i>{t('conn.retry')}</button>
    </div>
  {/if}
  {#if askPw && tab.session}
    <CredentialsForm session={tab.session} passwordOnly onsubmit={submitPw} />
  {:else}
    <ConnOverlay {tab} onretry={connect} />
  {/if}
</div>

<style>
  .vnc {
    flex: 1;
    min-width: 0;
    position: relative;
    background: #000;
    display: flex;
  }
  .screen {
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .closed {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    background: rgba(0, 0, 0, 0.75);
    color: var(--text-strong);
    z-index: 4;
  }
</style>
