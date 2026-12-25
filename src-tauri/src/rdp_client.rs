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
    ClipboardFormat, ClipboardFormatId, ClipboardFormatName, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FileDescriptor, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp_cliprdr::CliprdrClient;

use crate::rdp_clipfile::{self as clipfile, Download, LocalLists, RemoteList, Served, Step};
use crate::system::clipboard_serial;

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
                // 붙기만 하고 요청을 보내지 않는 연결이 진짜 화면 연결을 막지 않게 핸드셰이크는 5초까지만 기다린다
                match tokio::time::timeout(Duration::from_secs(5), crate::ws_auth::accept(tcp, &expected, false)).await {
                    Ok(Ok(ws)) => {
                        rdp_log!("[RDP] Frontend connected from {addr}");
                        return Some(ws);
                    }
                    Ok(Err(e)) => rdp_log!("[RDP] Rejected local connection from {addr}: {e}"),
                    Err(_) => rdp_log!("[RDP] Local connection from {addr} did not finish the WebSocket handshake in 5s"),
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
                break;
            }
            let msg = if frame.starts_with(b"{") {
                // JSON은 문자열에서 만든 바이트라 그대로 되돌린다 (복사 없음). 혹시 UTF-8이 아니면 예전처럼 바꿔서 보낸다
                let text = String::from_utf8(frame).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                Message::Text(text.into())
            } else {
                Message::Binary(frame.into())
            };
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
        // RDP 스레드가 비정상 종료하면 "__CLOSED__" 없이 채널만 닫힌다. 그때도 화면이 "연결 중"에 멈추지 않게 닫는다
        let _ = ws_tx.send(Message::Close(None)).await;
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

    // 접속 도중 탭이 닫혔는지: 화면 연결(WebSocket)이 끊기면 frame_tx의 받는 쪽이 버려진다.
    // 단계 사이마다 확인해, 닫힌 탭을 위해 서버 로그인(비밀번호 전송)까지 가지 않게 한다
    let tab_gone = || {
        let gone = frame_tx.is_closed();
        if gone {
            rdp_log!("[RDP] Frontend went away during connect; giving up");
        }
        gone
    };

    // 1. TCP connect  ─────────────────────────────────────────────────────────
    // DNS 결과를 차례로 시도한다 (IPv6 주소가 먼저 와도 닿지 않으면 IPv4로 넘어감)
    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs()?.collect();
    let mut last_err = None;
    let mut tcp = None;
    for addr in &addrs {
        if tab_gone() {
            return Ok(());
        }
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
        // 시도한 주소가 하나도 없음 (DNS 결과가 비어 있음)
        (None, None) => anyhow::bail!("DNS resolution failed"),
    };
    if tab_gone() {
        return Ok(());
    }
    let addr = tcp.peer_addr()?;
    tcp.set_nodelay(true).ok();
    rdp_log!("[RDP] TCP connected to {addr}");
    tcp.set_read_timeout(Some(Duration::from_secs(30)))?;

    let client_addr = tcp.local_addr()?;
    let mut framed = ironrdp_blocking::Framed::new(tcp);
    // 클립보드 채널(CLIPRDR) 연결: 백엔드가 보내는 알림은 clip_rx로 받아 메인 루프에서 처리
    let (clip_tx, clip_rx) = std::sync::mpsc::channel::<ClipEvent>();
    let mut connector = ClientConnector::new(config, client_addr)
        .with_static_channel(CliprdrClient::new(Box::new(ClipBackend { tx: clip_tx, lists: LocalLists::default(), pastes: Default::default() })));

    // 2. Begin (pre-TLS handshake)  ───────────────────────────────────────────
    rdp_log!("[RDP] Starting connect_begin...");
    let should_upgrade =
        ironrdp_blocking::connect_begin(&mut framed, &mut connector).context("connect_begin")?;
    rdp_log!("[RDP] connect_begin completed");
    if tab_gone() {
        return Ok(());
    }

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
    if tab_gone() {
        return Ok(());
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
    // tls_framed를 새로 만들지 않는다: 서버가 접속 마무리에 이어 바로 보낸 데이터가 이미 버퍼에 들어 있을 수 있다
    tls_framed.get_inner().0.get_ref().set_read_timeout(Some(std::time::Duration::from_millis(10))).ok();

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
    // 파일 복사: 원격에서 복사한 파일 목록(받기 전), 진행 중인 받기
    let mut remote_files: Option<Arc<RemoteList>> = None;
    let mut download: Option<Download> = None;
    // 받은 파일을 내 PC 클립보드에 올린 직후의 일련번호. 이 값 그대로면 사용자가 복사한 것이 아니므로 원격에 되돌려 알리지 않는다
    let mut placed: Option<i64> = None;
    // 내 PC 파일 알림을 미뤄 둠 (채널 준비 전이거나 받는 중이라서)
    let mut offer_pending = false;
    // 받기를 시작할 때의 클립보드 일련번호 (받는 중에 무엇이든 새로 복사했으면 다 받아도 클립보드를 덮어쓰지 않는다)
    let mut dl_serial: i64 = 0;
    let mut last_progress = std::time::Instant::now();
    let mut last_clip_timeouts = std::time::Instant::now();

    'main: loop {
        // 5a. Drain pending input events from frontend  ─────
        loop {
            match input_rx.try_recv() {
                Ok(raw) => {
                    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) else { continue };
                    // 내 PC 클립보드 → 원격: 텍스트가 있다고 서버에 알린다 (서버가 실제 내용은 나중에 요청)
                    if val["type"] == "clipboard" {
                        local_clip = val["text"].as_str().unwrap_or_default().to_string();
                        // 텍스트를 새로 복사했으므로 미뤄 둔 파일 알림은 버린다
                        offer_pending = false;
                        // 원격 클립보드가 내 텍스트로 바뀌므로 받기 전인 원격 파일 목록은 내린다
                        if remote_files.take().is_some() {
                            send_json(&frame_tx, serde_json::json!({ "type": "clip_files_gone" }));
                        }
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
                    // 내 PC 클립보드에 파일이 있음 → 파일 목록을 원격에 알린다 (내용은 원격이 붙여넣을 때 요청)
                    if val["type"] == "clipboard_files" {
                        // 받는 중에 알리면 원격 클립보드가 바뀌어 받던 파일의 잠금이 풀린다 → 받기가 끝날 때까지 미룬다
                        if download.is_some() {
                            offer_pending = true;
                            continue;
                        }
                        match offer_local_files(&mut active_stage, &mut tls_framed, &frame_tx, placed) {
                            Offer::Lost => break 'main,
                            Offer::Sent => drop_remote_list(&mut remote_files, &frame_tx),
                            Offer::NotReady => offer_pending = true,
                            Offer::Skipped => {}
                        }
                        continue;
                    }
                    // 원격에서 복사한 파일을 내 PC로 받기 시작
                    if val["type"] == "clipboard_fetch" {
                        if download.is_none() {
                            if remote_files.is_none() {
                                // 그사이 원격 클립보드가 바뀌어 받을 목록이 없음 → 화면의 진행 표시를 풀어 준다
                                send_json(&frame_tx, serde_json::json!({ "type": "clip_failed", "message": "RDP_CLIP_NOTHING" }));
                            }
                            if let Some(list) = remote_files.clone() {
                                let stamp = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis())
                                    .unwrap_or_default();
                                match Download::start(list, stamp) {
                                    Ok(mut dl) => {
                                        dl_serial = clipboard_serial();
                                        let step = dl.next();
                                        download = Some(dl);
                                        if !handle_step(step, &mut download, &mut placed, dl_serial, &mut active_stage, &mut tls_framed, &frame_tx) {
                                            break 'main;
                                        }
                                        if !flush_pending_offer(&mut offer_pending, &download, &mut active_stage, &mut tls_framed, &frame_tx, placed, &mut remote_files) {
                                            break 'main;
                                        }
                                    }
                                    Err(e) => send_json(&frame_tx, serde_json::json!({ "type": "clip_failed", "message": e })),
                                }
                            }
                        }
                        continue;
                    }
                    // 받기 취소
                    if val["type"] == "clipboard_cancel" {
                        if let Some(dl) = download.take() {
                            dl.abort();
                        }
                        send_json(&frame_tx, serde_json::json!({ "type": "clip_cancelled" }));
                        if !flush_pending_offer(&mut offer_pending, &download, &mut active_stage, &mut tls_framed, &frame_tx, placed, &mut remote_files) {
                            break 'main;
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
                    .and_then(|c| paste_tracked(c, ClipboardFormatId::CF_UNICODETEXT, true)),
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
                // 채널 초기화: 첫 initiate_copy가 초기화 묶음을 보낸다. 내 PC 텍스트가 없어도 빈 목록으로 반드시 보낸다
                // (안 보내면 채널이 열리지 않아 양방향 복사가 모두 멈춤)
                ClipEvent::Ready => {
                    let formats = if local_clip.is_empty() {
                        Vec::new()
                    } else {
                        vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]
                    };
                    active_stage
                        .get_svc_processor_mut::<CliprdrClient>()
                        .and_then(|c| c.initiate_copy(&formats).ok())
                }
                // 채널이 열림 → 준비 전에 들어온 파일 알림이 있으면 이제 보낸다
                ClipEvent::Opened => {
                    if offer_pending && download.is_none() {
                        offer_pending = false;
                        match offer_local_files(&mut active_stage, &mut tls_framed, &frame_tx, placed) {
                            Offer::Lost => break 'main,
                            Offer::Sent => drop_remote_list(&mut remote_files, &frame_tx),
                            Offer::NotReady => offer_pending = true,
                            Offer::Skipped => {}
                        }
                    }
                    None
                }
                // 원격이 파일을 복사함 → 파일 목록(이름·크기)만 먼저 받는다.
                // 원격 클립보드는 이미 바뀌었으므로 예전 목록의 받기 안내는 지금 내린다
                // (새 목록을 못 받아도 예전 것이 남아 엉뚱한 파일을 받으려 하지 않게). 받는 중인 것은 그대로 계속된다
                ClipEvent::RemoteHasFiles(format) => {
                    drop_remote_list(&mut remote_files, &frame_tx);
                    active_stage
                        .get_svc_processor_mut::<CliprdrClient>()
                        .and_then(|c| paste_tracked(c, format, false))
                }
                ClipEvent::RemoteNoFiles => {
                    if remote_files.take().is_some() {
                        send_json(&frame_tx, serde_json::json!({ "type": "clip_files_gone" }));
                    }
                    None
                }
                // 파일 목록 도착 → 화면에 "받기" 안내
                ClipEvent::RemoteFiles(list) => {
                    if !list.files.is_empty() {
                        let (names, total, unknown) = list.summary();
                        send_json(
                            &frame_tx,
                            serde_json::json!({ "type": "clip_files", "names": names, "count": names.len(), "total": total, "unknown": unknown }),
                        );
                        let mixed = download.as_ref().and_then(|dl| dl.replaced_by(&list));
                        remote_files = Some(Arc::new(list));
                        if let Some(name) = mixed {
                            let step = Err(format!("RDP_CLIP_REMOTE_FAILED|{name}"));
                            if !handle_step(step, &mut download, &mut placed, dl_serial, &mut active_stage, &mut tls_framed, &frame_tx) {
                                break 'main;
                            }
                            if !flush_pending_offer(&mut offer_pending, &download, &mut active_stage, &mut tls_framed, &frame_tx, placed, &mut remote_files) {
                                break 'main;
                            }
                        }
                    }
                    None
                }
                // 원격이 내 PC 파일 크기·내용을 요청 → 읽어서 답한다 (원격에 알린 목록 안의 번호만)
                ClipEvent::FileRequest(req) => {
                    let served = active_stage
                        .get_svc_processor::<CliprdrClient>()
                        .and_then(|c| c.downcast_backend::<ClipBackend>())
                        .map(|b| clipfile::serve(b.lists.for_request(req.data_id), &req));
                    let response = match served {
                        Some(Ok(Served::Size(n))) => FileContentsResponse::new_size_response(req.stream_id, n),
                        Some(Ok(Served::Data(d))) => FileContentsResponse::new_data_response(req.stream_id, d),
                        Some(Err(e)) => {
                            rdp_log!("[RDP] clipboard file request failed: {e}");
                            FileContentsResponse::new_error(req.stream_id)
                        }
                        None => FileContentsResponse::new_error(req.stream_id),
                    };
                    active_stage
                        .get_svc_processor::<CliprdrClient>()
                        .and_then(|c| c.submit_file_contents(response).ok())
                }
                // 받던 원격 파일의 크기·내용 도착 → 쓰고 다음 조각 요청
                ClipEvent::FileResponse { stream_id, data } => {
                    let step = download.as_mut().and_then(|dl| dl.on_response(stream_id, data.as_deref()));
                    if let Some(step) = step {
                        if !handle_step(step, &mut download, &mut placed, dl_serial, &mut active_stage, &mut tls_framed, &frame_tx) {
                            break 'main;
                        }
                        if !flush_pending_offer(&mut offer_pending, &download, &mut active_stage, &mut tls_framed, &frame_tx, placed, &mut remote_files) {
                            break 'main;
                        }
                        if let Some(dl) = &download {
                            if last_progress.elapsed() >= Duration::from_millis(200) {
                                last_progress = std::time::Instant::now();
                                send_json(
                                    &frame_tx,
                                    serde_json::json!({
                                        "type": "clip_progress",
                                        "done": dl.done, "total": dl.total,
                                        "files_done": dl.files_done, "files_total": dl.files_total,
                                    }),
                                );
                            }
                        }
                    }
                    None
                }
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

        // 5e. 클립보드 잠금 시간 초과 정리 (1초마다)  ─────
        if last_clip_timeouts.elapsed() >= Duration::from_secs(1) {
            last_clip_timeouts = std::time::Instant::now();
            if !clip_send(&mut active_stage, &mut tls_framed, |c| c.drive_timeouts()) {
                break 'main;
            }
        }
    }

    // 끊기면 받던 파일은 지운다
    if let Some(dl) = download.take() {
        dl.abort();
    }

    rdp_log!("[RDP] Session ended");
    Ok(())
}

/// JSON 알림을 화면 코드로 보낸다
fn send_json(frame_tx: &mpsc::Sender<Vec<u8>>, v: serde_json::Value) {
    let _ = frame_tx.blocking_send(v.to_string().into_bytes());
}

/// 클립보드 채널 메시지를 만들어 서버로 보낸다. 연결이 끊겨 쓰지 못하면 false
fn clip_send(
    stage: &mut ironrdp_session::ActiveStage,
    framed: &mut TlsFramed,
    f: impl FnOnce(&mut CliprdrClient) -> ironrdp_pdu::PduResult<ironrdp_cliprdr::CliprdrSvcMessages<ironrdp_cliprdr::Client>>,
) -> bool {
    let Some(c) = stage.get_svc_processor_mut::<CliprdrClient>() else { return true };
    let msgs = match f(c) {
        Ok(m) => m,
        Err(e) => {
            rdp_log!("[RDP] clipboard error: {e}");
            return true;
        }
    };
    match stage.process_svc_processor_messages(msgs) {
        Ok(frame) => framed.write_all(&frame).is_ok(),
        Err(e) => {
            rdp_log!("[RDP] clipboard message error: {:?}", e);
            true
        }
    }
}

/// 원격에 붙여넣기(형식 데이터)를 요청하고, 응답을 가릴 수 있게 요청 순서를 기록한다.
/// 요청 전에 기록해야 ironrdp가 요청을 못 보내고 바로 실패 응답을 줄 때도 그 기록이 꺼내진다
fn paste_tracked(
    c: &mut CliprdrClient,
    format: ClipboardFormatId,
    is_text: bool,
) -> Option<ironrdp_cliprdr::CliprdrSvcMessages<ironrdp_cliprdr::Client>> {
    if let Some(b) = c.downcast_backend_mut::<ClipBackend>() {
        b.pastes.push_back(is_text);
    }
    match c.initiate_paste(format) {
        Ok(m) => Some(m),
        Err(_) => {
            if let Some(b) = c.downcast_backend_mut::<ClipBackend>() {
                b.pastes.pop_back();
            }
            None
        }
    }
}

/// 내 PC 파일 알림 결과
enum Offer {
    /// 원격에 알렸다 (원격 클립보드가 내 파일로 바뀜)
    Sent,
    /// 알릴 것이 없거나 알리지 않기로 함
    Skipped,
    /// 클립보드 채널이 아직 열리지 않음 → 열리면 다시
    NotReady,
    /// 연결이 끊김
    Lost,
}

/// 원격 클립보드가 바뀌었으니 받기 전인 원격 파일 목록을 내린다
fn drop_remote_list(remote_files: &mut Option<Arc<RemoteList>>, frame_tx: &mpsc::Sender<Vec<u8>>) {
    if remote_files.take().is_some() {
        send_json(frame_tx, serde_json::json!({ "type": "clip_files_gone" }));
    }
}

/// 받기가 끝났으면 미뤄 둔 내 PC 파일 알림을 보낸다. 연결이 끊기면 false
fn flush_pending_offer(
    pending: &mut bool,
    download: &Option<Download>,
    stage: &mut ironrdp_session::ActiveStage,
    framed: &mut TlsFramed,
    frame_tx: &mpsc::Sender<Vec<u8>>,
    placed: Option<i64>,
    remote_files: &mut Option<Arc<RemoteList>>,
) -> bool {
    if !*pending || download.is_some() {
        return true;
    }
    *pending = false;
    match offer_local_files(stage, framed, frame_tx, placed) {
        Offer::Lost => return false,
        Offer::Sent => drop_remote_list(remote_files, frame_tx),
        Offer::NotReady => *pending = true,
        Offer::Skipped => {}
    }
    true
}

/// 내 PC 클립보드의 파일·폴더를 원격에 알린다. 원격에서 받아 올려 둔 파일이면 되돌려 알리지 않는다
fn offer_local_files(
    stage: &mut ironrdp_session::ActiveStage,
    framed: &mut TlsFramed,
    frame_tx: &mpsc::Sender<Vec<u8>>,
    placed: Option<i64>,
) -> Offer {
    if !stage.get_svc_processor_mut::<CliprdrClient>().is_some_and(|c| c.is_ready()) {
        return Offer::NotReady;
    }
    if placed == Some(clipboard_serial()) {
        return Offer::Skipped;
    }
    let paths = arboard::Clipboard::new().and_then(|mut c| c.get().file_list()).unwrap_or_default();
    if paths.is_empty() {
        return Offer::Skipped;
    }
    let (descs, list) = match clipfile::build_local_list(&paths) {
        Ok(v) => v,
        Err(e) => {
            send_json(frame_tx, serde_json::json!({ "type": "clip_failed", "message": e }));
            return Offer::Skipped;
        }
    };
    if descs.is_empty() {
        return Offer::Skipped;
    }
    if let Some(b) = stage
        .get_svc_processor_mut::<CliprdrClient>()
        .and_then(|c| c.downcast_backend_mut::<ClipBackend>())
    {
        b.lists.current = Arc::new(list);
    }
    let mut unsupported = false;
    let ok = clip_send(stage, framed, |c| {
        let r = c.initiate_file_copy(descs);
        unsupported = r.is_err();
        r
    });
    if !ok {
        return Offer::Lost;
    }
    if unsupported {
        send_json(frame_tx, serde_json::json!({ "type": "clip_failed", "message": "RDP_CLIP_UNSUPPORTED" }));
        return Offer::Skipped;
    }
    Offer::Sent
}

/// 받기 한 단계 처리: 다음 요청을 보내거나, 다 받았으면 다운로드 폴더로 옮기고 내 PC 클립보드에도 올린다
#[allow(clippy::too_many_arguments)]
fn handle_step(
    step: Result<Step, String>,
    download: &mut Option<Download>,
    placed: &mut Option<i64>,
    // 받기를 시작할 때의 클립보드 일련번호
    dl_serial: i64,
    stage: &mut ironrdp_session::ActiveStage,
    framed: &mut TlsFramed,
    frame_tx: &mpsc::Sender<Vec<u8>>,
) -> bool {
    match step {
        Ok(Step::Request(req)) => clip_send(stage, framed, |c| c.request_file_contents(req)),
        Ok(Step::Finished) => {
            let Some(dl) = download.take() else { return true };
            let (files, missed) = match dl.finish() {
                Ok(r) => r,
                Err(e) => {
                    send_json(frame_tx, serde_json::json!({ "type": "clip_failed", "message": e }));
                    return true;
                }
            };
            // 받는 중에 새로 복사한 것이 있으면 클립보드는 그대로 둔다. 파일은 이미 다운로드 폴더에 있다
            let mut serial = None;
            if !files.is_empty() && clipboard_serial() == dl_serial {
                let set = arboard::Clipboard::new().and_then(|mut c| {
                    // Windows는 비우지 않으면 예전 형식(이전에 복사한 다른 내용)이 함께 남는다
                    #[cfg(windows)]
                    c.clear()?;
                    c.set().file_list(&files)
                });
                match set {
                    Ok(()) => serial = Some(clipboard_serial()),
                    Err(e) => rdp_log!("[RDP] clipboard set failed: {e}"),
                }
            }
            if serial.is_some() {
                *placed = serial;
            }
            send_json(
                frame_tx,
                serde_json::json!({
                    "type": "clip_done", "count": files.len(), "serial": serial,
                    // 저장하지 못한 항목 수와 그 가운데 몇 개의 이름
                    "missed": missed.len(), "missed_names": missed.iter().take(3).collect::<Vec<_>>(),
                }),
            );
            true
        }
        Err(e) => {
            if let Some(dl) = download.take() {
                dl.abort();
            }
            send_json(frame_tx, serde_json::json!({ "type": "clip_failed", "message": e }));
            true
        }
    }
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

// ─── 클립보드 (CLIPRDR: 텍스트와 파일) ───────────────────────────────────────

/// 클립보드 백엔드 → 메인 루프 알림
enum ClipEvent {
    /// 서버가 클립보드 채널을 열자고 함 (MonitorReady) → 초기화 묶음을 보내야 한다
    Ready,
    /// 초기화가 끝나 채널을 쓸 수 있음
    Opened,
    RemoteHasText,
    /// 원격이 파일을 복사함 (파일 목록 형식 번호)
    RemoteHasFiles(ClipboardFormatId),
    /// 원격 클립보드가 파일이 아닌 것으로 바뀜 (받기 안내를 내린다)
    RemoteNoFiles,
    RemoteText(String),
    /// 원격 파일 목록 도착 (이름·크기 등, 내용은 아직 안 받음)
    RemoteFiles(RemoteList),
    ServerWantsText,
    /// 원격이 붙여넣으면서 내 PC 파일의 크기·내용을 요청함
    FileRequest(FileContentsRequest),
    /// 내가 요청한 원격 파일 크기·내용 도착 (None이면 실패)
    FileResponse { stream_id: u32, data: Option<Vec<u8>> },
}

/// IronRDP 클립보드 채널의 콜백을 받아 메인 루프로 넘기는 백엔드
#[derive(Debug)]
struct ClipBackend {
    tx: std::sync::mpsc::Sender<ClipEvent>,
    /// 원격에 알린 내 PC 파일 목록 (번호 → 경로). 원격이 잠근(lock) 시점의 목록도 따로 둔다
    lists: LocalLists,
    /// 원격에 요청한 붙여넣기 순서 (true = 텍스트, false = 파일 목록). 응답이 어느 요청의 것인지 가린다
    pastes: std::collections::VecDeque<bool>,
}

ironrdp_core::impl_as_any!(ClipBackend);

impl CliprdrBackend for ClipBackend {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        // 파일 복사(파일 스트림)와 잠금. 경로 없는 이름만 주고받는다
        ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
            | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
    }
    fn on_ready(&mut self) {
        let _ = self.tx.send(ClipEvent::Opened);
    }
    fn on_request_format_list(&mut self) {
        let _ = self.tx.send(ClipEvent::Ready);
    }
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        match formats.iter().find(|f| f.name() == Some(&ClipboardFormatName::FILE_LIST)) {
            Some(f) => {
                let _ = self.tx.send(ClipEvent::RemoteHasFiles(f.id()));
            }
            None => {
                let _ = self.tx.send(ClipEvent::RemoteNoFiles);
            }
        }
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
        // 텍스트를 요청한 응답만 텍스트로 쓴다 (파일 목록 해석에 실패한 응답이 여기로 오면 버림)
        let was_text = self.pastes.pop_front().unwrap_or(true);
        if response.is_error() || !was_text {
            return;
        }
        if let Ok(text) = response.to_unicode_string() {
            let _ = self.tx.send(ClipEvent::RemoteText(text.trim_end_matches('\0').to_string()));
        }
    }
    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        let _ = self.tx.send(ClipEvent::FileRequest(request));
    }
    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        let data = (!response.is_error()).then(|| response.data().to_vec());
        let _ = self.tx.send(ClipEvent::FileResponse { stream_id: response.stream_id(), data });
    }
    fn on_lock(&mut self, id: LockDataId) {
        // 원격이 붙여넣는 동안 내 PC 클립보드가 바뀌어도 그때 목록으로 답한다 (잠금은 ironrdp가 개수를 제한함)
        // 목록은 복제하지 않고 함께 쓴다 (새로 알릴 때는 current를 통째로 바꾸므로 스냅샷은 그대로 남는다)
        let snapshot = Arc::clone(&self.lists.current);
        self.lists.locked.insert(id.0, snapshot);
    }
    fn on_unlock(&mut self, id: LockDataId) {
        self.lists.locked.remove(&id.0);
    }
    fn on_remote_file_list(&mut self, files: &[FileDescriptor], clip_data_id: Option<u32>) {
        self.pastes.pop_front();
        let _ = self.tx.send(ClipEvent::RemoteFiles(RemoteList { files: files.to_vec(), clip_data_id }));
    }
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
// 저장·비교·승인 대기와 TLS 서명 검증은 cert_pin 모듈에 있다 (FTPS와 공용, 저장 파일은 따로)

fn check_cert(host: &str, port: u16, der: &[u8]) -> Result<(), String> {
    crate::cert_pin::check(crate::cert_pin::PinKind::Rdp, host, port, &crate::cert_pin::fingerprint(der))
}

/// 사용자가 확인한 RDP 서버 인증서를 저장
#[tauri::command]
pub fn trust_rdp_cert(host: String, port: u16, fingerprint: String) -> Result<(), String> {
    crate::cert_pin::trust(crate::cert_pin::PinKind::Rdp, &host, port, &fingerprint)
}

fn tls_upgrade(stream: TcpStream, server_name: String) -> anyhow::Result<(TlsStream, Vec<u8>, Vec<u8>)> {
    use anyhow::Context as _;

    let mut config = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(crate::cert_pin::PinnedCertVerifier::new()))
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
