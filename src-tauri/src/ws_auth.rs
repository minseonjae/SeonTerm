//! RDP·VNC 중계용 로컬 WebSocket의 접속 확인.
//!
//! 중계 포트는 127.0.0.1에만 열리지만, 같은 PC의 다른 프로그램이나 브라우저 페이지도
//! 그 포트로 붙을 수 있다. 그래서 접속마다 무작위 토큰을 만들어 화면 코드에만 알려 주고,
//! WebSocket 주소 경로가 "/<토큰>"인 연결만 받아들인다.

use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::WebSocketStream;

/// 화면 코드에 돌려주는 접속 정보: ws://127.0.0.1:{port}/{token}
#[derive(Serialize)]
pub struct WsEndpoint {
    pub port: u16,
    pub token: String,
}

/// 비어 있는 로컬 포트를 열고, 추측할 수 없는 토큰(uuid v4 = 운영체제 난수 122비트)을 만든다
pub async fn listen() -> Result<(TcpListener, WsEndpoint), String> {
    let fail = |e| format!("Failed to bind local port: {e}");
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(fail)?;
    let port = listener.local_addr().map_err(fail)?.port();
    Ok((listener, WsEndpoint { port, token: uuid::Uuid::new_v4().simple().to_string() }))
}

/// 경로가 "/<token>"인 WebSocket 요청만 받아들인다
#[allow(clippy::result_large_err)] // 오류의 모양은 라이브러리가 정한 것이다
pub async fn accept(tcp: TcpStream, token: &str) -> Result<WebSocketStream<TcpStream>, tokio_tungstenite::tungstenite::Error> {
    // 작은 화면 조각을 잇달아 보낼 때 앞 조각의 응답을 기다렸다 보내지 않게 한다 (원격 서버 쪽 연결과 같게)
    let _ = tcp.set_nodelay(true);
    let expected = format!("/{token}");
    let check = move |req: &Request, resp: Response| {
        if req.uri().path() == expected {
            return Ok(resp);
        }
        let mut e = ErrorResponse::new(Some("forbidden".into()));
        *e.status_mut() = StatusCode::FORBIDDEN;
        Err(e)
    };
    // 토큰이 맞는 우리 화면하고만 주고받으므로 크기는 제한하지 않는다 (기본은 프레임 16MiB, 메시지 64MiB까지라
    // 내 PC에서 그보다 큰 글을 복사해 두고 RDP 화면에 들어가면 연결이 끊긴다)
    let config = WebSocketConfig::default().max_message_size(None).max_frame_size(None);
    tokio_tungstenite::accept_hdr_async_with_config(tcp, check, Some(config)).await
}
