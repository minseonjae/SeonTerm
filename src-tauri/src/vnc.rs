use tokio::net::{TcpListener, TcpStream};
use tauri::{AppHandle, Manager};
use std::collections::HashMap;

// A simple structure to hold the active VNC proxy listener tasks
pub struct VncManager {
    proxies: HashMap<String, tokio::task::JoinHandle<()>>,
}

impl VncManager {
    pub fn new() -> Self {
        Self {
            proxies: HashMap::new(),
        }
    }

    pub fn add_proxy(&mut self, session_id: String, handle: tokio::task::JoinHandle<()>) {
        if let Some(old) = self.proxies.insert(session_id, handle) {
            old.abort();
        }
    }

    pub fn remove_proxy(&mut self, session_id: &str) {
        if let Some(handle) = self.proxies.remove(session_id) {
            handle.abort();
        }
    }
}

/// Start a local WebSocket server that forwards traffic to the remote VNC TCP port.
/// 반환값: 접속할 로컬 포트와 토큰 (ws://127.0.0.1:{port}/{token} 으로만 접속 가능)
#[tauri::command]
pub async fn start_vnc_proxy(
    app: AppHandle,
    session_id: String,
    host: String,
    port: u16,
) -> Result<crate::ws_auth::WsEndpoint, String> {
    dlog!("Starting VNC proxy for session {} to {}:{}", session_id, host, port);

    // Bind to any available local port
    let listener = TcpListener::bind("127.0.0.1:0").await
        .map_err(|e| format!("Failed to bind local port: {}", e))?;

    let local_port = listener.local_addr()
        .map_err(|e| format!("Failed to get local port: {}", e))?.port();

    let target = (host, port);
    let session_id_clone = session_id.clone();
    let token = crate::ws_auth::new_token();
    let token_clone = token.clone();

    let handle = tokio::spawn(async move {
        // 중계 작업을 JoinSet에 모아 둔다. 프록시를 멈추면(이 작업이 abort되면) JoinSet이 버려지면서
        // 이미 맺은 중계 연결도 함께 끝난다.
        let mut relays = tokio::task::JoinSet::new();
        loop {
            // 끝난 중계 작업은 치운다
            while relays.try_join_next().is_some() {}
            match listener.accept().await {
                Ok((client_stream, _)) => {
                    dlog!("VNC Proxy: Accepted local connection for session {}", session_id_clone);

                    let target_clone = target.clone();
                    let sid = session_id_clone.clone();
                    let token = token_clone.clone();

                    relays.spawn(async move {
                        if let Err(e) = handle_proxy_client(client_stream, target_clone, token).await {
                            dlog!("VNC Proxy error for {}: {}", sid, e);
                        }
                    });
                }
                Err(e) => {
                    dlog!("VNC Proxy listener error for {}: {}", session_id_clone, e);
                    break;
                }
            }
        }
    });

    let state = app.state::<crate::AppState>();
    let mut vnc_manager = state.vnc_manager.lock().await;
    vnc_manager.add_proxy(session_id, handle);

    Ok(crate::ws_auth::WsEndpoint { port: local_port, token })
}

#[tauri::command]
pub async fn stop_vnc_proxy(
    app: AppHandle,
    session_id: String,
) -> Result<(), String> {
    dlog!("Stopping VNC proxy for session {}", session_id);
    let state = app.state::<crate::AppState>();
    let mut vnc_manager = state.vnc_manager.lock().await;
    vnc_manager.remove_proxy(&session_id);
    Ok(())
}

async fn handle_proxy_client(
    client_stream: TcpStream,
    (host, port): (String, u16),
    token: String,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use futures_util::{StreamExt, SinkExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::Message;

    // 1. WebSocket 핸드셰이크 (토큰이 맞는 요청만, noVNC의 "binary" 하위 프로토콜 지원)
    //    붙기만 하고 요청을 보내지 않는 연결이 작업을 계속 붙잡지 않게 5초까지만 기다린다
    let mut ws_stream = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        crate::ws_auth::accept(client_stream, &token, true),
    )
    .await
    .map_err(|_| "WebSocket handshake timed out (5s)")??;
    dlog!("VNC Proxy: WebSocket handshake completed");
    let target_addr = format!("{}:{}", host, port);

    // 2. VNC 서버에 TCP 연결 (5초 타임아웃). (host, port)로 넘겨야 IPv6 주소도 된다
    let failure = match tokio::time::timeout(std::time::Duration::from_secs(5), TcpStream::connect((host.as_str(), port))).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(e)) => Err(format!("Cannot connect to {}: {}", target_addr, e)),
        Err(_) => Err(format!("Connection to {} timed out (5s)", target_addr)),
    };
    let target_stream = match failure {
        Ok(s) => s,
        Err(reason) => {
            dlog!("VNC Proxy: {}", reason);
            // 끊긴 이유를 화면에 전한다 (WebSocket 닫기 사유는 123바이트까지)
            let mut short = reason.clone();
            while short.len() > 120 {
                short.pop();
            }
            let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Error,
                reason: short.into(),
            };
            let _ = ws_stream.close(Some(frame)).await;
            return Err(reason.into());
        }
    };
    target_stream.set_nodelay(true).ok();
    dlog!("VNC Proxy: Connected to remote VNC server at {}", target_addr);

    // 3. WebSocket ↔ TCP 양방향 포워딩. 한쪽이 끝나면 다른 쪽도 끝낸다.
    //    (따로 spawn하지 않아야 이 작업이 abort될 때 두 방향 모두 함께 멈춘다)
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let (mut tcp_rx, mut tcp_tx) = target_stream.into_split();

    let client_to_server = async move {
        while let Some(msg) = ws_rx.next().await {
            match msg {
                Ok(Message::Binary(data)) => {
                    if tcp_tx.write_all(&data).await.is_err() {
                        break;
                    }
                }
                Ok(Message::Close(_)) => break,
                Err(_) => break,
                _ => {}
            }
        }
    };

    // ws_tx는 빌려 쓴다: 중계가 끝난 뒤 닫기(Close)를 보내야 한다
    let server_to_client = async {
        // 큰 화면 갱신을 적은 WebSocket 프레임으로 보내도록 넉넉하게
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match tcp_rx.read(&mut buf).await {
                Ok(n) if n > 0 => {
                    if ws_tx.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() {
                        break;
                    }
                }
                _ => break,
            }
        }
    };

    tokio::select! {
        _ = client_to_server => {}
        _ = server_to_client => {}
    }
    // 서버 쪽 TCP가 끊겨 끝난 경우에도 화면 쪽에 정상 종료(Close)를 알린다.
    // 화면 쪽이 이미 떠났으면 실패하므로 결과는 보지 않고, 오래 붙잡지 않게 2초까지만 기다린다
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), ws_tx.close()).await;
    dlog!("VNC Proxy: Connection closed for {}", target_addr);
    Ok(())
}
