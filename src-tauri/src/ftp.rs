//! FTP/FTPS 파일 브라우저 백엔드
//!
//! - SFTP 탭과 같은 화면을 쓴다: 목록·전송·삭제 등은 sftp.rs의 명령이 세션 id로 FTP 연결을 찾아 여기로 넘긴다
//! - suppaftp는 동기 라이브러리라 모든 입출력을 spawn_blocking에서 한다
//! - 세션마다 제어 연결 하나(목록·폴더 만들기·이름 바꾸기·삭제·권한)를 두고,
//!   받기·올리기는 전송마다 새 연결을 열어서 전송 중에도 폴더 탐색이 멈추지 않게 한다
//!   (서버가 동시 접속을 막아 새 연결이 안 되면 제어 연결로 전송)
//! - FTPS 인증서는 RDP와 같은 방식으로 고정한다 (cert_pin, 저장 파일은 ftp_known_hosts.json)
//! - 암묵적 FTPS: suppaftp의 connect_secure_implicit_with_stream을 쓴다 (기능 플래그 deprecated 필요 — 라이브러리가
//!   암묵적 방식을 권장하지 않는다는 뜻일 뿐 동작은 정식). 로그인 전에 PBSZ 0 / PROT P를 직접 보낸다.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use suppaftp::list::ListParser;
use suppaftp::types::{FileType, Response};
use suppaftp::{FtpError, FtpResult, ImplFtpStream, Mode, Status};
use tauri::Manager;

use crate::cert_pin::{self, PinKind, PinnedCertVerifier};
use crate::local_fs::blocking;
use crate::sftp::{
    cancellable, check_existing, create_part_blocking, file_name, format_permissions, format_time, is_cancelled, join, local_target, none_exists, not_cancelled, safe_local_name,
    split_parent, CaseTwins, FileEntry, RemoteItem, Tracker, TransferResult, Tree, Turn, CANCELLED, CHUNK, LOST,
};
use crate::AppState;

/// 접속(TCP 연결) 제한 시간
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 읽기·쓰기 제한 시간 (서버가 응답하지 않으면 이 시간 뒤에 실패)
const IO_TIMEOUT: Duration = Duration::from_secs(30);

type Ftp = ImplFtpStream<TlsSock>;

// ─── 연결 관리 ───────────────────────────────────────────────────────────────

/// 화면에서 받는 접속 정보
#[derive(Clone, Deserialize)]
pub struct FtpConnectOpts {
    pub host: String,
    pub port: u16,
    /// 비우면 anonymous
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    /// "" 또는 "none"(암호화 안 함), "explicit"(AUTH TLS), "implicit"(암묵적 TLS)
    #[serde(default)]
    pub security: String,
    /// 액티브 모드 (기본은 패시브)
    #[serde(default)]
    pub active: bool,
}

impl FtpConnectOpts {
    fn security_label(&self) -> &'static str {
        match self.security.as_str() {
            "explicit" => "explicit TLS",
            "implicit" => "implicit TLS",
            _ => "plain",
        }
    }
}

/// 연결 하나와 그 연결에서 알아낸 서버 특성
pub(crate) struct Client {
    ftp: Ftp,
    /// 어느 서버인지 (Turn)
    server: String,
    /// 패시브에서 EPSV를 쓰는지 (서버가 거절하면 PASV로 바꾼다)
    epsv: bool,
    /// MLSD로 목록을 읽는지 (FEAT에 MLST가 있을 때)
    mlsd: bool,
    /// LIST -a를 쓰는지 (거절하면 그냥 LIST)
    list_a: bool,
    /// 파일의 수정 시각을 알려 주는지 (FEAT에 MDTM이 있을 때)
    mdtm: bool,
    /// 읽지 않은 응답이 남아 이후 명령과 응답이 어긋날 수 있는지 → 이 연결은 다시 열어야 한다.
    /// 전송을 ABOR로 중단했거나(그 응답이 늦게 오면 둘까지 남는다: 전송이 끝났다는 것과 ABOR의 것) 물음의 답을 제때 받지 못한 경우
    tainted: bool,
}

/// 세션 하나의 FTP 연결
pub struct FtpConn {
    opts: FtpConnectOpts,
    /// 제어 연결 (끊긴 것을 알면 None). 온 순서대로 쓴다: 기다리는 받기보다 그 파일 지우기가 먼저 되면 안 된다
    ctrl: tokio::sync::Mutex<Option<Client>>,
    /// 이 서버가 EPSV를 받는지 (전송용 새 연결에 그대로 쓴다)
    epsv_ok: AtomicBool,
}

impl FtpConn {
    /// 전송에 쓸 제어 연결을 잡는다. 기다리는 동안 취소하면 그만둔다
    fn lock_for(&self, transfer_id: &str) -> Result<tokio::sync::MutexGuard<'_, Option<Client>>, String> {
        tauri::async_runtime::block_on(cancellable(transfer_id, self.ctrl.lock()))
    }

    /// 제어 연결이 아직 살아 있는지 NOOP으로 확인한다. 죽었으면 버린다
    fn alive(&self) -> bool {
        let mut g = self.ctrl.blocking_lock();
        g.take_if(|c| c.ftp.noop().is_err());
        g.is_some()
    }

    /// 작업 오류 → 화면에 줄 메시지. 연결 문제였고 제어 연결도 죽었으면 LOST 접두어를 붙인다
    fn finish(&self, e: OpErr) -> String {
        if e.net && !self.alive() {
            format!("{}{}", LOST, e.msg)
        } else {
            e.msg
        }
    }

    /// 접속 종료 (QUIT)
    pub fn close(&self) {
        let c = self.ctrl.blocking_lock().take();
        if let Some(mut c) = c {
            let _ = c.ftp.quit();
        }
    }
}

// ─── 오류 ───────────────────────────────────────────────────────────────────

/// 작업 오류. net이면 연결 문제일 수 있어서 제어 연결이 살아 있는지 확인해 본다
pub(crate) struct OpErr {
    msg: String,
    net: bool,
    /// 서버가 거절한 응답 코드 (그 밖의 오류는 0)
    code: u32,
}

impl From<String> for OpErr {
    fn from(msg: String) -> Self {
        OpErr { msg, net: false, code: 0 }
    }
}

impl From<&str> for OpErr {
    fn from(msg: &str) -> Self {
        msg.to_string().into()
    }
}

/// 서버 응답 코드 (suppaftp가 모르는 코드면 본문 앞 세 글자)
fn reply_code(r: &Response) -> u32 {
    let c = r.status.code();
    if c != 0 {
        return c;
    }
    std::str::from_utf8(r.body.get(..3).unwrap_or_default()).ok().and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn describe(e: &FtpError) -> String {
    match e {
        FtpError::UnexpectedResponse(r) => String::from_utf8_lossy(&r.body).trim().to_string(),
        FtpError::ConnectionError(io) if matches!(io.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
            "timed out".to_string()
        }
        other => other.to_string(),
    }
}

/// 연결이 끊겼을 수 있는 오류인지 (421: 서버가 연결을 닫음)
fn is_net(e: &FtpError) -> bool {
    match e {
        // 이름에 줄바꿈이 있어 suppaftp가 보내지 않은 것(InvalidInput)은 연결 문제가 아니다
        FtpError::ConnectionError(io) => io.kind() != std::io::ErrorKind::InvalidInput,
        FtpError::BadResponse | FtpError::SecureError(_) => true,
        FtpError::UnexpectedResponse(r) => reply_code(r) == 421,
        _ => false,
    }
}

fn fe(context: &str, e: FtpError) -> OpErr {
    let code = if let FtpError::UnexpectedResponse(r) = &e { reply_code(r) } else { 0 };
    OpErr { msg: format!("{}: {}", context, describe(&e)), net: is_net(&e), code }
}

// ─── TLS ─────────────────────────────────────────────────────────────────────

/// suppaftp에 넘기는 TLS 스트림 (제어·데이터 연결 공용)
#[derive(Debug)]
pub struct TlsSock {
    s: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    /// 데이터 연결인지 (버릴 때 서버가 보낸 나머지를 TLS로 읽어 들인다)
    data: bool,
}

impl Read for TlsSock {
    /// close_notify 없이 TCP만 닫는 서버가 많다 (FileZilla의 "Server did not properly shut down TLS connection").
    /// rustls는 이때 UnexpectedEof 오류를 내는데, 그러면 모든 목록·받기가 끝에서 실패한다.
    /// 데이터가 잘렸는지는 제어 연결의 226 응답으로 확인하므로 여기서는 정상 끝(0)으로 본다
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.s.read(buf) {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
            r => r,
        }
    }
}

impl Write for TlsSock {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.s.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.s.flush()
    }
}

impl suppaftp::TlsStream for TlsSock {
    type InnerStream = TlsSock;

    /// TLS를 벗고 평문으로 돌아갈 때(CCC)만 불리며, 이 앱은 쓰지 않는다
    fn tcp_stream(self) -> FtpResult<TcpStream> {
        self.s.sock.try_clone().map_err(FtpError::ConnectionError)
    }

    fn get_ref(&self) -> &TcpStream {
        &self.s.sock
    }

    fn mut_ref(&mut self) -> &mut Self::InnerStream {
        self
    }
}

/// 데이터 연결을 닫을 때 서버가 끝내기를 기다리는 시간
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

impl Drop for TlsSock {
    fn drop(&mut self) {
        let _ = self.s.flush();
        self.s.conn.send_close_notify();
        let _ = self.s.conn.write_tls(&mut self.s.sock);
        if self.data {
            // 올리기는 데이터 연결에서 아무것도 읽지 않아서, 서버가 보낸 TLS 1.3 세션 티켓이 버려진다.
            // 티켓은 한 번 쓰면 없어지므로, 그대로 두면 파일 몇 개 뒤에 새 티켓이 바닥나 데이터 연결이
            // 세션 재사용을 못 하고, 재사용을 요구하는 서버(vsftpd 기본 설정)가 "522"로 거절한다.
            // 그래서 쓰기 쪽을 닫은 뒤 서버가 닫을 때까지 TLS로 읽어 티켓을 받아 둔다 (최대 DRAIN_TIMEOUT)
            let _ = self.s.sock.shutdown(std::net::Shutdown::Write);
            let _ = self.s.sock.set_read_timeout(Some(DRAIN_TIMEOUT));
            let start = std::time::Instant::now();
            let mut buf = [0u8; 4096];
            while start.elapsed() < DRAIN_TIMEOUT && matches!(self.read(&mut buf), Ok(n) if n > 0) {}
        }
    }
}

/// TLS 연결기. 데이터 연결에도 같은 설정(같은 고정 인증서)을 쓴다
#[derive(Debug)]
struct TlsConn {
    config: Arc<rustls::ClientConfig>,
    /// 제어 연결은 이미 만들었는지 (처음 한 번이 제어 연결, 그 뒤는 데이터 연결)
    ctrl_done: AtomicBool,
}

impl suppaftp::TlsConnector for TlsConn {
    type Stream = TlsSock;

    fn connect(&self, domain: &str, stream: TcpStream) -> FtpResult<TlsSock> {
        let data = self.ctrl_done.swap(true, Ordering::Relaxed);
        // 데이터 소켓에는 아직 제한 시간이 없다 — 핸드셰이크에서 멈추지 않도록 여기서 건다
        set_timeouts(&stream);
        let name = rustls::pki_types::ServerName::try_from(domain.to_string()).map_err(|e| FtpError::SecureError(e.to_string()))?;
        let conn = rustls::ClientConnection::new(self.config.clone(), name).map_err(|e| FtpError::SecureError(e.to_string()))?;
        let mut s = rustls::StreamOwned::new(conn, stream);
        // 핸드셰이크를 여기서 끝낸다 (인증서 확인 결과가 바로 나오도록)
        while s.conn.is_handshaking() {
            s.conn.complete_io(&mut s.sock).map_err(|e| FtpError::SecureError(e.to_string()))?;
        }
        Ok(TlsSock { s, data })
    }
}

fn tls_connector(expect: Option<String>, seen: Arc<Mutex<Option<String>>>) -> Result<TlsConn, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup failed: {}", e))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedCertVerifier::pinned(expect, seen)))
        .with_no_client_auth();
    // 세션 재사용은 켜 둔다: 데이터 연결에서 제어 연결의 TLS 세션 재사용을 요구하는 서버가 많다 (vsftpd 등).
    // TLS 1.3 티켓은 한 번 쓰면 없어지므로 데이터 연결마다 새 티켓을 받아 둔다 (TlsSock의 Drop 참고)
    Ok(TlsConn { config: Arc::new(config), ctrl_done: AtomicBool::new(false) })
}

// ─── 접속 ───────────────────────────────────────────────────────────────────

fn set_timeouts(s: &TcpStream) {
    let _ = s.set_read_timeout(Some(IO_TIMEOUT));
    let _ = s.set_write_timeout(Some(IO_TIMEOUT));
    let _ = s.set_nodelay(true);
}

/// 인증서를 받았으면 (핸드셰이크가 지문 불일치로 실패했어도) 승인된 것인지 확인 — 비밀번호를 보내기 전에
fn check_seen_cert(seen: &Mutex<Option<String>>, o: &FtpConnectOpts) -> Result<(), String> {
    let fp = seen.lock().unwrap_or_else(|e| e.into_inner()).take();
    match fp {
        Some(fp) => cert_pin::check(PinKind::Ftp, &o.host, o.port, &fp),
        None => Ok(()),
    }
}

/// 서버에 접속해 로그인까지 한다. epsv: 패시브에서 EPSV부터 쓸지
fn open(o: &FtpConnectOpts, epsv: bool) -> Result<Client, OpErr> {
    let addrs = (o.host.as_str(), o.port).to_socket_addrs().map_err(|e| format!("Cannot resolve {}: {}", o.host, e))?;
    let mut tcp = Err("no address".to_string());
    for a in addrs {
        tcp = TcpStream::connect_timeout(&a, CONNECT_TIMEOUT).map_err(|e| e.to_string());
        if tcp.is_ok() {
            break;
        }
    }
    let tcp = tcp.map_err(|e| format!("Failed to connect to {}:{}: {}", o.host, o.port, e))?;
    set_timeouts(&tcp);

    let seen = Arc::new(Mutex::new(None));
    let connector = || tls_connector(cert_pin::known(PinKind::Ftp, &o.host, o.port), seen.clone());

    let mut ftp = if o.security == "implicit" {
        // 암묵적 FTPS: TCP 연결 직후 바로 TLS (인사 220도 TLS 안에서 온다)
        let r = Ftp::connect_secure_implicit_with_stream(tcp, connector()?, &o.host);
        check_seen_cert(&seen, o)?;
        let mut ftp = r.map_err(|e| fe("Failed to start TLS", e))?;
        // 명시적 방식은 into_secure가 보내지만 암묵적 방식은 직접 보내야 데이터 연결도 암호화된다
        ftp.custom_command("PBSZ 0", &[Status::CommandOk]).map_err(|e| fe("Failed to start TLS (PBSZ)", e))?;
        ftp.custom_command("PROT P", &[Status::CommandOk]).map_err(|e| fe("Failed to start TLS (PROT)", e))?;
        ftp
    } else {
        Ftp::connect_with_stream(tcp).map_err(|e| fe("Failed to connect", e))?
    };
    // PASV가 알려 준 IP는 쓰지 않고 항상 제어 연결의 서버 주소로 연결한다.
    // (NAT 뒤 서버가 사설 IP·0.0.0.0을 알려 주는 문제와, 악의적인 서버가 다른 호스트로 연결시키는
    // "PASV bounce"를 함께 막는다. EPSV는 원래 포트만 알려 주므로 같은 동작)
    ftp.set_passive_nat_workaround(true);
    ftp = ftp.passive_stream_builder(|addr| TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(FtpError::ConnectionError));
    if o.active {
        ftp = ftp.active_mode(CONNECT_TIMEOUT);
    } else {
        ftp.set_mode(if epsv { Mode::ExtendedPassive } else { Mode::Passive });
    }

    // 명시적 FTPS: 평문으로 접속한 뒤 AUTH TLS
    if o.security == "explicit" {
        let r = ftp.into_secure(connector()?, &o.host);
        check_seen_cert(&seen, o)?;
        ftp = r.map_err(|e| fe("Failed to start TLS", e))?;
    }

    let user = if o.username.trim().is_empty() { "anonymous" } else { o.username.as_str() };
    let pass = if o.password.is_empty() && user == "anonymous" { "anonymous@" } else { o.password.as_str() };
    ftp.login(user, pass).map_err(|e| fe("Login failed", e))?;
    ftp.transfer_type(FileType::Binary).map_err(|e| fe("Failed to set binary mode", e))?;

    let feat = ftp.feat().unwrap_or_default();
    let has = |name: &str| feat.keys().any(|k| k.eq_ignore_ascii_case(name));
    let mlsd = has("MLST") || has("MLSD");
    if has("UTF8") {
        let _ = ftp.opts("UTF8", Some("ON"));
    }
    let mdtm = has("MDTM");
    Ok(Client { ftp, server: format!("{}@{}:{}", o.username, o.host, o.port), epsv: !o.active && epsv, mlsd, list_a: true, mdtm, tainted: false })
}

/// 서버가 모르거나 받지 않는 명령이라고 답했는지
fn refused<T>(r: &FtpResult<T>) -> bool {
    matches!(r, Err(FtpError::UnexpectedResponse(x)) if matches!(reply_code(x), 500 | 501 | 502 | 504 | 522))
}

impl Client {
    /// 데이터 연결이 필요한 명령 (MLSD, LIST, RETR, STOR). 서버가 EPSV를 거절하면 PASV로 바꿔 다시 보낸다
    fn data(&mut self, cmd: &str) -> FtpResult<suppaftp::TransferStream<TlsSock>> {
        let send = |f: &mut Ftp| f.custom_data_command(cmd, &[Status::AboutToSend, Status::AlreadyOpen]);
        let mut r = send(&mut self.ftp);
        // 거절한 것이 EPSV인지 cmd인지는 EPSV만 따로 보내 봐야 안다.
        // (cmd를 거절한 것을 EPSV 탓으로 알고 PASV로 바꾸면, PASV를 쓸 수 없는 IPv6에서는 이후 모든 목록과 전송이 실패한다)
        if self.epsv && refused(&r) && refused(&self.ftp.custom_command("EPSV", &[Status::ExtendedPassiveMode])) {
            self.epsv = false;
            self.ftp.set_mode(Mode::Passive);
            r = send(&mut self.ftp);
        }
        let (_, s) = r?;
        // 데이터 소켓은 제한 시간 없이 열린다. 그대로 두면 서버가 멈췄을 때 영원히 기다린다
        set_timeouts(s.get_ref().get_ref());
        Ok(s)
    }

    /// 데이터 연결로 오는 글 전체 (MLSD, LIST). suppaftp의 list/mlsd는 소켓에 제한 시간을 걸 수 없고, 읽다 난 오류의 까닭을 버린다
    fn text(&mut self, cmd: &str) -> FtpResult<String> {
        let mut s = self.data(cmd)?;
        let mut buf = Vec::new();
        let read = s.read_to_end(&mut buf);
        // 데이터 연결을 닫고 완료 응답(226)을 읽는다 — 목록이 잘렸으면 서버가 여기서 알려 준다
        let done = s.finish();
        read.map_err(FtpError::ConnectionError)?;
        done?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    /// 진행 중인 전송을 ABOR로 중단한다 (오류는 무시, 연결은 다시 열도록 표시)
    fn abort(&mut self, s: suppaftp::TransferStream<TlsSock>) {
        self.tainted = true;
        let _ = self.ftp.abort(s);
    }
}

/// 제어 연결로 작업한다 (blocking 스레드에서)
async fn with_ctrl<T, F>(conn: Arc<FtpConn>, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut Client) -> Result<T, OpErr> + Send + 'static,
{
    blocking(move || {
        let r = {
            let mut g = conn.ctrl.blocking_lock();
            match g.as_mut() {
                Some(c) => f(c),
                None => return Err(format!("{}not connected", LOST)),
            }
        };
        r.map_err(|e| conn.finish(e))
    })
    .await
}

/// 전송용 새 연결로 작업한다. 새 연결을 열 수 없으면(동시 접속 제한 등) 제어 연결을 쓴다
fn with_transfer<T>(conn: &FtpConn, transfer_id: &str, f: impl FnOnce(&mut Client) -> Result<T, OpErr>) -> Result<T, OpErr> {
    // 연결 문제로 실패했으면 QUIT 응답을 기다리지 않고 그냥 닫는다
    let close = |mut c: Client, r: &Result<T, OpErr>| {
        if !matches!(r, Err(e) if e.net) {
            let _ = c.ftp.quit();
        }
    };
    match open(&conn.opts, conn.epsv_ok.load(Ordering::Relaxed)) {
        Ok(mut c) => {
            let r = f(&mut c);
            if !conn.opts.active && !c.epsv {
                conn.epsv_ok.store(false, Ordering::Relaxed);
            }
            close(c, &r);
            r
        }
        Err(e) if e.msg.starts_with("FTPCERT_") => Err(e),
        Err(_) => {
            let mut g = conn.lock_for(transfer_id)?;
            let r = match g.as_mut() {
                Some(c) => f(c),
                None => return Err(format!("{}not connected", LOST).into()),
            };
            // 제어 연결에서 전송을 중단했으면 응답 순서가 어긋났을 수 있으므로 제어 연결을 새로 연다.
            // (새로 열 수 없으면 비워 두어, 다음 작업에서 화면이 다시 접속하게 한다)
            if let Some(old) = g.take_if(|c| c.tainted) {
                close(old, &r);
                *g = open(&conn.opts, conn.epsv_ok.load(Ordering::Relaxed)).ok();
            }
            r
        }
    }
}

/// 사용자가 확인한 FTPS 서버 인증서를 저장
#[tauri::command]
pub fn trust_ftp_cert(host: String, port: u16, fingerprint: String) -> Result<(), String> {
    cert_pin::trust(PinKind::Ftp, &host, port, &fingerprint)
}

/// FTP 접속. 시작 폴더(PWD)를 돌려준다
#[tauri::command]
pub async fn connect_ftp(state: tauri::State<'_, AppState>, session_id: String, opts: FtpConnectOpts) -> Result<String, String> {
    let o = opts.clone();
    let (client, home) = blocking(move || {
        let mut c = open(&o, true).map_err(|e| e.msg)?;
        let home = c.ftp.pwd().ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "/".to_string());
        Ok((c, home))
    })
    .await?;

    let conn = FtpConn { opts: opts.clone(), ctrl: tokio::sync::Mutex::new(Some(client)), epsv_ok: AtomicBool::new(true) };
    if let Some(old) = state.ftp_manager.insert(session_id.clone(), conn) {
        tokio::task::spawn_blocking(move || old.close());
    }

    let user = if opts.username.trim().is_empty() { "anonymous" } else { opts.username.as_str() };
    crate::sftp::start_file_log(&state, &session_id, &opts.host, user, crate::session::SessionType::FTP).await;
    crate::sftp::log(
        &state,
        &session_id,
        &format!("CONNECT {}@{}:{} [{}{}] (home {})", user, opts.host, opts.port, opts.security_label(), if opts.active { ", active" } else { "" }, home),
    )
    .await;
    Ok(home)
}

// ─── 목록 ───────────────────────────────────────────────────────────────────

/// 목록 한 줄을 해석한 결과
struct Raw {
    name: String,
    is_dir: bool,
    is_link: bool,
    size: u64,
    modified: String,
    permissions: String,
}

/// MLSD 시각 "YYYYMMDDHHMMSS[.sss]" (UTC) → 유닉스 시간
fn parse_mlsd_time(v: &str) -> Option<i64> {
    let d = v.get(..14)?;
    if !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| d[r].parse::<i64>().ok();
    Some(crate::s3::sigv4::utc_secs(n(0..4)?, n(4..6)?, n(6..8)?, n(8..10)?, n(10..12)?, n(12..14)?))
}

/// MLSD 한 줄: "type=file;size=12;modify=20240101120000;UNIX.mode=0644; 이름"
fn parse_mlsd(line: &str) -> Option<Raw> {
    let (facts, name) = match line.strip_prefix(' ') {
        Some(n) => ("", n),
        None => line.split_once("; ")?,
    };
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let mut kind = String::from("file");
    let mut size = 0u64;
    let mut mtime = None;
    let mut mode = None;
    for fact in facts.split(';') {
        let Some((k, v)) = fact.split_once('=') else { continue };
        match k.to_ascii_lowercase().as_str() {
            "type" => kind = v.to_ascii_lowercase(),
            "size" => size = v.parse().unwrap_or(0),
            "modify" => mtime = parse_mlsd_time(v),
            "unix.mode" => mode = u32::from_str_radix(v, 8).ok(),
            _ => {}
        }
    }
    if kind == "cdir" || kind == "pdir" {
        return None;
    }
    let is_link = kind == "link" || kind.starts_with("os.unix=slink") || kind.starts_with("os.unix=symlink");
    let is_dir = kind == "dir";
    let type_bits = if is_link {
        0o120000
    } else if is_dir {
        0o040000
    } else {
        0o100000
    };
    Some(Raw {
        name: name.to_string(),
        is_dir,
        is_link,
        size,
        modified: mtime.map(format_time).unwrap_or_default(),
        permissions: mode.map(|m| format_permissions(type_bits | (m & 0o7777))).unwrap_or_default(),
    })
}

/// LIST 한 줄 (유닉스 ls 형식 또는 Windows/DOS 형식). 해석할 수 없는 줄("total 12" 등)은 None
fn parse_list(line: &str) -> Option<Raw> {
    // suppaftp가 모르는 두 가지를 먼저 맞춘다 (그대로 두면 그 줄이 목록에서 말없이 빠진다)
    let mut line = line.to_string();
    let b = line.as_bytes();
    if matches!(b.get(10), Some(b'+' | b'.' | b'@')) {
        line.replace_range(10..11, " "); // 권한 뒤의 ACL·보안 표시: "-rw-r--r--+"
    } else if b.get(6..10).is_some_and(|y| y.iter().all(u8::is_ascii_digit)) {
        line.replace_range(6..8, ""); // IIS의 네 자리 연도: "10-19-2020  03:19PM"
    }
    let (f, posix) = match ListParser::parse_posix(&line) {
        Ok(f) => (f, true),
        Err(_) => (ListParser::parse_dos(&line).ok()?, false),
    };
    let name = f.name().to_string();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    // LIST의 시각은 서버 시간대 그대로라서 이 PC 시간대로 바꾸지 않고 보이는 대로 둔다
    let modified = f
        .modified()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| format_time(d.as_secs() as i64 - crate::ssh_logger::utc_offset_secs()))
        .unwrap_or_default();
    let permissions = if posix { line.get(..10).unwrap_or_default().to_string() } else { String::new() };
    Some(Raw { name, is_dir: f.is_directory(), is_link: f.is_symlink(), size: f.size() as u64, modified, permissions })
}

/// 폴더 목록 (MLSD가 되면 MLSD, 아니면 LIST -a / LIST)
fn list_raw(c: &mut Client, dir: &str) -> Result<Vec<Raw>, OpErr> {
    let ctx = || format!("Failed to list {}", dir);
    if c.mlsd {
        match c.text(&format!("MLSD {}", dir)) {
            Ok(t) => return Ok(t.lines().filter_map(parse_mlsd).collect()),
            Err(FtpError::UnexpectedResponse(r)) if matches!(reply_code(&r), 500 | 502) => c.mlsd = false,
            Err(e) => return Err(fe(&ctx(), e)),
        }
    }
    // LIST는 옵션과 경로를 함께 주면 해석이 서버마다 달라서, 폴더로 이동한 뒤 옵션만 준다
    c.ftp.cwd(dir).map_err(|e| fe(&ctx(), e))?;
    let mut r = c.text(if c.list_a { "LIST -a" } else { "LIST" });
    // -a를 모르는 서버면 옵션 없이 읽는다. 그래도 안 되면 -a 때문이 아니므로(읽기 권한 없음 등) 다음 폴더에서는 다시 -a를 쓴다
    if c.list_a && matches!(&r, Err(FtpError::UnexpectedResponse(x)) if reply_code(x) >= 500) {
        r = c.text("LIST");
        c.list_a = r.is_err();
    }
    Ok(r.map_err(|e| fe(&ctx(), e))?.lines().filter_map(parse_list).collect())
}

/// 그 폴더로 이동한다. 폴더가 아니거나 없으면 false (링크가 폴더를 가리키는지도 이것으로 안다).
/// 답을 받지 못했으면 오류로 멈춘다: 넘어가면 늦게 온 답을 다음 명령의 답으로 읽어 이후 결과가 하나씩 어긋난다
fn enter(c: &mut Client, path: &str) -> Result<bool, OpErr> {
    match c.ftp.cwd(path) {
        Err(e) if is_net(&e) => Err(fe(&format!("Failed to open {}", path), e)),
        r => Ok(r.is_ok()),
    }
}

pub async fn list_dir(conn: Arc<FtpConn>, path: String) -> Result<Vec<FileEntry>, String> {
    with_ctrl(conn, move |c| {
        let raws = list_raw(c, &path)?;
        let mut files = Vec::with_capacity(raws.len());
        for r in raws {
            let full = join(&path, &r.name);
            let is_dir = if r.is_link { enter(c, &full)? } else { r.is_dir };
            files.push(FileEntry { name: r.name, path: full, is_dir, size: r.size, modified: r.modified, permissions: r.permissions });
        }
        Ok(files)
    })
    .await
}

// ─── 폴더 만들기·이름 바꾸기·삭제·권한 ───────────────────────────────────────

pub async fn mkdir(conn: Arc<FtpConn>, path: String) -> Result<(), String> {
    with_ctrl(conn, move |c| c.ftp.mkdir(&path).map_err(|e| fe("Failed to create folder", e))).await
}

/// 이름 바꾸기. 같은 이름이 이미 있으면 바꾸지 않는다 (SFTP와 같은 정책).
/// FTP의 RNTO는 서버에 따라 기존 파일을 말없이 덮어쓰므로 보내기 전에 목록에서 확인한다
pub async fn rename(conn: Arc<FtpConn>, old_path: String, new_path: String) -> Result<(), String> {
    with_ctrl(conn, move |c| {
        if old_path == new_path {
            return Ok(());
        }
        // 이름을 글자 그대로 비교한다: 대소문자만 바꾸는 경우("a.txt" → "A.txt")는 막지 않는다.
        // 목록을 읽지 못하면 확인 없이 덮어쓸 수 있으므로 바꾸지 않고 그 오류를 돌려준다
        let (parent, name) = split_parent(&new_path);
        if list_raw(c, parent)?.iter().any(|e| e.name == name) {
            return Err(format!("Failed to rename: {} already exists", name).into());
        }
        c.ftp.rename(&old_path, &new_path).map_err(|e| fe("Failed to rename", e))
    })
    .await
}

/// 권한 변경 (SITE CHMOD). 서버가 지원하지 않으면 "FTP_NO_CHMOD" 오류
pub async fn chmod(conn: Arc<FtpConn>, path: String, mode: u32) -> Result<(), String> {
    with_ctrl(conn, move |c| {
        let Err(e) = c.ftp.site(format!("CHMOD {:o} {}", mode, path)) else { return Ok(()) };
        match &e {
            FtpError::UnexpectedResponse(r) if matches!(reply_code(r), 202 | 500 | 501 | 502 | 504) => {
                Err(format!("FTP_NO_CHMOD: The server does not support SITE CHMOD ({})", describe(&e)).into())
            }
            // suppaftp는 200만 성공으로 본다
            FtpError::UnexpectedResponse(r) if (200..300).contains(&reply_code(r)) => Ok(()),
            _ => Err(fe("Failed to change permissions", e)),
        }
    })
    .await
}

/// 폴더를 안의 내용까지 지운다. 하위의 링크는 따라가지 않고 링크만 지운다
fn delete_tree(c: &mut Client, path: &str) -> Result<(), OpErr> {
    for e in list_raw(c, path)? {
        let full = join(path, &e.name);
        if e.is_dir && !e.is_link {
            delete_tree(c, &full)?;
        } else {
            c.ftp.rm(&full).map_err(|err| fe(&format!("Failed to delete {}", full), err))?;
        }
    }
    // 목록을 읽느라 그 폴더로 이동해 있을 수 있다: 현재 폴더는 지울 수 없는 서버(Windows IIS 등)가 있어서 상위로 나간다
    enter(c, split_parent(path).0)?;
    c.ftp.rmdir(path).map_err(|err| fe(&format!("Failed to delete {}", path), err))
}

pub async fn delete(conn: Arc<FtpConn>, path: String, is_dir: bool) -> Result<(), String> {
    with_ctrl(conn, move |c| {
        if is_dir {
            // 폴더를 가리키는 링크는 목록에 폴더로 보이지만, 링크만 지워야 한다 (대상 내용은 건드리지 않음)
            let (parent, name) = split_parent(&path);
            // 링크인지 확인하지 못하면 지우지 않는다: 링크를 폴더로 알고 지우면 링크가 가리키는 폴더의 내용이 지워진다
            let is_link = list_raw(c, parent)?
                .into_iter()
                .find(|e| e.name == name)
                .map(|e| e.is_link)
                .ok_or_else(|| OpErr::from(format!("Failed to delete {}: not found in {}", path, parent)))?;
            if !is_link {
                return delete_tree(c, &path);
            }
        }
        c.ftp.rm(&path).map_err(|e| fe("Failed to delete file", e))
    })
    .await
}

// ─── 전송 ───────────────────────────────────────────────────────────────────

/// sftp::log와 같다 (blocking 스레드에서)
fn log(app: &tauri::AppHandle, id: &str, msg: &str) {
    app.state::<AppState>().ssh_log_manager.blocking_lock().write_line(id, msg);
}

/// sftp::log_result와 같다 (blocking 스레드에서)
fn log_result(app: &tauri::AppHandle, id: &str, what: String, r: Result<(), OpErr>) -> Result<(), OpErr> {
    match &r {
        Ok(()) => log(app, id, &format!("{} - OK", what)),
        Err(e) => log(app, id, &format!("{} - FAILED: {}", what, e.msg)),
    }
    r
}

/// FTP 명령에 담을 수 있는 경로인지. 명령이 한 줄이라 줄바꿈이 든 이름은 보낼 수 없다
/// (macOS에서 아이콘을 바꾼 폴더에는 "Icon\r"이라는 숨은 파일이 있다)
fn sendable(path: &str) -> bool {
    !path.contains(['\r', '\n'])
}

/// 원격 폴더 아래의 모든 파일과 폴더를 모은다.
/// 받을 때만 쓰므로 서버가 준 이름을 검사하고, 폴더를 가리키는 링크와 끊어진 링크는 건너뛴다.
/// 로컬 이름으로 쓸 수 없는 항목은 그 항목만(폴더면 그 안까지) 건너뛰고 `skipped`에 더한다
fn walk_remote(c: &mut Client, root: &str, skipped: &mut usize, transfer_id: &str) -> Result<Tree, OpErr> {
    let mut files = Vec::new();
    let mut dirs = vec![String::new()];
    let mut stack = vec![(root.to_string(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        not_cancelled(transfer_id)?;
        for e in list_raw(c, &dir)? {
            if safe_local_name(&e.name).is_err() || !sendable(&e.name) {
                *skipped += 1;
                continue;
            }
            let full = join(&dir, &e.name);
            let rel_path = if rel.is_empty() { e.name.clone() } else { format!("{}/{}", rel, e.name) };
            if e.is_link {
                not_cancelled(transfer_id)?;
                if enter(c, &full)? {
                    *skipped += 1;
                    continue;
                }
                // 목록에 나온 크기는 링크 자체의 크기라서 가리키는 파일의 크기를 묻는다. 550이면 가리키는 것이 없다
                match c.ftp.size(&full) {
                    Ok(size) => files.push((full, rel_path, size as u64)),
                    Err(FtpError::UnexpectedResponse(r)) if reply_code(&r) == 550 => *skipped += 1,
                    Err(err) if is_net(&err) => return Err(fe(&format!("Failed to read {}", full), err)),
                    Err(_) => files.push((full, rel_path, e.size)),
                }
            } else if e.is_dir {
                dirs.push(rel_path.clone());
                stack.push((full, rel_path));
            } else {
                files.push((full, rel_path, e.size));
            }
        }
    }
    Ok((files, dirs))
}

/// 원격 파일 하나를 로컬로. "<이름>.part"에 받은 뒤 다 받으면 원래 이름으로 바꾼다
/// (".part" 이름이 이미 있으면 덮어쓰지 않고 다른 임시 이름을 쓴다 — create_part_blocking)
fn copy_down(c: &mut Client, remote: &str, local: &Path, t: &mut Tracker<'_>, transfer_id: &str) -> Result<(), OpErr> {
    let (part, dst) = create_part_blocking(local)?;
    let r = copy_down_to(c, remote, dst, &part, t, transfer_id)
        .and_then(|_| std::fs::rename(&part, local).map_err(|e| format!("Failed to save {}: {}", local.display(), e).into()));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

/// dst: 이미 만들어 둔 임시 파일, local: 그 경로 (오류 문구용)
fn copy_down_to(c: &mut Client, remote: &str, mut dst: std::fs::File, local: &Path, t: &mut Tracker<'_>, transfer_id: &str) -> Result<(), OpErr> {
    let mut src = c.data(&format!("RETR {}", remote)).map_err(|e| fe(&format!("Failed to open {}", remote), e))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        if is_cancelled(transfer_id) {
            c.abort(src);
            return Err(CANCELLED.into());
        }
        let n = match src.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                c.abort(src);
                return Err(fe("Download failed", FtpError::ConnectionError(e)));
            }
        };
        if n == 0 {
            break;
        }
        if let Err(e) = dst.write_all(&buf[..n]) {
            c.abort(src);
            return Err(format!("Failed to write {}: {}", local.display(), e).into());
        }
        t.add(n);
    }
    src.finish().map_err(|e| fe("Download failed", e))?;
    dst.flush().map_err(|e| format!("Failed to write {}: {}", local.display(), e).into())
}

/// 서버에 파일 정보를 묻는다. 답은 했지만 알려 주지 않으면(없는 파일, 지원하지 않는 명령) None, 응답을 받지 못하면 오류.
/// 전송을 중단한(abort) 뒤에는 읽지 않은 응답이 둘까지 남아 있을 수 있으므로, 답이 맞지 않으면 같은 것을 두 번 더 묻는다
/// (둘이 밀려 있어도 세 번째에는 첫 물음의 답을 읽는다)
fn ask<T>(c: &mut Client, q: impl Fn(&mut Ftp) -> FtpResult<T>) -> FtpResult<Option<T>> {
    for _ in 0..if c.tainted { 3 } else { 1 } {
        match q(&mut c.ftp) {
            Ok(v) => return Ok(Some(v)),
            Err(e @ FtpError::ConnectionError(_)) => return Err(e),
            Err(_) => {}
        }
    }
    Ok(None)
}

/// 원격 파일이 바뀌었는지 견줄 값: 수정 시각. 시각을 알려 주지 않는 서버면 크기
fn stamp(c: &mut Client, remote: &str) -> FtpResult<Option<String>> {
    let mdtm = c.mdtm;
    ask(c, |f| if mdtm { f.mdtm(remote).map(|t| t.to_string()) } else { f.size(remote).map(|n| n.to_string()) })
}

/// 올릴 차례를 기다린다 (Turn)
fn wait_turn(c: &mut Client, remote: &str, transfer_id: &str) -> Result<Turn, OpErr> {
    let mut turn = std::pin::pin!(cancellable(transfer_id, Turn::wait(&c.server, remote)));
    loop {
        match tauri::async_runtime::block_on(async { tokio::time::timeout(Duration::from_secs(30), turn.as_mut()).await }) {
            Ok(r) => return Ok(r?),
            // 오래 기다리면 서버가 쉬는 연결로 보고 끊으므로 가끔 말을 건다
            Err(_) => c.ftp.noop().map_err(|e| fe(&format!("Failed to create {}", remote), e))?,
        }
    }
}

/// 올리다 만(잘린) 원격 파일을 지운다. before: 올리기 전에 있던 파일의 정보, sent: 보내려 한 크기.
/// 먼저 물어보고, 답을 듣지 못하면 지우기를 보내지 않는다: 회선이 살아난 뒤에 닿으면, 그사이 다시 올린 파일을 지운다
fn remove_partial(c: &mut Client, remote: &str, before: Option<String>, sent: u64) -> FtpResult<()> {
    // 크기를 먼저 묻는다: 응답이 밀려 있으면 앞 물음의 답을 읽는데(ask), 시각(숫자 14자리)은 크기로도 읽힌다
    let size = ask(c, |f| f.size(remote))?;
    // 올리기 전 그대로: 다 받은 뒤에야 기존 파일과 바꾸는 서버는 올리기가 실패하면 기존 파일을 지켜 둔다
    let kept = before.is_some() && stamp(c, remote)? == before;
    // 보낸 것보다 크면 그사이 다른 기기나 다른 주소로 올린 것이다
    if kept || size.is_some_and(|n| n as u64 > sent) {
        return Ok(());
    }
    c.ftp.rm(remote)
}

/// 로컬 파일 하나를 원격으로 (취소되거나 실패하면 올리다 만 파일 삭제)
fn copy_up(c: &mut Client, local: &Path, remote: &str, overwrite: bool, t: &mut Tracker<'_>, transfer_id: &str) -> Result<(), OpErr> {
    let _turn = wait_turn(c, remote, transfer_id)?;
    let read_err = |e: std::io::Error| format!("Failed to read {}: {}", local.display(), e);
    let mut src = std::fs::File::open(local).map_err(read_err)?;
    let before = if overwrite {
        stamp(c, remote).map_err(|e| {
            // 늦게 올 응답이 남으면 이후 명령과 응답이 하나씩 어긋난다 → 올리지 않고, 이 연결은 더 쓰지 않는다
            c.tainted = true;
            fe(&format!("Failed to create {}", remote), e)
        })?
    } else {
        None
    };
    let mut buf = vec![0u8; CHUNK];
    // 올리기를 시작하면 서버의 기존 파일이 비워진다 → 그 전에 첫 조각을 읽어, 읽을 수 없는 파일(다른 프로그램이 잠근 것 등)이면 여기서 멈춘다
    let mut n = src.read(&mut buf).map_err(read_err)?;
    // 앞 파일을 마무리하는 동안 취소했을 때도 마찬가지다
    not_cancelled(transfer_id)?;
    let mut sent = 0;
    let mut dst = c.data(&format!("STOR {}", remote)).map_err(|e| fe(&format!("Failed to create {}", remote), e))?;
    let mut send = || -> Result<(), OpErr> {
        let lost = |e| fe("Upload failed", FtpError::ConnectionError(e));
        while n > 0 {
            sent += n as u64;
            dst.write_all(&buf[..n]).map_err(lost)?;
            t.add(n);
            n = src.read(&mut buf).map_err(read_err)?;
            // 취소는 첫 조각을 보낸 뒤부터 본다: 한 조각짜리 작은 파일은 시작했으면 끝까지 올린다
            // (여기서 멈추면 한 바이트도 못 올린 채 서버의 기존 파일만 없어진다)
            if n > 0 {
                not_cancelled(transfer_id)?;
            }
        }
        dst.flush().map_err(lost)
    };
    if let Err(e) = send() {
        c.abort(dst);
        let _ = remove_partial(c, remote, before, sent);
        return Err(e);
    }
    // 서버는 데이터를 다 받은 뒤에야 저장에 실패했다고(디스크 가득 참, 용량 제한 등) 알려 주기도 한다
    if let Err(e) = dst.finish() {
        // 451 처리 중 오류, 452 공간 부족, 552 용량 제한 초과
        let save_failed = matches!(&e, FtpError::UnexpectedResponse(r) if matches!(reply_code(r), 451 | 452 | 552));
        let e = fe("Upload failed", e);
        // 연결 문제(net)면 서버에 어떻게 저장됐는지 알 수 없으므로 건드리지 않는다
        if !e.net {
            // 보낸 크기와 같으면 다 저장된 것이다 (연결을 닫는 과정만 실패로 답하는 서버가 있다).
            // 크기를 알 수 없으면 저장하지 못했다고 답했을 때만 지운다
            let r = ask(c, |f| f.size(remote)).and_then(|n| {
                if n.map_or(save_failed, |n| n as u64 != sent) {
                    remove_partial(c, remote, before, sent)
                } else {
                    Ok(())
                }
            });
            // 응답을 받지 못했으면 이후 명령과 응답이 어긋날 수 있으므로 이 연결은 더 쓰지 않는다
            c.tainted |= r.is_err_and(|e| is_net(&e));
        }
        return Err(e);
    }
    Ok(())
}

fn download_blocking(
    app: &tauri::AppHandle,
    c: &mut Client,
    session_id: &str,
    transfer_id: &str,
    items: &[RemoteItem],
    local_dir: Option<&str>,
    local_file: Option<&str>,
    overwrite: bool,
) -> Result<TransferResult, OpErr> {
    // 1) 받을 파일 목록 만들기
    let mut skipped = 0;
    let mut jobs: Vec<(String, PathBuf, u64)> = Vec::new();
    let mut make_dirs: Vec<PathBuf> = Vec::new();
    let save_as = local_file.filter(|_| items.len() == 1 && !items[0].is_dir);
    for item in items {
        let local = local_target(item, save_as, local_dir)?;
        if item.is_dir {
            let (files, dirs) = walk_remote(c, &item.path, &mut skipped, transfer_id)?;
            make_dirs.extend(dirs.iter().map(|d| local.join(d)));
            jobs.extend(files.into_iter().map(|(r, rel, size)| (r, local.join(rel), size)));
        } else {
            // 화면이 크기를 모르는 것(링크)만 묻는다. 모두 물으면 먼 서버에서는 수백 개를 골랐을 때 한참 뒤에야 받기 시작한다
            let size = if item.size > 0 {
                item.size
            } else {
                not_cancelled(transfer_id)?;
                ask(c, |f| f.size(&item.path)).map_err(|e| fe(&format!("Failed to read {}", item.path), e))?.unwrap_or(0) as u64
            };
            jobs.push((item.path.clone(), local, size));
        }
    }
    // 같은 이름의 로컬 파일이 있으면 먼저 묻는다 (다른 이름으로 저장은 저장 창이 이미 물어봄)
    if !overwrite && save_as.is_none() {
        not_cancelled(transfer_id)?;
        check_existing(jobs.iter().map(|j| &j.1))?;
    }
    for d in &make_dirs {
        std::fs::create_dir_all(d).map_err(|e| format!("Failed to create {}: {}", d.display(), e))?;
    }

    // 2) 차례로 받기
    let mut t = Tracker::new(app, transfer_id, jobs.iter().map(|j| j.2));
    let mut twins = CaseTwins::new(&make_dirs);
    for (remote, local, _) in &jobs {
        if twins.seen(local) {
            skipped += 1;
            log(app, session_id, &format!("DOWNLOAD {} - {}", remote, CaseTwins::SKIPPED));
            continue;
        }
        t.start(split_parent(remote).1);
        let r = copy_down(c, remote, local, &mut t, transfer_id);
        log_result(app, session_id, format!("DOWNLOAD {} -> {}", remote, local.display()), r)?;
        t.file_done();
    }
    Ok(t.result(skipped))
}

pub async fn download(
    app: tauri::AppHandle,
    conn: Arc<FtpConn>,
    session_id: String,
    transfer_id: String,
    items: Vec<RemoteItem>,
    local_dir: Option<String>,
    local_file: Option<String>,
    overwrite: bool,
) -> Result<TransferResult, String> {
    blocking(move || {
        with_transfer(&conn, &transfer_id, |c| download_blocking(&app, c, &session_id, &transfer_id, &items, local_dir.as_deref(), local_file.as_deref(), overwrite))
            .map_err(|e| conn.finish(e))
    })
    .await
}

fn upload_blocking(
    app: &tauri::AppHandle,
    c: &mut Client,
    session_id: &str,
    transfer_id: &str,
    local_paths: &[String],
    remote_dir: &str,
    overwrite: bool,
) -> Result<TransferResult, OpErr> {
    // 1) 올릴 파일 목록 만들기 (폴더는 안쪽까지)
    let (mut jobs, make_dirs, mut skipped) = crate::sftp::collect_upload(local_paths, remote_dir, transfer_id)?;
    // 하나라도 그냥 올리면 오류가 나서 폴더 올리기 전체가 멈춘다
    let found = jobs.len();
    jobs.retain(|(_, remote, _)| sendable(remote));
    skipped += found - jobs.len();
    // 같은 이름의 원격 파일이 있으면 먼저 묻는다 (폴더마다 목록을 한 번씩만 읽음)
    if !overwrite {
        let mut listed: HashMap<&str, HashSet<String>> = HashMap::new();
        let mut existing = Vec::new();
        for (_, remote, _) in &jobs {
            not_cancelled(transfer_id)?;
            let (dir, name) = split_parent(remote);
            if !listed.contains_key(dir) {
                let names = match list_raw(c, dir) {
                    Ok(entries) => entries.into_iter().map(|e| e.name).collect(),
                    // 연결 문제, 데이터 연결을 열지 못함(425·426·522) → 확인하지 못한 채 덮어쓰지 않고 멈춘다
                    Err(e) if e.net || matches!(e.code, 425 | 426 | 522) => return Err(e),
                    // 서버가 거절(550 등): FTP는 "폴더가 아직 없음"과 "읽기 권한 없음"을 같은 코드로 답해서 구분할 수 없다.
                    // 새로 만들 폴더에 올리는 정상 동작이 막히지 않게 겹치는 파일이 없는 것으로 본다
                    Err(_) => HashSet::new(),
                };
                listed.insert(dir, names);
            }
            if listed[dir].contains(name) {
                existing.push(name.to_string());
            }
        }
        not_cancelled(transfer_id)?;
        none_exists(&existing)?;
    }
    for d in &make_dirs {
        not_cancelled(transfer_id)?;
        // 이미 있으면 실패해도 무시
        let _ = c.ftp.mkdir(d);
    }

    // 2) 차례로 올리기
    let mut t = Tracker::new(app, transfer_id, jobs.iter().map(|j| j.2));
    for (local, remote, _) in &jobs {
        t.start(file_name(local));
        let r = copy_up(c, local, remote, overwrite, &mut t, transfer_id);
        log_result(app, session_id, format!("UPLOAD {} -> {}", local.display(), remote), r)?;
        t.file_done();
    }
    Ok(t.result(skipped))
}

pub async fn upload(
    app: tauri::AppHandle,
    conn: Arc<FtpConn>,
    session_id: String,
    transfer_id: String,
    local_paths: Vec<String>,
    remote_dir: String,
    overwrite: bool,
) -> Result<TransferResult, String> {
    blocking(move || {
        with_transfer(&conn, &transfer_id, |c| upload_blocking(&app, c, &session_id, &transfer_id, &local_paths, &remote_dir, overwrite)).map_err(|e| conn.finish(e))
    })
    .await
}
