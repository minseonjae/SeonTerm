use std::io::Write as _;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use ironrdp_connector::connection_activation::{ConnectionActivationSequence, ConnectionActivationState};
use ironrdp_connector::{self as connector, ClientConnector, ConnectionResult, Credentials, Sequence as _};
use ironrdp_input::{Database as InputDatabase, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp_pdu::rdp::capability_sets::{MajorPlatformType, RailSupportLevel};
use ironrdp_pdu::rdp::client_info::{CompressionType, PerformanceFlags, TimezoneInfo};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStageBuilder, ActiveStageOutput};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest, FileContentsResponse, FormatDataRequest,
    FormatDataResponse, LockDataId,
};
use ironrdp_cliprdr::CliprdrClient;

use crate::session::RdpOptions;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// RDP 진단 로그 파일 (임시 폴더의 seonterm_rdp.log). 한 번만 열고, 1MB를 넘었으면 처음 열 때 비운다
fn rdp_log_file() -> Option<&'static std::sync::Mutex<std::fs::File>> {
    static FILE: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> = std::sync::OnceLock::new();
    FILE.get_or_init(|| {
        let path = std::env::temp_dir().join("seonterm_rdp.log");
        let too_big = std::fs::metadata(&path).map(|m| m.len() > 1 << 20).unwrap_or(false);
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true);
        if too_big {
            opts.write(true).truncate(true);
        } else {
            opts.append(true);
        }
        opts.open(&path).ok().map(std::sync::Mutex::new)
    })
    .as_ref()
}

macro_rules! rdp_log {
    ($($arg:tt)*) => {{
        dlog!($($arg)*);
        if let Some(f) = rdp_log_file() {
            use std::io::Write;
            if let Ok(mut f) = f.lock() {
                let _ = writeln!(f, $($arg)*);
            }
        }
    }};
}

// ─── Tauri Command ───────────────────────────────────────────────────────────

/// 접속에 필요한 값 묶음 (프런트에서 받은 그대로 RDP 스레드까지 전달)
struct RdpParams {
    host: String,
    port: u16,
    username: String,
    password: String,
    width: u16,
    height: u16,
    options: RdpOptions,
}

/// RDP 세션 시작. 반환값: 화면 데이터를 받을 로컬 WebSocket 포트.
/// width/height는 프런트가 정한 실제 해상도 ("fit"이면 창 크기).
#[tauri::command]
pub async fn start_rdp_session(
    target_host: String,
    target_port: u16,
    username: String,
    password: Option<String>,
    width: u16,
    height: u16,
    options: Option<RdpOptions>,
) -> Result<crate::ws_auth::WsEndpoint, String> {
    // rustls 0.23+ requires explicit installation of the crypto provider
    let _ = rustls::crypto::ring::default_provider().install_default();

    // 포트 0 → OS가 비어 있는 포트를 골라줌 (랜덤 포트 충돌 방지)
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("cannot bind RDP WebSocket bridge: {e}"))?;
    let local_port = listener
        .local_addr()
        .map_err(|e| format!("cannot read local port: {e}"))?
        .port();

    // RDP 해상도 제약: 200~8192, 너비는 짝수(일부 서버가 홀수 너비를 거부)
    let width = (width.clamp(640, 7680) / 2) * 2;
    let height = height.clamp(480, 4320);
    let params = RdpParams {
        host: target_host,
        port: target_port,
        username,
        password: password.unwrap_or_default(),
        width,
        height,
        options: options.unwrap_or_default(),
    };

    rdp_log!("[RDP] WebSocket bridge listening on 127.0.0.1:{}", local_port);

    let token = crate::ws_auth::new_token();
    let expected = token.clone();
    tokio::spawn(async move {
        // 토큰이 맞는 화면 연결 하나만 받는다. 토큰이 틀린 연결은 버리고 계속 기다린다.
        // 30초 안에 화면이 붙지 않으면(탭이 먼저 닫힘 등) 기다리기를 그만둔다.
        let accept_one = async {
            loop {
                let Ok((tcp, addr)) = listener.accept().await else { return None };
                match crate::ws_auth::accept(tcp, &expected, false).await {
                    Ok(ws) => {
                        rdp_log!("[RDP] Frontend connected from {addr}");
                        return Some(ws);
                    }
                    Err(e) => rdp_log!("[RDP] Rejected local connection from {addr}: {e}"),
                }
            }
        };
        match tokio::time::timeout(Duration::from_secs(30), accept_one).await {
            Ok(Some(ws)) => {
                rdp_log!("[RDP] New connection to {} ({}x{})", params.host, params.width, params.height);
                if let Err(e) = handle_frontend(ws, params).await {
                    rdp_log!("[RDP] Session error: {:?}", e);
                }
            }
            _ => rdp_log!("[RDP] No frontend connection within 30s; bridge closed"),
        }
    });

    Ok(crate::ws_auth::WsEndpoint { port: local_port, token })
}

// ─── WebSocket ↔ RDP Bridge ──────────────────────────────────────────────────

/// Receives a raw TCP socket from Tauri's async listener, upgrades it to WebSocket,
/// then runs the blocking RDP client in a dedicated thread and bridges frames
/// via an MPSC channel.
async fn handle_frontend(
    ws_stream: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    params: RdpParams,
) -> anyhow::Result<()> {
    rdp_log!("[RDP] WebSocket handshake complete");
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    // Channel: blocking RDP thread → async WS sender (pixel frames).
    // 작게 유지해야 프런트가 느릴 때 오래된 화면이 쌓여 밀리지 않는다.
    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(4);

    // Channel: async WS receiver → blocking RDP thread (input events)
    // 크기 제한 없는 채널: 보내기가 막히지 않아 비동기 작업 스레드를 붙잡지 않는다
    // (접속 단계에서 RDP 스레드가 입력을 아직 안 읽는 동안 마우스 이동이 쌓여도 안전)
    let (input_tx, input_rx) = std::sync::mpsc::channel::<Vec<u8>>();

    // Spawn blocking RDP thread  ──────────────────────────────────────────────
    std::thread::spawn(move || {
        if let Err(e) = rdp_blocking_thread(params, frame_tx.clone(), input_rx) {
            rdp_log!("[RDP] Blocking thread error: {:#?}", e);
            // 오류 내용을 프런트에 알리고 WS 종료
            let msg = serde_json::json!({ "type": "error", "message": format!("{:#}", e) }).to_string();
            let _ = frame_tx.blocking_send(msg.into_bytes());
        }
        let _ = frame_tx.blocking_send(b"__CLOSED__".to_vec());
    });

    // Async pump: forward pixel frames to WebSocket  ──────────────────────────
    let fwd = tokio::spawn(async move {
        while let Some(frame) = frame_rx.recv().await {
            if &frame == b"__CLOSED__" {
                let _ = ws_tx.send(Message::Close(None)).await;
                break;
            }
            let msg = if frame.starts_with(b"{") {
                Message::Text(String::from_utf8_lossy(&frame).into_owned().into())
            } else {
                Message::Binary(frame.into())
            };
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    // Async pump: receive input events from WebSocket → blocking RDP thread  ──
    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Binary(data) => {
                let _ = input_tx.send(data.into());
            }
            Message::Text(text) => {
                let _ = input_tx.send(text.to_string().into_bytes());
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    fwd.abort();
    Ok(())
}

// ─── Blocking RDP loop ───────────────────────────────────────────────────────

fn rdp_blocking_thread(
    params: RdpParams,
    frame_tx: mpsc::Sender<Vec<u8>>,
    input_rx: std::sync::mpsc::Receiver<Vec<u8>>,
) -> anyhow::Result<()> {
    use anyhow::Context as _;

    let host = params.host.clone();
    let port = params.port;
    let fps = params.options.fps;
    let config = build_config(&params);

    // 1. TCP connect  ─────────────────────────────────────────────────────────
    // DNS 결과를 차례로 시도한다 (IPv6 주소가 먼저 와도 닿지 않으면 IPv4로 넘어감)
    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs()?.collect();
    anyhow::ensure!(!addrs.is_empty(), "DNS resolution failed");
    let mut last_err = None;
    let mut tcp = None;
    for addr in &addrs {
        rdp_log!("[RDP] TCP connecting to {addr}");
        match std::net::TcpStream::connect_timeout(addr, Duration::from_secs(10)) {
            Ok(t) => {
                tcp = Some(t);
                break;
            }
            Err(e) => last_err = Some((*addr, e)),
        }
    }
    let tcp = match (tcp, last_err) {
        (Some(t), _) => t,
        (None, Some((addr, e))) => {
            return Err(anyhow::Error::new(e).context(format!("Cannot connect to {addr} (is RDP enabled and port open?)")))
        }
        (None, None) => anyhow::bail!("DNS resolution failed"),
    };
    let addr = tcp.peer_addr()?;
    tcp.set_nodelay(true).ok();
    rdp_log!("[RDP] TCP connected to {addr}");
    tcp.set_read_timeout(Some(Duration::from_secs(30)))?;

    let client_addr = tcp.local_addr()?;
    let mut framed = ironrdp_blocking::Framed::new(tcp);
    // 클립보드 채널(CLIPRDR) 연결: 백엔드가 보내는 알림은 clip_rx로 받아 메인 루프에서 처리
    let (clip_tx, clip_rx) = std::sync::mpsc::channel::<ClipEvent>();
    let mut connector = ClientConnector::new(config, client_addr)
        .with_static_channel(CliprdrClient::new(Box::new(ClipBackend { tx: clip_tx })));

    // 2. Begin (pre-TLS handshake)  ───────────────────────────────────────────
    rdp_log!("[RDP] Starting connect_begin...");
    let should_upgrade =
        ironrdp_blocking::connect_begin(&mut framed, &mut connector).context("connect_begin")?;
    rdp_log!("[RDP] connect_begin completed");

    // 3. TLS upgrade  ─────────────────────────────────────────────────────────
    let plain_tcp = framed.into_inner_no_leftover();
    
    rdp_log!("[RDP] Attempting tls_upgrade...");
    let (tls_stream, server_public_key, cert_der) =
        tls_upgrade(plain_tcp, host.clone()).context("tls_upgrade")?;
    rdp_log!("[RDP] tls_upgrade successful");

    // 3-1. 서버 인증서 확인 (비밀번호를 보내기 전에) — 처음 보거나 바뀌었으면 사용자 승인 필요
    if let Err(code) = check_cert(&host, port, &cert_der) {
        anyhow::bail!(code);
    }
    let upgraded = ironrdp_blocking::mark_as_upgraded(should_upgrade, &mut connector);
    let mut tls_framed = ironrdp_blocking::Framed::new(tls_stream);

    // 4. CredSSP / Finalize  ──────────────────────────────────────────────────
    // Use sspi's built-in reqwest network client for NLA
    rdp_log!("[RDP] Attempting connect_finalize (CredSSP / NLA)...");
    let mut net_client = ironrdp_connector::sspi::network_client::reqwest_network_client::ReqwestNetworkClient;
    let outcome = ironrdp_blocking::connect_finalize(
        upgraded,
        connector,
        &mut tls_framed,
        &mut net_client,
        host.into(),
        server_public_key,
        None,
    )
    .context("connect_finalize")?;
    let connection_result: ConnectionResult = match outcome {
        ironrdp_connector::ConnectionOutcome::Connected(r) => r,
        // 연결 브로커(RD Connection Broker)가 다른 서버로 넘기는 경우 — 아직 미지원
        ironrdp_connector::ConnectionOutcome::Redirected(_) => {
            anyhow::bail!("The server redirected the connection to another host (RD Connection Broker), which is not supported yet")
        }
    };
    rdp_log!("[RDP] connect_finalize successful!");

    // NOW set a 10ms read timeout so the input polling loop is non-blocking
    // (must be set AFTER all handshakes; connect_finalize needs blocking reads)
    {
        let tls_stream = tls_framed.into_inner_no_leftover();
        tls_stream.get_ref().set_read_timeout(Some(std::time::Duration::from_millis(10))).ok();
        tls_framed = ironrdp_blocking::Framed::new(tls_stream);
    }

    rdp_log!(
        "[RDP] Ready! Desktop {}x{}",
        connection_result.desktop_size.width, connection_result.desktop_size.height
    );

    // Send desktop size info as first JSON frame
    let size_info = format!(
        r#"{{"type":"init","width":{},"height":{}}}"#,
        connection_result.desktop_size.width, connection_result.desktop_size.height
    );
    let _ = frame_tx.blocking_send(size_info.into_bytes());

    // 5. Active stage – decode graphics, handle input, stream RGBA  ────────
    //    바뀐 영역을 모아(dirty) 일정 간격으로 한 번에 보낸다 → 작은 조각 수백 개 대신 프레임 단위 전송
    let mut image = DecodedImage::new(
        PixelFormat::RgbA32,
        connection_result.desktop_size.width,
        connection_result.desktop_size.height,
    );
    let (io_channel_id, user_channel_id) = (connection_result.io_channel_id, connection_result.user_channel_id);
    let mut active_stage = ActiveStageBuilder {
        static_channels: connection_result.static_channels,
        user_channel_id: connection_result.user_channel_id,
        io_channel_id: connection_result.io_channel_id,
        message_channel_id: connection_result.message_channel_id,
        share_id: connection_result.share_id,
        compression_type: connection_result.compression_type,
        enable_server_pointer: connection_result.enable_server_pointer,
        pointer_software_rendering: connection_result.pointer_software_rendering,
    }
    .build();
    let mut input_db = InputDatabase::new();
    let mut mouse = MouseThrottle::default();
    let mut dirty = Dirty::default();
    let mut last_flush = std::time::Instant::now();
    // 세션 설정의 초당 최대 화면 수 (30~60)
    let frame_interval = Duration::from_millis(1000 / u64::from(fps.clamp(30, 60)));
    // 내 PC 쪽 클립보드 텍스트 (프런트가 보내 줌) — 서버가 요청하면 이 값을 준다
    let mut local_clip = String::new();

    'main: loop {
        // 5a. Drain pending input events from frontend  ─────
        loop {
            match input_rx.try_recv() {
                Ok(raw) => {
                    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) else { continue };
                    // 내 PC 클립보드 → 원격: 텍스트가 있다고 서버에 알린다 (서버가 실제 내용은 나중에 요청)
                    if val["type"] == "clipboard" {
                        local_clip = val["text"].as_str().unwrap_or_default().to_string();
                        let msgs = active_stage
                            .get_svc_processor_mut::<CliprdrClient>()
                            .and_then(|c| c.initiate_copy(&[ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]).ok());
                        if let Some(msgs) = msgs {
                            if let Ok(frame) = active_stage.process_svc_processor_messages(msgs) {
                                if tls_framed.write_all(&frame).is_err() {
                                    break 'main;
                                }
                            }
                        }
                        continue;
                    }
                    // 화면에서 포커스가 빠짐 → 눌려 있던 키·버튼을 모두 뗀다 (원격에 Alt 등이 눌린 채 남지 않게)
                    let fp_events = if val["type"] == "release_all" {
                        input_db.release_all().into_vec()
                    } else {
                        let ops = parse_input_event(&val, &mut mouse);
                        if ops.is_empty() {
                            continue;
                        }
                        input_db.apply(ops).into_vec()
                    };
                    if !send_input(&mut active_stage, &mut image, &mut tls_framed, &mut dirty, &fp_events) {
                        break 'main;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break 'main,
            }
        }

        // 5a-2. 너무 빨라서 건너뛴 마지막 마우스 위치를 늦게라도 보낸다 (멈춘 위치가 원격과 어긋나지 않게)
        if let Some(p) = mouse.take_pending() {
            let fp_events = input_db.apply([Operation::MouseMove(p)]).into_vec();
            if !send_input(&mut active_stage, &mut image, &mut tls_framed, &mut dirty, &fp_events) {
                break 'main;
            }
        }

        // 5b. Read one PDU from the server (10ms timeout)  ─────
        let pdu = match tls_framed.read_pdu() {
            Ok(p) => Some(p),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => None,
            Err(e) => {
                rdp_log!("[RDP] read_pdu error: {:#?}", e);
                send_closed(&frame_tx, &format!("Connection lost: {e}"));
                break 'main;
            }
        };
        let idle = pdu.is_none();

        if let Some((action, payload)) = pdu {
            match active_stage.process(&mut image, action, &payload, None) {
                Ok(outputs) => {
                    for out in outputs {
                        match out {
                            ActiveStageOutput::ResponseFrame(frame) => {
                                if let Err(e) = tls_framed.write_all(&frame) {
                                    rdp_log!("[RDP] write response error: {:#?}", e);
                                    break 'main;
                                }
                            }
                            ActiveStageOutput::GraphicsUpdate(r) => dirty.add(r.left, r.top, r.right.saturating_add(1), r.bottom.saturating_add(1)),
                            // 커서를 내 PC에서 그릴 때: 모양이 바뀌면 화면 코드로 보낸다
                            ActiveStageOutput::PointerBitmap(p) => {
                                if !send_cursor(&p, &frame_tx) {
                                    break 'main;
                                }
                            }
                            ActiveStageOutput::PointerDefault => {
                                let _ = frame_tx.blocking_send(br#"{"type":"cursor","kind":"default"}"#.to_vec());
                            }
                            ActiveStageOutput::PointerHidden => {
                                let _ = frame_tx.blocking_send(br#"{"type":"cursor","kind":"none"}"#.to_vec());
                            }
                            ActiveStageOutput::Terminate(reason) => {
                                rdp_log!("[RDP] Server terminated session: {:?}", reason);
                                send_closed(&frame_tx, &reason.to_string());
                                break 'main;
                            }
                            // 서버가 재활성화를 요구함 (로그인 전환, 서버 쪽 해상도 변경 등) → 기능 교환을 다시 한다
                            ActiveStageOutput::DeactivateAll => {
                                rdp_log!("[RDP] Deactivate-All received; reactivating");
                                let size = match reactivate(&params, io_channel_id, user_channel_id, &mut tls_framed, &mut active_stage) {
                                    Ok(size) => size,
                                    Err(e) => {
                                        rdp_log!("[RDP] reactivation failed: {:#}", e);
                                        send_closed(&frame_tx, &format!("Reactivation failed: {e:#}"));
                                        break 'main;
                                    }
                                };
                                image = DecodedImage::new(PixelFormat::RgbA32, size.width, size.height);
                                dirty = Dirty::default();
                                let info = format!(r#"{{"type":"init","width":{},"height":{}}}"#, size.width, size.height);
                                let _ = frame_tx.blocking_send(info.into_bytes());
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => {
                    rdp_log!("[RDP] active_stage.process error: {:?}", e);
                    send_closed(&frame_tx, &format!("{e}"));
                    break 'main;
                }
            }
        }

        // 5c. Flush: 서버가 잠잠하거나(idle) 프레임 간격이 지났으면 모아둔 영역들을 전송  ─────
        if !dirty.is_empty() && (idle || last_flush.elapsed() >= frame_interval) {
            for d in dirty.take() {
                if !send_region(&image, d, &frame_tx) {
                    break 'main;
                }
            }
            last_flush = std::time::Instant::now();
        }

        // 5d. 클립보드 채널 알림 처리  ─────
        while let Ok(ev) = clip_rx.try_recv() {
            let msgs = match ev {
                // 원격에서 텍스트를 복사함 → 내용을 달라고 요청
                ClipEvent::RemoteHasText => active_stage
                    .get_svc_processor_mut::<CliprdrClient>()
                    .and_then(|c| c.initiate_paste(ClipboardFormatId::CF_UNICODETEXT).ok()),
                // 원격 텍스트 도착 → 프런트로 보내 내 PC 클립보드에 넣는다
                ClipEvent::RemoteText(text) => {
                    let msg = serde_json::json!({ "type": "clipboard", "text": text }).to_string();
                    let _ = frame_tx.blocking_send(msg.into_bytes());
                    None
                }
                // 원격에서 붙여넣기 → 내 PC 클립보드 텍스트를 보낸다
                ClipEvent::ServerWantsText => active_stage
                    .get_svc_processor::<CliprdrClient>()
                    .and_then(|c| c.submit_format_data(FormatDataResponse::new_unicode_string(&local_clip)).ok()),
                // 채널 준비 완료 → 이미 받아 둔 내 PC 텍스트가 있으면 알린다
                ClipEvent::Ready if !local_clip.is_empty() => active_stage
                    .get_svc_processor_mut::<CliprdrClient>()
                    .and_then(|c| c.initiate_copy(&[ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]).ok()),
                ClipEvent::Ready => None,
            };
            if let Some(msgs) = msgs {
                match active_stage.process_svc_processor_messages(msgs) {
                    Ok(frame) => {
                        if tls_framed.write_all(&frame).is_err() {
                            break 'main;
                        }
                    }
                    Err(e) => rdp_log!("[RDP] clipboard message error: {:?}", e),
                }
            }
        }
    }

    rdp_log!("[RDP] Session ended");
    Ok(())
}

/// 끊긴 이유를 화면 코드로 보낸다 (화면은 "연결 종료" 대신 이 문구를 보여 줌)
fn send_closed(frame_tx: &mpsc::Sender<Vec<u8>>, reason: &str) {
    let msg = serde_json::json!({ "type": "closed", "message": reason }).to_string();
    let _ = frame_tx.blocking_send(msg.into_bytes());
}

type TlsFramed = ironrdp_blocking::Framed<TlsStream>;

/// 입력 이벤트를 서버로 보낸다. 연결이 끊겼으면 false
fn send_input(
    active_stage: &mut ironrdp_session::ActiveStage,
    image: &mut DecodedImage,
    framed: &mut TlsFramed,
    dirty: &mut Dirty,
    events: &[ironrdp_pdu::input::fast_path::FastPathInputEvent],
) -> bool {
    if events.is_empty() {
        return true;
    }
    if let Ok(outputs) = active_stage.process_fastpath_input(image, events) {
        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(frame) => {
                    if framed.write_all(&frame).is_err() {
                        return false;
                    }
                }
                ActiveStageOutput::GraphicsUpdate(r) => dirty.add(r.left, r.top, r.right.saturating_add(1), r.bottom.saturating_add(1)),
                _ => {}
            }
        }
    }
    true
}

/// Deactivation-Reactivation 절차: 기능 교환과 마무리 단계를 다시 하고 새 화면 크기를 돌려준다
fn reactivate(
    params: &RdpParams,
    io_channel_id: u16,
    user_channel_id: u16,
    framed: &mut TlsFramed,
    active_stage: &mut ironrdp_session::ActiveStage,
) -> anyhow::Result<connector::DesktopSize> {
    // 절차 동안은 응답을 기다려야 하므로 읽기 제한을 잠시 늘린다
    let set_timeout = |f: &TlsFramed, ms: u64| {
        f.get_inner().0.get_ref().set_read_timeout(Some(Duration::from_millis(ms))).ok();
    };
    set_timeout(framed, 30_000);
    let mut seq = ConnectionActivationSequence::new(build_config(params), io_channel_id, user_channel_id);
    let mut buf = ironrdp_core::WriteBuf::new();
    let result = loop {
        buf.clear();
        let written = if let Some(hint) = seq.next_pdu_hint() {
            let pdu = framed.read_by_hint(hint)?;
            seq.step(&pdu, framed.last_read_at(), &mut buf)?
        } else {
            seq.step_no_input(&mut buf)?
        };
        if let Some(n) = written.size() {
            framed.write_all(&buf[..n])?;
        }
        match seq.connection_activation_state() {
            ConnectionActivationState::Finalized {
                desktop_size,
                share_id,
                static_channel_chunk_size,
                enable_server_pointer,
                pointer_software_rendering,
                ..
            } => {
                anyhow::ensure!(
                    active_stage.reactivate(
                        io_channel_id,
                        user_channel_id,
                        share_id,
                        enable_server_pointer,
                        pointer_software_rendering,
                        static_channel_chunk_size,
                    ),
                    "invalid virtual channel chunk size"
                );
                break Ok(desktop_size);
            }
            ConnectionActivationState::Redirected { .. } => {
                break Err(anyhow::anyhow!("The server redirected the connection to another host, which is not supported yet"))
            }
            _ => {}
        }
    };
    set_timeout(framed, 10);
    result
}

/// 마우스 이동은 16ms(약 60fps)마다 한 번만 보낸다. 건너뛴 마지막 위치는 보관했다가 나중에 보낸다
#[derive(Default)]
struct MouseThrottle {
    last: Option<std::time::Instant>,
    pending: Option<MousePosition>,
}

impl MouseThrottle {
    const INTERVAL: Duration = Duration::from_millis(16);

    fn ready(&self) -> bool {
        self.last.map_or(true, |t| t.elapsed() >= Self::INTERVAL)
    }

    /// 지금 보낼 수 있으면 true. 아니면 위치를 보관한다
    fn moved(&mut self, p: MousePosition) -> bool {
        if self.ready() {
            self.last = Some(std::time::Instant::now());
            self.pending = None;
            true
        } else {
            self.pending = Some(p);
            false
        }
    }

    /// 클릭·휠은 좌표를 직접 보내므로 보관한 이동은 버린다
    fn clear(&mut self) {
        self.pending = None;
    }

    fn take_pending(&mut self) -> Option<MousePosition> {
        if self.pending.is_some() && self.ready() {
            self.last = Some(std::time::Instant::now());
            return self.pending.take();
        }
        None
    }
}

// ─── 클립보드 (CLIPRDR, 텍스트만) ────────────────────────────────────────────

/// 클립보드 백엔드 → 메인 루프 알림
enum ClipEvent {
    Ready,
    RemoteHasText,
    RemoteText(String),
    ServerWantsText,
}

/// IronRDP 클립보드 채널의 콜백을 받아 메인 루프로 넘기는 백엔드
#[derive(Debug)]
struct ClipBackend {
    tx: std::sync::mpsc::Sender<ClipEvent>,
}

ironrdp_core::impl_as_any!(ClipBackend);

impl CliprdrBackend for ClipBackend {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::empty()
    }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {
        let _ = self.tx.send(ClipEvent::Ready);
    }
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        if formats.iter().any(|f| f.id() == ClipboardFormatId::CF_UNICODETEXT) {
            let _ = self.tx.send(ClipEvent::RemoteHasText);
        }
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        if request.format == ClipboardFormatId::CF_UNICODETEXT {
            let _ = self.tx.send(ClipEvent::ServerWantsText);
        }
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if response.is_error() {
            return;
        }
        if let Ok(text) = response.to_unicode_string() {
            let _ = self.tx.send(ClipEvent::RemoteText(text.trim_end_matches('\0').to_string()));
        }
    }
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

/// 바뀐 화면 영역 하나 (left, top, right, bottom — right/bottom은 포함하지 않음)
#[derive(Clone, Copy)]
struct Rect {
    l: u16,
    t: u16,
    r: u16,
    b: u16,
}

impl Rect {
    /// 겹치거나 GAP 픽셀 안으로 가까우면 하나로 합친다
    fn near(&self, o: &Rect) -> bool {
        const GAP: u16 = 32;
        self.l <= o.r.saturating_add(GAP)
            && o.l <= self.r.saturating_add(GAP)
            && self.t <= o.b.saturating_add(GAP)
            && o.t <= self.b.saturating_add(GAP)
    }
    fn union(&self, o: &Rect) -> Rect {
        Rect { l: self.l.min(o.l), t: self.t.min(o.t), r: self.r.max(o.r), b: self.b.max(o.b) }
    }
}

/// 다음 전송 때까지 모아 둔 바뀐 영역들.
/// 예전에는 전부를 큰 사각형 하나로 묶어서, 화면 양 끝이 함께 바뀌면 화면 전체를 보냈다.
/// 지금은 떨어진 곳은 따로 두고 가까운 곳끼리만 합친다.
#[derive(Default)]
struct Dirty {
    rects: Vec<Rect>,
}

impl Dirty {
    /// 조각이 이보다 많아지면 전부 하나로 합친다 (전송 횟수가 너무 늘지 않게)
    const MAX_RECTS: usize = 16;

    fn add(&mut self, l: u16, t: u16, r: u16, b: u16) {
        if r <= l || b <= t {
            return;
        }
        let mut cur = Rect { l, t, r, b };
        // 합친 결과가 다른 조각과 또 가까워질 수 있으므로 더 합칠 게 없을 때까지 반복
        while let Some(i) = self.rects.iter().position(|x| x.near(&cur)) {
            cur = cur.union(&self.rects.swap_remove(i));
        }
        self.rects.push(cur);
        if self.rects.len() > Self::MAX_RECTS {
            let all = self.rects.iter().skip(1).fold(self.rects[0], |a, x| a.union(x));
            self.rects = vec![all];
        }
    }

    fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    fn take(&mut self) -> Vec<Rect> {
        std::mem::take(&mut self.rects)
    }
}

/// 영역의 RGBA 픽셀을 "FRME" 헤더와 함께 프런트로 보낸다. 채널이 닫혔으면 false.
fn send_region(image: &DecodedImage, d: Rect, frame_tx: &mpsc::Sender<Vec<u8>>) -> bool {
    let (iw, ih) = (image.width(), image.height());
    let r = d.r.min(iw);
    let b = d.b.min(ih);
    if r <= d.l || b <= d.t {
        return true;
    }
    let (x, y, w, h) = (d.l, d.t, r - d.l, b - d.t);
    let stride = iw as usize * 4;
    let data = image.data();

    let mut out = Vec::with_capacity(16 + w as usize * h as usize * 4);
    out.extend_from_slice(b"FRME");
    for v in [x, y, w, h, iw, ih] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for row in y..y + h {
        let start = row as usize * stride + x as usize * 4;
        out.extend_from_slice(&data[start..start + w as usize * 4]);
    }
    frame_tx.blocking_send(out).is_ok()
}

/// 커서 모양을 "CURS" + w,h,hotspotX,hotspotY(u16 LE) + RGBA 로 보낸다. 채널이 닫혔으면 false.
fn send_cursor(p: &ironrdp_graphics::pointer::DecodedPointer, frame_tx: &mpsc::Sender<Vec<u8>>) -> bool {
    if p.width == 0 || p.height == 0 || p.bitmap_data.len() < p.width as usize * p.height as usize * 4 {
        return true;
    }
    let mut out = Vec::with_capacity(12 + p.bitmap_data.len());
    out.extend_from_slice(b"CURS");
    for v in [p.width, p.height, p.hotspot_x, p.hotspot_y] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&p.bitmap_data[..p.width as usize * p.height as usize * 4]);
    frame_tx.blocking_send(out).is_ok()
}

// ─── JSON input event → IronRDP Operations ─────────────────────────────────

fn parse_input_event(val: &serde_json::Value, mouse: &mut MouseThrottle) -> Vec<Operation> {
    let ty = val["type"].as_str().unwrap_or("");
    let mut ops = Vec::new();
    let xy = || MousePosition {
        x: val["x"].as_u64().unwrap_or(0) as u16,
        y: val["y"].as_u64().unwrap_or(0) as u16,
    };

    match ty {
        "mouse" => {
            let p = xy();
            if mouse.moved(p) {
                ops.push(Operation::MouseMove(p));
            }
        }
        "mouse_down" | "mouse_up" => {
            let btn = val["button"].as_u64().unwrap_or(0) as u8;
            if let Some(b) = MouseButton::from_web_button(btn) {
                mouse.clear();
                ops.push(Operation::MouseMove(xy()));
                ops.push(if ty == "mouse_down" { Operation::MouseButtonPressed(b) } else { Operation::MouseButtonReleased(b) });
            }
        }
        // 휠: 화면 코드가 Windows 단위(한 칸 = 120, 위로 굴리면 +)로 바꿔서 보낸다
        "wheel" => {
            let units = val["delta"].as_i64().unwrap_or(0).clamp(-1200, 1200) as i16;
            if units != 0 {
                mouse.clear();
                ops.push(Operation::MouseMove(xy()));
                ops.push(Operation::WheelRotations(WheelRotations { is_vertical: true, rotation_units: units }));
            }
        }
        "key" => {
            let code = val["code"].as_str().unwrap_or("");
            let down = val["down"].as_bool().unwrap_or(false);
            if let Some(sc) = web_code_to_scancode(code) {
                if down {
                    ops.push(Operation::KeyPressed(sc));
                } else {
                    ops.push(Operation::KeyReleased(sc));
                }
            }
        }
        _ => {}
    }
    ops
}

/// Map Web KeyboardEvent.code strings to PS/2 scan codes (Set 1).
/// https://developer.mozilla.org/en-US/docs/Web/API/UI_Events/Keyboard_event_code_values
fn web_code_to_scancode(code: &str) -> Option<Scancode> {
    // extended = true means KeyFlags::EXTENDED will be set (0xE0-prefixed scan codes)
    let (extended, sc): (bool, u8) = match code {
        "Escape"        => (false, 0x01),
        "Digit1"        => (false, 0x02),
        "Digit2"        => (false, 0x03),
        "Digit3"        => (false, 0x04),
        "Digit4"        => (false, 0x05),
        "Digit5"        => (false, 0x06),
        "Digit6"        => (false, 0x07),
        "Digit7"        => (false, 0x08),
        "Digit8"        => (false, 0x09),
        "Digit9"        => (false, 0x0A),
        "Digit0"        => (false, 0x0B),
        "Minus"         => (false, 0x0C),
        "Equal"         => (false, 0x0D),
        "Backspace"     => (false, 0x0E),
        "Tab"           => (false, 0x0F),
        "KeyQ"          => (false, 0x10),
        "KeyW"          => (false, 0x11),
        "KeyE"          => (false, 0x12),
        "KeyR"          => (false, 0x13),
        "KeyT"          => (false, 0x14),
        "KeyY"          => (false, 0x15),
        "KeyU"          => (false, 0x16),
        "KeyI"          => (false, 0x17),
        "KeyO"          => (false, 0x18),
        "KeyP"          => (false, 0x19),
        "BracketLeft"   => (false, 0x1A),
        "BracketRight"  => (false, 0x1B),
        "Enter"         => (false, 0x1C),
        "ControlLeft"   => (false, 0x1D),
        "KeyA"          => (false, 0x1E),
        "KeyS"          => (false, 0x1F),
        "KeyD"          => (false, 0x20),
        "KeyF"          => (false, 0x21),
        "KeyG"          => (false, 0x22),
        "KeyH"          => (false, 0x23),
        "KeyJ"          => (false, 0x24),
        "KeyK"          => (false, 0x25),
        "KeyL"          => (false, 0x26),
        "Semicolon"     => (false, 0x27),
        "Quote"         => (false, 0x28),
        "Backquote"     => (false, 0x29),
        "ShiftLeft"     => (false, 0x2A),
        "Backslash"     => (false, 0x2B),
        "KeyZ"          => (false, 0x2C),
        "KeyX"          => (false, 0x2D),
        "KeyC"          => (false, 0x2E),
        "KeyV"          => (false, 0x2F),
        "KeyB"          => (false, 0x30),
        "KeyN"          => (false, 0x31),
        "KeyM"          => (false, 0x32),
        "Comma"         => (false, 0x33),
        "Period"        => (false, 0x34),
        "Slash"         => (false, 0x35),
        "ShiftRight"    => (false, 0x36),
        "NumpadMultiply"=> (false, 0x37),
        "AltLeft"       => (false, 0x38),
        "Space"         => (false, 0x39),
        "CapsLock"      => (false, 0x3A),
        "F1"            => (false, 0x3B),
        "F2"            => (false, 0x3C),
        "F3"            => (false, 0x3D),
        "F4"            => (false, 0x3E),
        "F5"            => (false, 0x3F),
        "F6"            => (false, 0x40),
        "F7"            => (false, 0x41),
        "F8"            => (false, 0x42),
        "F9"            => (false, 0x43),
        "F10"           => (false, 0x44),
        "NumLock"       => (false, 0x45),
        "ScrollLock"    => (false, 0x46),
        "Numpad7"       => (false, 0x47),
        "Numpad8"       => (false, 0x48),
        "Numpad9"       => (false, 0x49),
        "NumpadSubtract"=> (false, 0x4A),
        "Numpad4"       => (false, 0x4B),
        "Numpad5"       => (false, 0x4C),
        "Numpad6"       => (false, 0x4D),
        "NumpadAdd"     => (false, 0x4E),
        "Numpad1"       => (false, 0x4F),
        "Numpad2"       => (false, 0x50),
        "Numpad3"       => (false, 0x51),
        "Numpad0"       => (false, 0x52),
        "NumpadDecimal" => (false, 0x53),
        "F11"           => (false, 0x57),
        "F12"           => (false, 0x58),
        // Extended keys (0xE0 prefix)
        "NumpadEnter"   => (true,  0x1C),
        "ControlRight"  => (true,  0x1D),
        "NumpadDivide"  => (true,  0x35),
        "AltRight"      => (true,  0x38),
        "Home"          => (true,  0x47),
        "ArrowUp"       => (true,  0x48),
        "PageUp"        => (true,  0x49),
        "ArrowLeft"     => (true,  0x4B),
        "ArrowRight"    => (true,  0x4D),
        "End"           => (true,  0x4F),
        "ArrowDown"     => (true,  0x50),
        "PageDown"      => (true,  0x51),
        "Insert"        => (true,  0x52),
        "Delete"        => (true,  0x53),
        "MetaLeft"      => (true,  0x5B),
        "MetaRight"     => (true,  0x5C),
        "ContextMenu"   => (true,  0x5D),
        "PrintScreen"   => (true,  0x37),
        "IntlBackslash" => (false, 0x56),
        "IntlRo"        => (false, 0x73),
        "IntlYen"       => (false, 0x7D),
        // 한/영(Lang1), 한자(Lang2): 한국어 키보드의 전용 키
        "Lang1"         => (false, 0x72),
        "Lang2"         => (false, 0x71),
        _ => return None,
    };
    Some(Scancode::from_u8(extended, sc))
}

// ─── TLS Upgrade ─────────────────────────────────────────────────────────────

type TlsStream = rustls::StreamOwned<
    rustls::ClientConnection,
    TcpStream,
>;

// ─── 서버 인증서 고정 (처음 접속 시 사용자 승인, 이후 바뀌면 경고) ───────────────

fn cert_store_path() -> std::path::PathBuf {
    crate::session::app_config_dir().join("rdp_known_hosts.json")
}

fn load_certs() -> std::collections::HashMap<String, String> {
    std::fs::read_to_string(cert_store_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// 승인 대기 중인 인증서 지문 ("host:port" → 지문)
fn pending_certs() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static P: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

/// SHA-256 지문 "AB:CD:..."
fn cert_fingerprint(der: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(der).iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(":")
}

fn check_cert(host: &str, port: u16, der: &[u8]) -> Result<(), String> {
    let id = format!("{}:{}", host, port);
    let fp = cert_fingerprint(der);
    match load_certs().get(&id) {
        Some(known) if *known == fp => Ok(()),
        Some(_) => {
            pending_certs().lock().unwrap().insert(id, fp.clone());
            Err(format!("RDPCERT_CHANGED|{}|{}|{}", host, port, fp))
        }
        None => {
            pending_certs().lock().unwrap().insert(id, fp.clone());
            Err(format!("RDPCERT_UNKNOWN|{}|{}|{}", host, port, fp))
        }
    }
}

/// 사용자가 확인한 RDP 서버 인증서를 저장
#[tauri::command]
pub fn trust_rdp_cert(host: String, port: u16, fingerprint: String) -> Result<(), String> {
    let id = format!("{}:{}", host, port);
    // 사용자가 본 지문과 지금 대기 중인 지문이 같을 때만 저장 (그사이 다른 접속이 바꿔 놓았으면 거부)
    let fp = {
        let mut pending = pending_certs().lock().unwrap();
        match pending.get(&id) {
            Some(fp) if *fp == fingerprint => pending.remove(&id).unwrap(),
            Some(_) => return Err("The certificate changed while waiting for confirmation — connect again".into()),
            None => return Err("No pending certificate — connect again first".into()),
        }
    };
    let mut certs = load_certs();
    certs.insert(id, fp);
    let text = serde_json::to_string_pretty(&certs).map_err(|e| e.to_string())?;
    crate::session::write_atomic(&cert_store_path(), text.as_bytes()).map_err(|e| format!("Failed to save certificate: {}", e))
}

fn tls_upgrade(stream: TcpStream, server_name: String) -> anyhow::Result<(TlsStream, Vec<u8>, Vec<u8>)> {
    use anyhow::Context as _;

    let mut config = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedCertVerifier::new()))
        .with_no_client_auth();

    config.resumption = rustls::client::Resumption::disabled();
    let config = Arc::new(config);

    let sn: rustls::pki_types::ServerName<'static> = server_name
        .try_into()
        .context("invalid server name for TLS")?;
    let client = rustls::ClientConnection::new(config, sn)?;
    let mut tls_stream = rustls::StreamOwned::new(client, stream);
    tls_stream.flush()?;

    let cert = tls_stream
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .context("no peer certificate")?;

    let pk = extract_public_key(cert)?;
    let der = cert.as_ref().to_vec();
    Ok((tls_stream, pk, der))
}

fn extract_public_key(cert: &[u8]) -> anyhow::Result<Vec<u8>> {
    use anyhow::Context as _;
    use x509_cert::der::Decode as _;
    let cert = x509_cert::Certificate::from_der(cert)?;
    let pk = cert
        .tbs_certificate()
        .subject_public_key_info()
        .subject_public_key
        .as_bytes()
        .context("public key not aligned")?
        .to_owned();
    Ok(pk)
}

// ─── Config Builder ───────────────────────────────────────────────────────────

/// 세션 옵션 → RDP 성능 플래그 (꺼진 효과일수록 화면 전송량이 줄어 덜 끊긴다)
fn performance_flags(o: &RdpOptions) -> PerformanceFlags {
    let mut f = PerformanceFlags::empty();
    if !o.wallpaper {
        f |= PerformanceFlags::DISABLE_WALLPAPER;
    }
    if !o.themes {
        f |= PerformanceFlags::DISABLE_THEMING;
    }
    if !o.animations {
        f |= PerformanceFlags::DISABLE_FULLWINDOWDRAG | PerformanceFlags::DISABLE_MENUANIMATIONS | PerformanceFlags::DISABLE_CURSOR_SHADOW;
    }
    if o.font_smoothing {
        f |= PerformanceFlags::ENABLE_FONT_SMOOTHING;
    }
    f
}

fn build_config(p: &RdpParams) -> connector::Config {
    let domain = p.options.domain.trim();
    connector::Config {
        credentials: Credentials::UsernamePassword { username: p.username.clone(), password: p.password.clone() },
        domain: if domain.is_empty() { None } else { Some(domain.to_string()) },
        // NLA(CredSSP)를 먼저 쓰고, NLA를 끈 서버(xrdp 등)는 TLS 보안으로 접속한다
        enable_tls: true,
        enable_credssp: true,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: 0,
        keyboard_functional_keys_count: 12,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: connector::DesktopSize {
            width: p.width,
            height: p.height,
        },
        // 저대역폭 모드나 RemoteFX를 켜면 RemoteFX 코덱을 알린다 (저대역폭 모드는 손실 압축도 허용).
        // 둘 다 끄면 코덱 없이 예전 비트맵 방식으로 받는다 (오래된 서버와 가장 잘 맞음)
        bitmap: if p.options.low_bandwidth || p.options.remotefx {
            Some(connector::BitmapConfig {
                lossy_compression: p.options.low_bandwidth,
                color_depth: 32,
                codecs: ironrdp_pdu::rdp::capability_sets::client_codecs_capabilities(&[]).unwrap_or_default(),
            })
        } else {
            None
        },
        client_build: 0,
        client_name: "SeonTerm".to_owned(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(),
        #[cfg(target_os = "macos")]
        platform: MajorPlatformType::MACINTOSH,
        #[cfg(target_os = "linux")]
        platform: MajorPlatformType::UNIX,
        #[cfg(windows)]
        platform: MajorPlatformType::WINDOWS,
        enable_server_pointer: true,
        request_data: None,
        autologon: true,
        enable_audio_playback: false,
        // 커서를 내 PC에서 그리면 서버가 보낸 커서 모양만 받아 화면 코드가 CSS 커서로 쓴다
        pointer_software_rendering: !p.options.local_cursor,
        performance_flags: performance_flags(&p.options),
        desktop_scale_factor: 0,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        // IronRDP 0.12+에서 생긴 항목들 (기본값)
        monitor_layout: None,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_standard_rdp_security: false,
        // 저대역폭 모드면 서버에 느린 회선이라고 알리고 RDP 데이터 압축을 요청
        connection_type: if p.options.low_bandwidth { ConnectionType::BroadbandLow } else { ConnectionType::Lan },
        compression_type: if p.options.low_bandwidth { Some(CompressionType::Rdp61) } else { None },
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        enable_audio_capture: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
    }
}

// ─── TLS 인증서 검증 ─────────────────────────────────────────────────────────
// 자체 서명 인증서가 대부분이라 인증서 체인은 확인하지 않고, 지문 고정(check_cert)으로 확인한다.
// 대신 TLS 핸드셰이크 서명은 반드시 검증한다: 서버가 그 인증서의 개인 키를 가졌는지 확인해야
// 진짜 서버의 인증서를 그대로 내미는 중간자를 막을 수 있다.

#[derive(Debug)]
struct PinnedCertVerifier {
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl PinnedCertVerifier {
    fn new() -> Self {
        Self { algs: rustls::crypto::ring::default_provider().signature_verification_algorithms }
    }
}

impl rustls::client::danger::ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
}
