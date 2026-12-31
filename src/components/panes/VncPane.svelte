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
    lastClip = ''; // 새 연결에 내 PC 클립보드를 다시 알리게
    app.setStatus(id, 'connecting');
    askPw = null;
    rfb?.disconnect();
    rfb = null;
    try {
      const endpoint = await api.startVncProxy(id, s.host, s.port);
      // 프록시를 여는 사이에 탭이 닫혔으면 방금 연 프록시를 닫는다
      if (disposed) {
        api.stopVncProxy(id).catch(() => {});
        return;
      }
      const r = new RFB(screen, api.wsUrl(endpoint));
      rfb = r;
      r.scaleViewport = true;
      let connected = false;
      /** 접속하지 못한 까닭 (이미 알 때) */
      let why = '';
      // 10초 안에 접속되지 않으면 실패로 처리하고 연결도 끊는다 (나중에 뒤늦게 붙는 것 방지)
      const timer = setTimeout(() => {
        why = t('vnc.timeout');
        r.disconnect();
      }, 10000);
      r.addEventListener('connect', () => {
        connected = true;
        clearTimeout(timer);
        app.setStatus(id, 'connected'); // 포커스는 아래 $effect가 준다
        // 서버가 유니코드 클립보드를 쓴다고 알려 오기 전에 준 한글은 noVNC가 ?로 바꿔 보낸다 → 그사이 보냈을 만한 글이면 조금 뒤 한 번 더 보낸다
        setTimeout(() => {
          if (disposed || rfb !== r || lastClip !== sentClip || !/[^\x00-\xff]/.test(sentClip)) return;
          lastClip = '';
          if (screen.contains(document.activeElement)) syncClipboard();
        }, 1000);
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
      // 이 알림 바로 뒤에 noVNC가 연결을 끊는다
      r.addEventListener('securityfailure', (e: any) => {
        why = t('vnc.authFailed', { reason: e.detail.reason || '?' });
        typedPw = ''; // 틀린 비밀번호는 다시 묻는다
      });
      r.addEventListener('disconnect', async () => {
        clearTimeout(timer);
        const gone = () => disposed || rfb !== r; // 탭을 닫았거나 이미 다시 연결하는 중이다
        if (gone()) return;
        askPw = null;
        if (connected) {
          app.setStatus(id, 'disconnected');
          closedReason = t('vnc.closed');
          return;
        }
        // 까닭을 이미 알면 서버에 또 붙어 보지 않는다 (접속을 세어 막는 서버는 비밀번호를 한 번 틀려도 두 번으로 센다)
        const reason = why || (await failReason(t('vnc.closed')));
        if (!gone()) app.setStatus(id, 'error', reason);
      });
      // 서버 클립보드 → 로컬
      r.addEventListener('clipboard', (e: any) => {
        if (!e.detail.text) return;
        lastClip = e.detail.text; // 받은 글을 서버로 되보내지 않게
        api.clipboardWrite(lastClip).catch(() => {});
      });
    } catch (e) {
      if (!disposed) app.setStatus(id, 'error', String(e));
    }
  }

  // 로컬 클립보드 → 서버. Ctrl+V 키는 바로 서버로 가므로, 화면에 들어오거나 포커스를 받을 때 미리 보내 둔다
  // (키를 누른 뒤에 보내면 서버가 예전 클립보드를 붙여넣음)
  let lastClip = '';
  /** 서버로 마지막에 보낸 글 (받은 글은 lastClip에만 적는다) */
  let sentClip = '';
  /** 클립보드를 읽는 중 (포커스와 마우스 진입이 겹쳐도 한 번만 읽는다) */
  let syncing = false;
  async function syncClipboard() {
    if (tab.status !== 'connected' || syncing) return; // 연결되기 전에 준 글은 noVNC가 말없이 버린다
    syncing = true;
    try {
      const text = await api.clipboardRead();
      if (text && text !== lastClip && rfb) {
        lastClip = sentClip = text;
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

  onMount(() => {
    connect();
    // 창의 다른 곳을 누른 뒤 친 키를 이 화면으로 (연결된 뒤에만)
    app.registerFocus(id, () => {
      if (tab.status === 'connected') rfb?.focus();
    });
    return () => {
      disposed = true;
      app.unregisterFocus(id);
      rfb?.disconnect();
      api.stopVncProxy(id).catch(() => {});
    };
  });

  $effect(() => {
    // 입력 중이면 포커스를 빼앗지 않는다. rfb는 $state가 아니라 바뀌어도 다시 돌지 않으므로 상태로 본다
    if (visible && app.activeId === id && tab.status === 'connected') {
      requestAnimationFrame(() => {
        if (canTakeFocus()) rfb?.focus();
      });
    }
  });
</script>

<div class="vnc" role="presentation" data-remote-input={tab.status === 'connected' ? '' : undefined} onkeydowncapture={onKeydown} onfocusin={syncClipboard} onmouseenter={syncClipboard}>
  <div class="screen" bind:this={screen}></div>
  {#if askPw && tab.session}
    <CredentialsForm session={tab.session} passwordOnly onsubmit={submitPw} />
  {:else}
    <ConnOverlay {tab} closed={closedReason} onretry={connect} />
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
</style>
