//! SFTP·서버 모니터링이 함께 쓰는 SSH 접속 도우미 (russh)
//!
//! - 오래된 서버/장비 호환: ssh-rsa 호스트 키, diffie-hellman-group14/1-sha1, ECDH, CBC 암호까지 허용
//!   (안전한 알고리즘을 앞에 두므로 최신 서버는 그대로 최신 알고리즘으로 협상됨)
//! - 인증: 개인 키(지정 시) → password → keyboard-interactive
//! - 점프 호스트(Bastion): 점프 서버에 먼저 접속한 뒤 direct-tcpip 터널로 대상 서버에 접속
//! - 서버 신원 확인: 시스템 ssh와 같은 ~/.ssh/known_hosts 사용
//!     * Strict(SFTP): 처음 보는 서버 → HOSTKEY_UNKNOWN 오류(프런트가 지문을 보여주고 승인받음)
//!     * KnownOnly(모니터링): known_hosts에 이미 있는 서버만 접속 (처음 보거나 바뀐 키면 확인창 없이 실패)
//!     * 둘 다: 등록된 키와 다르면 HOSTKEY_CHANGED 오류로 거부
//! - 연결 10초 제한(점프 터널 열기 포함), 점프 서버 인증 30초 제한, 30초 keepalive

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::known_hosts::learn_known_hosts;
use russh::keys::{check_known_hosts, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{cipher, kex, mac, Preferred};
use serde::Deserialize;

/// 프런트에서 넘어오는 접속 정보
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConnectOpts {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    /// 개인 키 파일 경로 (비우면 비밀번호 인증)
    pub key_path: String,
    /// 점프 호스트 "user@host:port" (비우면 직접 접속)
    pub jump_host: String,
    pub jump_password: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum HostKeyPolicy {
    /// 처음 보는 서버는 사용자 승인 필요
    Strict,
    /// known_hosts에 이미 등록된 서버만 접속. 처음 보거나 바뀐 키면 확인창 없이 실패한다.
    /// (예전에는 자동 등록(TOFU)했으나, 사용자가 ssh에서 확인하기 전에 키를 믿고 비밀번호를 보내는 문제가 있었음)
    KnownOnly,
}

/// 승인 대기 중인 호스트 키 ("host:port" → (키, 바뀐 경우 known_hosts에 있던 예전 줄의 내용))
fn pending() -> &'static Mutex<HashMap<String, (PublicKey, Option<String>)>> {
    static P: OnceLock<Mutex<HashMap<String, (PublicKey, Option<String>)>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

fn known_hosts_file() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts"))
}

/// known_hosts의 line번째 줄 내용. KeyChanged의 줄 번호는 1부터이고, russh는 '#' 주석 줄을 세지 않는다 → 같은 규칙으로 센다.
/// 읽지 못하면 빈 문자열 (어느 줄과도 같지 않으므로 나중에 아무 줄도 지우지 않는다)
fn known_hosts_line(line: usize) -> String {
    let text = known_hosts_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    text.lines().filter(|l| !l.starts_with('#')).nth(line.wrapping_sub(1)).unwrap_or_default().to_string()
}

/// 화면에 보여 주는 SHA-256 지문 ("SHA256:" 없이)
fn key_fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string().trim_start_matches("SHA256:").to_string()
}

pub struct CheckingHandler {
    host: String,
    port: u16,
    policy: HostKeyPolicy,
}

impl client::Handler for CheckingHandler {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, offered: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // 인증서로 온 경우에도 안에 든 공개 키로 확인한다
        let server_key: PublicKey = match offered {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => PublicKey::new(cert.public_key().clone(), ""),
        };
        let server_key = &server_key;
        let id = format!("{}:{}", self.host, self.port);
        let fp = key_fingerprint(server_key);
        match check_known_hosts(&self.host, self.port, server_key) {
            Ok(true) => Ok(true),
            Err(russh::keys::Error::KeyChanged { .. }) if self.policy == HostKeyPolicy::KnownOnly => {
                Err(anyhow::anyhow!("Host key of {} has changed", id))
            }
            Err(russh::keys::Error::KeyChanged { line }) => {
                // 줄 번호 대신 그 줄의 내용을 기억한다: 확인창이 떠 있는 동안 파일이 바뀌면 같은 번호가 다른 서버의 줄일 수 있다
                pending().lock().unwrap().insert(id, (server_key.clone(), Some(known_hosts_line(line))));
                Err(anyhow::anyhow!("HOSTKEY_CHANGED|{}|{}|{}", self.host, self.port, fp))
            }
            // 처음 보는 서버, 또는 known_hosts를 읽을 수 없는 경우
            Ok(false) | Err(_) => {
                if self.policy == HostKeyPolicy::KnownOnly {
                    return Err(anyhow::anyhow!("Host key of {} is not in known_hosts", id));
                }
                pending().lock().unwrap().insert(id, (server_key.clone(), None));
                Err(anyhow::anyhow!("HOSTKEY_UNKNOWN|{}|{}|{}", self.host, self.port, fp))
            }
        }
    }
}

/// 사용자가 지문을 확인하고 승인한 서버 키를 known_hosts에 등록 (바뀐 키면 예전 줄을 지우고 교체)
#[tauri::command]
pub fn trust_host_key(host: String, port: u16, fingerprint: String) -> Result<(), String> {
    let id = format!("{}:{}", host, port);
    // 사용자가 본 지문과 지금 대기 중인 키가 같을 때만 등록 (그사이 다른 접속이 바꿔 놓았으면 거부)
    let (key, old_line) = {
        let mut pending = pending().lock().unwrap();
        let (key, _) = pending.get(&id).ok_or("No pending host key — connect again first")?;
        if key_fingerprint(key) != fingerprint {
            return Err("The host key changed while waiting for confirmation — connect again".into());
        }
        pending.remove(&id).unwrap()
    };
    if let Some(old) = old_line.filter(|l| !l.trim().is_empty()) {
        let path = known_hosts_file().ok_or("No home folder")?;
        // 심볼릭 링크면 가리키는 실제 파일을 고친다 (링크 자리에 일반 파일을 바꿔 넣지 않게)
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        // 접속할 때 본 예전 줄과 내용이 똑같은 줄만 지운다. 그사이 파일이 바뀌어 그 줄이 없으면 아무것도 지우지 않는다
        // (다른 서버의 줄을 지우지 않게 — 예전 줄이 다른 모양으로 남아 있으면 다음 접속 때 다시 묻는다)
        let kept: Vec<&str> = text.lines().filter(|l| *l != old).collect();
        if kept.len() != text.lines().count() {
            crate::session::write_atomic(&path, (kept.join("\n") + "\n").as_bytes()).map_err(|e| e.to_string())?;
        }
    }
    learn_known_hosts(&host, port, &key).map_err(|e| format!("Failed to save host key: {}", e))
}

// 안전한 방식을 앞에, 오래된 장비용(SHA-1 등)을 뒤에 둔다 → 최신 서버는 최신 방식으로 협상
const KEX: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_GEX_SHA256,
    kex::DH_G16_SHA512,
    kex::DH_G14_SHA256,
    kex::DH_G14_SHA1,
    kex::DH_GEX_SHA1,
    kex::DH_G1_SHA1,
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

const MACS: &[mac::Name] = &[
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
    mac::HMAC_SHA1_ETM,
    mac::HMAC_SHA1,
];

const CIPHERS: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
    cipher::AES_256_CBC,
    cipher::AES_192_CBC,
    cipher::AES_128_CBC,
];

fn config() -> Arc<client::Config> {
    // 호스트 키 목록은 기본값(ed25519·ecdsa·rsa-sha2·ssh-rsa 모두 포함)을 그대로 쓴다
    let preferred = Preferred {
        kex: Cow::Borrowed(KEX),
        cipher: Cow::Borrowed(CIPHERS),
        mac: Cow::Borrowed(MACS),
        ..Preferred::DEFAULT
    };
    Arc::new(client::Config {
        preferred,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        inactivity_timeout: None,
        ..Default::default()
    })
}

/// 접속 + 인증까지 마친 연결. 점프 호스트를 거쳤으면 그 연결도 함께 들고 있어야 유지된다.
pub struct SshConn {
    pub handle: client::Handle<CheckingHandler>,
    _jump: Option<client::Handle<CheckingHandler>>,
}

/// "user@host:port" → (user, host, port). 괄호 없는 IPv6("::1")는 포트 없이 본다.
/// 여러 단계("a,b")는 터미널(-J)에서만 되고 여기서는 지원하지 않는다.
fn parse_jump(s: &str, default_user: &str) -> anyhow::Result<(String, String, u16)> {
    if s.contains(',') {
        anyhow::bail!("Multi-hop jump hosts are only supported in the terminal");
    }
    let (user, rest) = match s.rsplit_once('@') {
        Some((u, r)) => (u.to_string(), r.to_string()),
        None => (default_user.to_string(), s.to_string()),
    };
    let bare_ipv6 = !rest.starts_with('[') && rest.matches(':').count() > 1;
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !bare_ipv6 && p.parse::<u16>().is_ok() => (h.to_string(), p.parse().unwrap()),
        _ => (rest, 22),
    };
    Ok((user, host.trim_matches(|c| c == '[' || c == ']').to_string(), port))
}

/// "~/..." 경로를 홈 폴더 기준으로 바꾼다. 시스템 ssh는 알아서 하지만 russh는 하지 않아서
/// 같은 키 경로가 터미널에서는 되고 SFTP·모니터링에서는 안 되던 문제를 막는다.
pub(crate) fn expand_home(path: &str) -> std::path::PathBuf {
    let rest = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"));
    match (rest, dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if path == "~" => dirs::home_dir().unwrap_or_else(|| path.into()),
        _ => path.into(),
    }
}

/// key_optional: 키 파일을 읽지 못해도(암호가 맞지 않음 등) 멈추지 않고 비밀번호 인증으로 넘어간다.
/// 점프 서버 비밀번호를 따로 적은 경우에 쓴다: 그 값은 키 암호가 아니라 점프 서버 비밀번호다
async fn authenticate(
    handle: &mut client::Handle<CheckingHandler>,
    username: &str,
    password: &str,
    key_path: &str,
    key_optional: bool,
) -> Result<(), String> {
    // 1) 개인 키 (암호가 걸린 키면 password를 키 암호로 시도)
    //    password가 키 암호로 쓰였으면 그 값을 서버 비밀번호로 다시 보내지 않는다 (키 암호가 서버로 새지 않게)
    let mut password = password;
    if !key_path.trim().is_empty() {
        let path = expand_home(key_path.trim());
        // 키 파일 읽기와 암호 풀기(일부러 느리게 만든 계산)는 별도 스레드에서 한다. 돌려주는 것: (키, password를 키 암호로 썼는지)
        let pw = password.to_string();
        let loaded = tokio::task::spawn_blocking(move || match russh::keys::load_secret_key(&path, None) {
            Ok(k) => Ok((k, false)),
            Err(_) if !pw.is_empty() => russh::keys::load_secret_key(&path, Some(&pw)).map(|k| (k, true)),
            Err(e) => Err(e),
        })
        .await
        .map_err(|e| format!("Internal error: {}", e))?;
        let key = match loaded {
            Ok((k, used_password)) => {
                if used_password {
                    password = "";
                }
                Some(k)
            }
            Err(_) if key_optional => None,
            Err(e) => return Err(format!("Cannot read key file {}: {}", key_path, e)),
        };
        if let Some(key) = key {
            // RSA 키는 서버가 지원하는 가장 좋은 해시(SHA-512/256)로 서명
            let hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            match handle.authenticate_publickey(username, key).await {
                Ok(AuthResult::Success) => return Ok(()),
                Ok(_) => {}
                Err(e) => return Err(format!("Key authentication error: {}", e)),
            }
        }
    }

    // 2) password
    if !password.is_empty() {
        match handle.authenticate_password(username, password).await {
            Ok(AuthResult::Success) => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(format!("Authentication error: {}", e)),
        }

        // 3) keyboard-interactive (password 방식을 꺼 둔 서버 대비)
        let mut resp = handle
            .authenticate_keyboard_interactive_start(username, None::<String>)
            .await
            .map_err(|e| format!("Authentication error: {}", e))?;
        for _ in 0..5 {
            match resp {
                KeyboardInteractiveAuthResponse::Success => return Ok(()),
                KeyboardInteractiveAuthResponse::Failure { .. } => break,
                KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                    // 비밀번호를 묻는 칸에만 답한다. OTP 등 다른 질문이 있으면 비밀번호를 보내지 않고 멈춘다
                    let is_pw = |p: &str| {
                        let p = p.to_lowercase();
                        p.contains("password") || p.contains("passcode") || p.contains("암호") || p.contains("비밀번호")
                    };
                    if prompts.iter().any(|p| !is_pw(&p.prompt)) {
                        break;
                    }
                    let answers = prompts.iter().map(|_| password.to_string()).collect();
                    resp = handle
                        .authenticate_keyboard_interactive_respond(answers)
                        .await
                        .map_err(|e| format!("Authentication error: {}", e))?;
                }
            }
        }
    }

    Err(format!("Authentication failed for {}: check the username, password or key", username))
}

/// 점프 서버 인증 제한 시간 (서버가 응답하지 않을 때 "연결 중"으로 오래 멈추지 않게)
const JUMP_AUTH_TIMEOUT: Duration = Duration::from_secs(30);

/// 오류 문자열 정리 (호스트 키 오류는 프런트가 알아볼 수 있게 그대로 둔다)
fn connect_error(target: &str, e: anyhow::Error) -> String {
    let msg = format!("{:#}", e);
    if let Some(pos) = msg.find("HOSTKEY_") {
        return msg[pos..].to_string();
    }
    format!("Cannot connect to {}: {}", target, msg)
}

async fn open(host: &str, port: u16, policy: HostKeyPolicy) -> Result<client::Handle<CheckingHandler>, String> {
    let handler = CheckingHandler { host: host.to_string(), port, policy };
    match tokio::time::timeout(Duration::from_secs(10), client::connect(config(), (host, port), handler)).await {
        Err(_) => Err(format!("Connection to {}:{} timed out (10s)", host, port)),
        Ok(Err(e)) => Err(connect_error(&format!("{}:{}", host, port), e)),
        Ok(Ok(h)) => Ok(h),
    }
}

/// 접속 + 인증. 실패 시 사람이 읽을 수 있는 메시지 (또는 HOSTKEY_* 형식).
pub async fn connect(o: &ConnectOpts, policy: HostKeyPolicy) -> Result<SshConn, String> {
    if o.username.trim().is_empty() {
        return Err("Username is required".into());
    }

    if o.jump_host.trim().is_empty() {
        let mut handle = open(&o.host, o.port, policy).await?;
        authenticate(&mut handle, &o.username, &o.password, &o.key_path, false).await?;
        return Ok(SshConn { handle, _jump: None });
    }

    // 점프 호스트 경유: 점프 서버 접속·인증 → 대상 서버로 터널 → 그 위에서 SSH
    let (ju, jh, jp) = parse_jump(o.jump_host.trim(), &o.username).map_err(|e| e.to_string())?;
    let mut jump = open(&jh, jp, policy).await?;
    let jpw = if o.jump_password.is_empty() { &o.password } else { &o.jump_password };
    // 점프 비밀번호를 따로 적었으면 그 값으로 키가 안 풀려도(대상 서버용 키 암호가 다름) 비밀번호 인증을 시도한다
    tokio::time::timeout(JUMP_AUTH_TIMEOUT, authenticate(&mut jump, &ju, jpw, &o.key_path, !o.jump_password.is_empty()))
        .await
        .map_err(|_| format!("Jump host {}: authentication timed out ({}s)", jh, JUMP_AUTH_TIMEOUT.as_secs()))?
        .map_err(|e| format!("Jump host {}: {}", jh, e))?;
    // 터널 열기도 직접 접속과 같은 10초 제한 (점프 서버가 대상 서버에 닿지 못하면 응답이 한참 뒤에 올 수 있다)
    let channel = tokio::time::timeout(Duration::from_secs(10), jump.channel_open_direct_tcpip(o.host.clone(), o.port as u32, "127.0.0.1", 0))
        .await
        .map_err(|_| format!("Jump host {} could not reach {}:{}: timed out (10s)", jh, o.host, o.port))?
        .map_err(|e| format!("Jump host {} could not reach {}:{}: {}", jh, o.host, o.port, e))?;
    let handler = CheckingHandler { host: o.host.clone(), port: o.port, policy };
    let mut handle = tokio::time::timeout(Duration::from_secs(10), client::connect_stream(config(), channel.into_stream(), handler))
        .await
        .map_err(|_| format!("Connection to {}:{} via {} timed out", o.host, o.port, jh))?
        .map_err(|e| connect_error(&format!("{}:{}", o.host, o.port), e))?;
    authenticate(&mut handle, &o.username, &o.password, &o.key_path, false).await?;
    Ok(SshConn { handle, _jump: Some(jump) })
}
