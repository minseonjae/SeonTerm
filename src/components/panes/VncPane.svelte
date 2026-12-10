<script lang="ts">
  // noVNC로 VNC 화면 표시. Rust가 WebSocket ↔ VNC(TCP) 중계를 맡는다.
  import { onMount } from 'svelte';
  import RFB from '@novnc/novnc';
  import { app } from '../../lib/state.svelte';
  import * as api from '../../lib/api';
  import { t } from '../../lib/i18n';
  import type { Tab } from '../../lib/types';
  import ConnOverlay from './ConnOverlay.svelte';

  let { tab, visible }: { tab: Tab; visible: boolean } = $props();
  // svelte-ignore state_referenced_locally
  const id = tab.id; // 탭 id는 바뀌지 않음
  let screen: HTMLDivElement;
  let rfb: RFB | null = null;
  let disposed = false;

  async function connect() {
    const s = tab.session!;
    app.setStatus(id, 'connecting');
    rfb?.disconnect();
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
        const timer = setTimeout(() => {
          try {
            r.disconnect();
          } catch {
            /* ignore */
          }
          reject(new Error(t('vnc.timeout')));
        }, 10000);
        rfb = r;
        r.scaleViewport = true;
        r.resizeSession = false;
        r.addEventListener('connect', () => {
          connected = true;
          clearTimeout(timer);
          app.setStatus(id, 'connected');
          r.focus();
          resolve();
        });
        r.addEventListener('credentialsrequired', () => {
          if (s.password) r.sendCredentials({ username: s.username, password: s.password, target: '' });
          else {
            clearTimeout(timer);
            reject(new Error(t('vnc.needPassword')));
          }
        });
        r.addEventListener('securityfailure', (e: any) => {
          clearTimeout(timer);
          reject(new Error(t('vnc.authFailed', { reason: e.detail?.reason || '?' })));
        });
        r.addEventListener('disconnect', (e: any) => {
          clearTimeout(timer);
          if (!connected) reject(new Error(e.detail?.reason || t('vnc.closed')));
          else app.setStatus(id, 'disconnected');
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
  async function syncClipboard() {
    if (!rfb) return;
    try {
      const text = await api.clipboardRead();
      if (text && text !== lastClip && rfb) {
        lastClip = text;
        rfb.clipboardPasteFrom(text);
      }
    } catch {
      /* ignore */
    }
  }
  function onKeydown(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v') syncClipboard();
  }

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
        rfb?.focus();
      });
    }
  });
</script>

<div class="vnc" role="presentation" onkeydowncapture={onKeydown} onfocusin={syncClipboard} onmouseenter={syncClipboard}>
  <div class="screen" bind:this={screen}></div>
  <ConnOverlay {tab} onretry={connect} />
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
