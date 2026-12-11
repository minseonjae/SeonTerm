//! 서버 인증서 고정 (RDP·FTPS 공용)
//!
//! 자체 서명 인증서가 대부분이라 인증서 체인은 확인하지 않고, 처음 접속할 때 사용자가 지문을 승인하면
//! 저장해 두었다가 다음부터 같은 지문인지 비교한다. 종류(RDP·FTP)마다 저장 파일과 오류 접두어가 따로 있다.
//! - RDP: rdp_known_hosts.json, "RDPCERT_UNKNOWN|host|port|fp" / "RDPCERT_CHANGED|..."
//! - FTP: ftp_known_hosts.json, "FTPCERT_UNKNOWN|host|port|fp" / "FTPCERT_CHANGED|..."

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PinKind {
    Rdp,
    Ftp,
}

impl PinKind {
    fn file_name(self) -> &'static str {
        match self {
            PinKind::Rdp => "rdp_known_hosts.json",
            PinKind::Ftp => "ftp_known_hosts.json",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            PinKind::Rdp => "RDPCERT",
            PinKind::Ftp => "FTPCERT",
        }
    }
}

fn store_path(kind: PinKind) -> std::path::PathBuf {
    crate::session::app_config_dir().join(kind.file_name())
}

fn load(kind: PinKind) -> HashMap<String, String> {
    std::fs::read_to_string(store_path(kind))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// 승인 대기 중인 인증서 지문 ((종류, "host:port") → 지문)
fn pending() -> &'static Mutex<HashMap<(PinKind, String), String>> {
    static P: OnceLock<Mutex<HashMap<(PinKind, String), String>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// SHA-256 지문 "AB:CD:..."
pub fn fingerprint(der: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(der).iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(":")
}

/// 저장해 둔(사용자가 승인한) 지문
pub fn known(kind: PinKind, host: &str, port: u16) -> Option<String> {
    load(kind).get(&format!("{}:{}", host, port)).cloned()
}

/// 저장된 지문과 비교한다. 처음 보거나 바뀌었으면 승인 대기로 올려 두고 "<접두어>_UNKNOWN|..." / "_CHANGED|..." 오류
pub fn check(kind: PinKind, host: &str, port: u16, fp: &str) -> Result<(), String> {
    let id = format!("{}:{}", host, port);
    let state = match load(kind).get(&id) {
        Some(known) if known == fp => return Ok(()),
        Some(_) => "CHANGED",
        None => "UNKNOWN",
    };
    pending().lock().unwrap().insert((kind, id), fp.to_string());
    Err(format!("{}_{}|{}|{}|{}", kind.prefix(), state, host, port, fp))
}

/// 사용자가 확인한 인증서를 저장한다.
/// 사용자가 본 지문과 지금 대기 중인 지문이 같을 때만 저장 (그사이 다른 접속이 바꿔 놓았으면 거부)
pub fn trust(kind: PinKind, host: &str, port: u16, fingerprint: &str) -> Result<(), String> {
    let id = format!("{}:{}", host, port);
    let fp = {
        let mut pending = pending().lock().unwrap();
        let key = (kind, id.clone());
        match pending.get(&key) {
            Some(fp) if fp == fingerprint => pending.remove(&key).unwrap(),
            Some(_) => return Err("The certificate changed while waiting for confirmation — connect again".into()),
            None => return Err("No pending certificate — connect again first".into()),
        }
    };
    let mut certs = load(kind);
    certs.insert(id, fp);
    let text = serde_json::to_string_pretty(&certs).map_err(|e| e.to_string())?;
    crate::session::write_atomic(&store_path(kind), text.as_bytes()).map_err(|e| format!("Failed to save certificate: {}", e))
}

// ─── TLS 인증서 검증 ─────────────────────────────────────────────────────────
// 인증서 체인은 확인하지 않고 지문 고정(check)으로 확인한다.
// 대신 TLS 핸드셰이크 서명은 반드시 검증한다: 서버가 그 인증서의 개인 키를 가졌는지 확인해야
// 진짜 서버의 인증서를 그대로 내미는 중간자를 막을 수 있다.

#[derive(Debug)]
pub struct PinnedCertVerifier {
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
    /// 이 지문이 아니면 핸드셰이크를 거부한다 (None이면 받아들이고 접속한 쪽이 나중에 check로 확인)
    expect: Option<String>,
    /// 서버가 내민 인증서의 지문을 적어 둘 곳 (접속 뒤 check에 쓴다)
    seen: Option<Arc<Mutex<Option<String>>>>,
}

impl PinnedCertVerifier {
    /// 핸드셰이크는 받아들이고 인증서 확인은 접속한 쪽에 맡긴다 (RDP)
    pub fn new() -> Self {
        Self { algs: rustls::crypto::ring::default_provider().signature_verification_algorithms, expect: None, seen: None }
    }

    /// 승인된 지문(expect)이 있으면 그것만 받아들이고, 본 지문을 seen에 적는다 (FTPS: 제어·데이터 연결 모두)
    pub fn pinned(expect: Option<String>, seen: Arc<Mutex<Option<String>>>) -> Self {
        Self { expect, seen: Some(seen), ..Self::new() }
    }
}

impl rustls::client::danger::ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if self.seen.is_none() && self.expect.is_none() {
            return Ok(rustls::client::danger::ServerCertVerified::assertion());
        }
        let fp = fingerprint(end_entity.as_ref());
        if let Some(seen) = &self.seen {
            if let Ok(mut s) = seen.lock() {
                *s = Some(fp.clone());
            }
        }
        match &self.expect {
            Some(expect) if *expect != fp => Err(rustls::Error::General("server certificate does not match the trusted one".into())),
            _ => Ok(rustls::client::danger::ServerCertVerified::assertion()),
        }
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
