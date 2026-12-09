//! RDP·VNC 중계용 로컬 WebSocket의 접속 확인.
//!
//! 중계 포트는 127.0.0.1에만 열리지만, 같은 PC의 다른 프로그램이나 브라우저 페이지도
//! 그 포트로 붙을 수 있다. 그래서 접속마다 무작위 토큰을 만들어 화면 코드에만 알려 주고,
//! WebSocket 주소 경로가 "/<토큰>"인 연결만 받아들인다.

use serde::Serialize;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::WebSocketStream;

/// 화면 코드에 돌려주는 접속 정보: ws://127.0.0.1:{port}/{token}
#[derive(Serialize)]
pub struct WsEndpoint {
    pub port: u16,
    pub token: String,
}

/// 추측할 수 없는 토큰 (uuid v4 = 운영체제 난수 122비트)
pub fn new_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// 경로가 "/<token>"인 WebSocket 요청만 받아들인다.
/// `binary_protocol`이 참이면 클라이언트가 "binary" 하위 프로토콜을 요청했을 때 응답에 넣는다 (noVNC용).
pub async fn accept(
    tcp: TcpStream,
    token: &str,
    binary_protocol: bool,
) -> Result<WebSocketStream<TcpStream>, tokio_tungstenite::tungstenite::Error> {
    let expected = format!("/{token}");
    tokio_tungstenite::accept_hdr_async(tcp, move |req: &Request, mut resp: Response| {
        if req.uri().path() != expected {
            let mut e = ErrorResponse::new(Some("forbidden".into()));
            *e.status_mut() = StatusCode::FORBIDDEN;
            return Err(e);
        }
        if binary_protocol {
            let wants_binary = req
                .headers()
                .get("Sec-WebSocket-Protocol")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(',').any(|p| p.trim() == "binary"));
            if wants_binary {
                resp.headers_mut()
                    .insert("Sec-WebSocket-Protocol", HeaderValue::from_static("binary"));
            }
        }
        Ok(resp)
    })
    .await
}
