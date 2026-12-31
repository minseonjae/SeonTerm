//! S3 호환 저장소(AWS S3, MinIO, Cloudflare R2, NCP Object Storage 등) 파일 브라우저 백엔드
//!
//! - SFTP 탭과 같은 화면을 쓴다: 목록·전송·삭제 등은 sftp.rs의 명령이 세션 id로 S3 연결을 찾아 여기로 넘긴다
//! - 연결을 유지하는 프로토콜이 아니므로 "연결"은 접속 정보와 HTTP 클라이언트를 들고 있는 것뿐이다
//! - 가상 경로: "/" = 버킷 목록, "/bucket" = 버킷 맨 위, "/bucket/a/b" = 접두어 "a/b/" (폴더처럼 보임)
//! - 서명은 AWS Signature V4 (아래 sigv4 모듈). 비밀 키는 로그에 남기지 않는다
//! - 버킷이 다른 리전에 있으면 S3가 알려 주는 리전을 버킷별로 기억하고 한 번 다시 보낸다
//! - reqwest는 스트림 기능 없이 쓰므로 올리기는 조각(보통 16 MiB) 단위로 보내고, 그 단위로 진행률을 올린다

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::join_all;
use futures_util::{stream, StreamExt};
use reqwest::Method;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::OnceCell;

use crate::local_fs::blocking;
use crate::sftp::{
    cancellable, check_existing, create_part, file_name, finish_part, format_time, local_target, log, log_result, none_exists, not_cancelled, safe_local_name, split_parent,
    CaseTwins, FileEntry, RemoteItem, Tracker, TransferResult,
};
use crate::AppState;

/// 접속 제한 시간
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 응답을 기다리는 제한 시간 (읽기 한 번 기준)
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// 업로드 본문 요청(PUT·UploadPart)의 전체 제한 시간 계산에 쓰는 가장 느린 속도 (바이트/초).
/// reqwest의 read_timeout은 본문을 보내는 동안 다시 시작되지 않아서, 느린 회선에서는 조각 하나를 60초 안에 못 올린다
const UPLOAD_MIN_SPEED: u64 = 32 * 1024;
/// 이 크기까지는 PUT 한 번으로 올린다. 넘으면 멀티파트 업로드
const SINGLE_PUT_MAX: u64 = 16 * 1024 * 1024;
/// 멀티파트 조각 크기 (파일이 커서 조각이 10000개를 넘으면 키운다)
const PART_SIZE: u64 = 16 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
/// CopyObject 한 번으로 복사할 수 있는 최대 크기. 넘으면 UploadPartCopy로 나눠 복사
const COPY_MAX: u64 = 5 * 1024 * 1024 * 1024;
const COPY_PART: u64 = 512 * 1024 * 1024;
/// 여러 객체를 지우거나 복사하거나 여러 폴더의 목록을 읽을 때 동시에 보내는 요청 수
const PARALLEL: usize = 8;
/// 빈 본문의 SHA-256
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

// ─── 연결 관리 ───────────────────────────────────────────────────────────────

/// 화면에서 받는 접속 정보
#[derive(Deserialize)]
pub struct S3ConnectOpts {
    pub access_key: String,
    pub secret_key: String,
    /// 비우면 us-east-1
    #[serde(default)]
    pub region: String,
    /// 비우면 AWS. 예: "https://minio.example.com:9000", "http://192.168.0.10:9000"
    #[serde(default)]
    pub endpoint: String,
    /// 경로 방식 주소(https://host/bucket/key)를 강제로 쓸지
    #[serde(default)]
    pub path_style: bool,
    /// 접속하면 바로 열 버킷 (비우면 버킷 목록)
    #[serde(default)]
    pub bucket: String,
}

/// 사용자가 지정한 엔드포인트
struct Endpoint {
    /// "https" 또는 "http"
    scheme: String,
    /// "host" 또는 "host:port" (기본 포트면 포트 없음)
    host: String,
    /// 호스트가 IP 주소인지 (가상 호스트 방식을 쓸 수 없음)
    ip: bool,
}

/// 세션 하나의 S3 연결 (접속 정보 + HTTP 클라이언트)
pub struct S3Conn {
    client: reqwest::Client,
    /// 큰 본문을 올리는 요청용 (read_timeout 없음, 요청마다 크기에 맞춘 전체 제한 시간을 둔다)
    upload_client: reqwest::Client,
    access_key: String,
    secret_key: String,
    region: String,
    /// None이면 AWS
    endpoint: Option<Endpoint>,
    path_style: bool,
    /// 버킷별로 통한 리전 (기본 리전과 같아도 넣는다. 모르는 버킷만 다시 보낼 대비를 한다)
    regions: Mutex<HashMap<String, String>>,
}

/// 모든 S3 세션이 같이 쓰는 HTTP 클라이언트 (이 PC가 믿는 루트 인증서로 서버 인증서를 확인)
/// 돌려주는 것: (일반 요청용, 업로드용)
async fn http_client() -> Result<(reqwest::Client, reqwest::Client), String> {
    static CLIENT: OnceCell<(reqwest::Client, reqwest::Client)> = OnceCell::const_new();
    // 루트 인증서 읽기는 OS 저장소(macOS 키체인 등)를 읽어서 시간이 걸릴 수 있다. 여러 탭이 함께 열려도 한 번만 만든다
    CLIENT.get_or_try_init(|| blocking(build_client)).await.cloned()
}

fn build_client() -> Result<(reqwest::Client, reqwest::Client), String> {
    let mut roots = rustls::RootCertStore::empty();
    let found = rustls_native_certs::load_native_certs();
    let (added, _) = roots.add_parsable_certificates(found.certs);
    if added == 0 {
        let why = found.errors.first().map(|e| format!(": {}", e)).unwrap_or_default();
        return Err(format!("No trusted root certificates found on this PC{}", why));
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup failed: {}", e))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let build = |read_timeout: bool| {
        let mut b = reqwest::Client::builder()
            .use_preconfigured_tls(tls.clone())
            .connect_timeout(CONNECT_TIMEOUT)
            // 다른 주소로 보내면 서명이 맞지 않으므로 따라가지 않고 직접 처리한다 (리전 바꿔 다시 보내기)
            .redirect(reqwest::redirect::Policy::none());
        if read_timeout {
            b = b.read_timeout(READ_TIMEOUT);
        }
        b.build().map_err(|e| format!("HTTP client setup failed: {}", e))
    };
    Ok((build(true)?, build(false)?))
}

/// 업로드 요청 하나의 전체 제한 시간: 60초 + 본문을 가장 느린 속도로 보내는 시간
fn upload_timeout(len: usize) -> Duration {
    READ_TIMEOUT + Duration::from_secs(len as u64 / UPLOAD_MIN_SPEED)
}

/// 엔드포인트 URL 해석. 스킴이 없으면 https로 본다
fn parse_endpoint(s: &str) -> Result<Option<Endpoint>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let full = if s.contains("://") { s.to_string() } else { format!("https://{}", s) };
    let url = reqwest::Url::parse(&full).map_err(|e| format!("Invalid endpoint URL {:?}: {}", s, e))?;
    let scheme = url.scheme().to_string();
    if scheme != "https" && scheme != "http" {
        return Err(format!("Endpoint URL must start with https:// or http:// ({})", s));
    }
    let host_name = url.host_str().ok_or_else(|| format!("Endpoint URL has no host: {}", s))?.to_string();
    let ip = url.domain().is_none();
    let host = match url.port() {
        Some(p) => format!("{}:{}", host_name, p),
        None => host_name,
    };
    Ok(Some(Endpoint { scheme, host, ip }))
}

// ─── 오류 ───────────────────────────────────────────────────────────────────

/// S3 요청 오류
pub(crate) struct S3Err {
    /// HTTP 상태 (0이면 요청을 보내지 못함)
    status: u16,
    /// S3 오류 코드 (NoSuchKey, AccessDenied 등)
    code: String,
    message: String,
    /// 버킷이 있는 리전 (응답 헤더 x-amz-bucket-region 또는 오류 본문의 Region)
    region: Option<String>,
}

impl S3Err {
    fn local(msg: impl Into<String>) -> Self {
        S3Err { status: 0, code: String::new(), message: msg.into(), region: None }
    }
}

impl std::fmt::Display for S3Err {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = reqwest::StatusCode::from_u16(self.status).ok().and_then(|s| s.canonical_reason()).unwrap_or("");
        match (self.status, self.code.as_str(), self.message.as_str()) {
            (0, _, message) => f.write_str(message),
            (status, "", "") => write!(f, "HTTP {} {}", status, reason),
            (status, "", message) => write!(f, "HTTP {} {}: {}", status, reason, message),
            (status, code, "") => write!(f, "{} (HTTP {})", code, status),
            (_, code, message) => write!(f, "{} ({})", message, code),
        }
    }
}

impl From<S3Err> for String {
    fn from(e: S3Err) -> String {
        e.to_string()
    }
}

/// 네트워크 오류 → 읽을 수 있는 메시지 (원인까지 이어 붙임)
fn net_err(e: reqwest::Error) -> S3Err {
    use std::error::Error;
    let head = if e.is_timeout() {
        "Request timed out"
    } else if e.is_connect() {
        "Could not connect to the S3 server"
    } else {
        "S3 request failed"
    };
    let mut msg = format!("{}: {}", head, e);
    for cause in std::iter::successors(e.source(), |s| (*s).source()) {
        let t = cause.to_string();
        if !msg.contains(&t) {
            msg.push_str(": ");
            msg.push_str(&t);
        }
    }
    S3Err::local(msg)
}

/// 오류 응답 본문(<Error><Code>..</Code><Message>..</Message></Error>) 해석
fn parse_error(status: u16, body: &[u8]) -> S3Err {
    let text = String::from_utf8_lossy(body);
    let text = text.trim();
    let (code, message, region) = match Xml::parse(text) {
        Ok(x) if x.name == "Error" => (x.get("Code"), x.get("Message"), Some(x.get("Region")).filter(|r| !r.is_empty())),
        // XML이 아니면(프록시 오류 페이지 등) 앞부분만 보여 준다
        _ if !text.starts_with('<') => (String::new(), text.chars().take(200).collect(), None),
        _ => Default::default(),
    };
    S3Err { status, code, message, region }
}

// ─── XML (작은 트리로 읽음) ────────────────────────────────────────────────────

#[derive(Default)]
struct Xml {
    name: String,
    text: String,
    kids: Vec<Xml>,
}

impl Xml {
    /// 문서 전체를 읽어 맨 바깥 요소를 돌려준다. 이름은 네임스페이스 접두어를 뗀 것
    fn parse(s: &str) -> Result<Xml, String> {
        use quick_xml::events::Event;
        let mut reader = quick_xml::Reader::from_str(s);
        reader.config_mut().expand_empty_elements = true; // <a/>도 <a></a>처럼 온다
        let bad = |e: &dyn std::fmt::Display| format!("Invalid XML from server: {}", e);
        // 지금 읽는 요소와 그 바깥 요소들 (맨 앞은 문서). 짝이 맞지 않는 끝 태그는 quick-xml이 오류로 돌려준다
        let mut cur = Xml::default();
        let mut outer: Vec<Xml> = Vec::new();
        loop {
            match reader.read_event().map_err(|e| bad(&e))? {
                Event::Start(e) => {
                    let node = Xml { name: e.local_name().into_inner().to_string(), ..Default::default() };
                    outer.push(std::mem::replace(&mut cur, node));
                }
                Event::End(_) => {
                    let parent = outer.pop().unwrap_or_default();
                    let node = std::mem::replace(&mut cur, parent);
                    cur.kids.push(node);
                }
                Event::Text(t) => cur.text.push_str(&t.xml10_content()),
                Event::CData(t) => cur.text.push_str(&t.xml10_content()),
                Event::GeneralRef(r) => match r.resolve_char_ref().map_err(|e| bad(&e))? {
                    Some(c) => cur.text.push(c),
                    // &lt; &gt; &amp; &apos; &quot;
                    None => match quick_xml::escape::resolve_xml_entity(&r) {
                        Some(s) => cur.text.push_str(s),
                        None => cur.text.push_str(&format!("&{};", &*r)),
                    },
                },
                Event::Eof => break,
                _ => {}
            }
        }
        if !outer.is_empty() {
            return Err(bad(&"unexpected end of document"));
        }
        cur.kids.into_iter().next().ok_or_else(|| bad(&"empty document"))
    }

    fn child(&self, name: &str) -> Option<&Xml> {
        self.kids.iter().find(|k| k.name == name)
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Xml> + 'a {
        self.kids.iter().filter(move |k| k.name == name)
    }

    /// 자식 요소의 글자 (없으면 "")
    fn get(&self, name: &str) -> String {
        self.child(name).map(|c| c.text.clone()).unwrap_or_default()
    }
}

// ─── 서명 (AWS Signature Version 4) ──────────────────────────────────────────

pub(crate) mod sigv4 {
    use hmac::{KeyInit, Mac};
    use sha2::{Digest, Sha256};

    type HmacSha256 = hmac::Hmac<Sha256>;

    pub fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{:02x}", b)).collect()
    }

    pub fn sha256_hex(data: &[u8]) -> String {
        hex(&Sha256::digest(data))
    }

    fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
        // HMAC은 어떤 길이의 키도 받으므로 실패하지 않는다
        let mut m = <HmacSha256 as KeyInit>::new_from_slice(key).expect("HMAC accepts any key length");
        m.update(data);
        m.finalize().into_bytes().to_vec()
    }

    /// AWS 규칙의 URI 인코딩: A-Z a-z 0-9 - _ . ~ 만 그대로, 나머지는 %XX(대문자).
    /// keep_slash면 '/'를 그대로 둔다 (객체 키 경로용)
    pub fn uri_encode(s: &str, keep_slash: bool) -> String {
        let mut out = String::with_capacity(s.len() * 3);
        for &b in s.as_bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                b'/' if keep_slash => out.push('/'),
                _ => out.push_str(&format!("%{:02X}", b)),
            }
        }
        out
    }

    /// 정렬된 정규 쿼리 문자열 ("a=1&b=2"). 요청 URL에도 같은 문자열을 쓴다
    pub fn canonical_query(params: &[(String, String)]) -> String {
        let mut enc: Vec<(String, String)> = params.iter().map(|(k, v)| (uri_encode(k, false), uri_encode(v, false))).collect();
        enc.sort();
        enc.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join("&")
    }

    /// 헤더 값 정리: 앞뒤 공백을 빼고 연속 공백을 하나로
    fn trim_value(v: &str) -> String {
        v.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// 정규 요청과 서명 헤더 목록. headers는 (이름, 값) — 이름은 소문자로 바꿔 정렬한다
    pub fn canonical_request(method: &str, uri: &str, query: &str, headers: &[(String, String)], payload_hash: &str) -> (String, String) {
        let mut h: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), trim_value(v))).collect();
        h.sort();
        let canon_headers: String = h.iter().map(|(k, v)| format!("{}:{}\n", k, v)).collect();
        let signed = h.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
        (format!("{}\n{}\n{}\n{}\n{}\n{}", method, uri, query, canon_headers, signed, payload_hash), signed)
    }

    /// 서명 키: HMAC("AWS4"+비밀 키, 날짜) → 리전 → 서비스 → "aws4_request"
    pub fn signing_key(secret: &str, date: &str, region: &str, service: &str) -> Vec<u8> {
        let k = hmac(format!("AWS4{}", secret).as_bytes(), date.as_bytes());
        let k = hmac(&k, region.as_bytes());
        let k = hmac(&k, service.as_bytes());
        hmac(&k, b"aws4_request")
    }

    /// Authorization 헤더 값. amz_date는 "YYYYMMDDTHHMMSSZ"
    pub fn authorization(
        access_key: &str,
        secret_key: &str,
        amz_date: &str,
        region: &str,
        method: &str,
        uri: &str,
        query: &str,
        headers: &[(String, String)],
        payload_hash: &str,
    ) -> String {
        let date = &amz_date[..8];
        let scope = format!("{}/{}/s3/aws4_request", date, region);
        let (creq, signed) = canonical_request(method, uri, query, headers, payload_hash);
        let to_sign = format!("AWS4-HMAC-SHA256\n{}\n{}\n{}", amz_date, scope, sha256_hex(creq.as_bytes()));
        let sig = hex(&hmac(&signing_key(secret_key, date, region, "s3"), to_sign.as_bytes()));
        format!("AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}", access_key, scope, signed, sig)
    }

    /// 유닉스 시간 → UTC의 (년, 월, 일, 시, 분, 초) (Howard Hinnant의 civil-from-days)
    pub fn utc_parts(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
        let z = secs.div_euclid(86400) + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        let t = secs.rem_euclid(86400);
        (y, m as u32, d as u32, (t / 3600) as u32, (t / 60 % 60) as u32, (t % 60) as u32)
    }

    /// UTC의 (년, 월, 일, 시, 분, 초) → 유닉스 시간
    pub fn utc_secs(y: i64, m: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
        let y = y - i64::from(m <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        (era * 146097 + doe - 719468) * 86400 + h * 3600 + mi * 60 + s
    }

    /// 유닉스 시간 → "YYYYMMDDTHHMMSSZ"
    pub fn amz_date(secs: i64) -> String {
        let (y, m, d, h, mi, s) = utc_parts(secs);
        format!("{:04}{:02}{:02}T{:02}{:02}{:02}Z", y, m, d, h, mi, s)
    }

    /// "2009-10-12T17:50:30.000Z" (UTC) → 유닉스 시간
    pub fn parse_iso8601(s: &str) -> Option<i64> {
        let b = s.as_bytes();
        if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b't' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
            return None;
        }
        let n = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
        Some(utc_secs(n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?))
    }

    #[cfg(test)]
    mod tests {
        use super::super::EMPTY_SHA256;
        use super::*;

        const AK: &str = "AKIAIOSFODNN7EXAMPLE";
        const SK: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
        const DATE: &str = "20130524T000000Z";

        /// AWS 문서 "Signature Calculations for the Authorization Header"의 예와 같은 GET 요청의 Authorization 값
        fn auth(uri: &str, query: &str, extra: &[(&str, &str)]) -> String {
            let common = [("Host", "examplebucket.s3.amazonaws.com"), ("x-amz-content-sha256", EMPTY_SHA256), ("x-amz-date", DATE)];
            let headers: Vec<(String, String)> = common.iter().chain(extra).map(|(k, v)| (k.to_string(), v.to_string())).collect();
            authorization(AK, SK, DATE, "us-east-1", "GET", uri, query, &headers, EMPTY_SHA256)
        }

        // 문서의 예: GET Object
        #[test]
        fn aws_example_get_object() {
            assert_eq!(
                auth("/test.txt", "", &[("Range", "bytes=0-9")]),
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
                 SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
                 Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
            );
        }

        // 문서의 예: GET Bucket (List Objects) ?max-keys=2&prefix=J
        #[test]
        fn aws_example_list_objects() {
            let q = canonical_query(&[("prefix".into(), "J".into()), ("max-keys".into(), "2".into())]);
            assert_eq!(q, "max-keys=2&prefix=J");
            let auth = auth("/", &q, &[]);
            assert!(auth.ends_with("Signature=34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"), "{}", auth);
        }

        // AWS 문서의 서명 키 예 (IAM 서비스)
        #[test]
        fn aws_example_signing_key() {
            let k = signing_key("wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY", "20120215", "us-east-1", "iam");
            assert_eq!(hex(&k), "f4780e2d9f65fa895f9c67b32ce1baf0b0d8a43505a000a1a9e090d414db404d");
        }

        #[test]
        fn encoding() {
            assert_eq!(uri_encode("a b/c+d~e_f.g-h", true), "a%20b/c%2Bd~e_f.g-h");
            assert_eq!(uri_encode("a/b", false), "a%2Fb");
            assert_eq!(uri_encode("한", true), "%ED%95%9C");
            assert_eq!(canonical_query(&[("uploads".into(), "".into())]), "uploads=");
        }

        #[test]
        fn dates() {
            assert_eq!(amz_date(1369353600), "20130524T000000Z");
            assert_eq!(parse_iso8601("2013-05-24T00:00:00.000Z"), Some(1369353600));
            assert_eq!(utc_parts(utc_secs(2024, 2, 29, 23, 59, 58)), (2024, 2, 29, 23, 59, 58));
        }
    }
}

// ─── 요청 보내기 ─────────────────────────────────────────────────────────────

/// 보낼 요청 하나
struct Req<'a> {
    method: Method,
    bucket: Option<&'a str>,
    key: &'a str,
    query: Vec<(String, String)>,
    /// 서명에 포함할 추가 헤더 (소문자 이름)
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// 본문 해시 대신 UNSIGNED-PAYLOAD를 써도 되는지 (HTTPS에서만 실제로 씀)
    unsigned: bool,
}

impl<'a> Req<'a> {
    fn new(method: Method, bucket: Option<&'a str>, key: &'a str) -> Self {
        Req { method, bucket, key, query: Vec::new(), headers: Vec::new(), body: Vec::new(), unsigned: false }
    }
    fn q(mut self, k: &str, v: impl Into<String>) -> Self {
        self.query.push((k.to_string(), v.into()));
        self
    }
    fn h(mut self, k: &'static str, v: impl Into<String>) -> Self {
        self.headers.push((k, v.into()));
        self
    }
    fn body(mut self, b: Vec<u8>, unsigned: bool) -> Self {
        self.body = b;
        self.unsigned = unsigned;
        self
    }
}

/// encoding-type=url 응답의 값 풀기 ("+"는 공백, %XX는 바이트). UTF-8이 아니면 받은 그대로 둔다
fn url_decode(s: &str) -> String {
    String::from_utf8(crate::import::percent_decode(&s.replace('+', " "))).unwrap_or_else(|_| s.to_string())
}

/// 가상 호스트 방식(bucket.host)에 쓸 수 있는 버킷 이름인지 (점이 있으면 인증서가 맞지 않아 쓰지 않음)
fn dns_bucket(b: &str) -> bool {
    (3..=63).contains(&b.len())
        && b.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !b.starts_with('-')
        && !b.ends_with('-')
}

impl S3Conn {
    /// 이 버킷에 쓸 리전 (알아낸 것이 있으면 그것)
    fn region_for(&self, bucket: Option<&str>) -> String {
        bucket.and_then(|b| self.regions().get(b).cloned()).unwrap_or_else(|| self.region.clone())
    }

    fn regions(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.regions.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// (스킴, Host 헤더 값, 정규 URI 경로)
    fn target(&self, bucket: Option<&str>, key: &str, region: &str) -> Result<(String, String, String), S3Err> {
        // URL 해석기가 "."·".." 경로 조각을 정리해 버리므로 이런 키는 다룰 수 없다
        if key.split('/').any(|s| s == "." || s == "..") {
            return Err(S3Err::local(format!("Object keys with '.' or '..' path segments are not supported: {}", key)));
        }
        let (scheme, base, ip) = match &self.endpoint {
            Some(e) => (e.scheme.clone(), e.host.clone(), e.ip),
            None => {
                let domain = if region.starts_with("cn-") { "amazonaws.com.cn" } else { "amazonaws.com" };
                ("https".to_string(), format!("s3.{}.{}", region, domain), false)
            }
        };
        let enc_key = sigv4::uri_encode(key, true);
        Ok(match bucket {
            None => (scheme, base, "/".to_string()),
            Some(b) if !self.path_style && !ip && dns_bucket(b) => (scheme, format!("{}.{}", b, base), format!("/{}", enc_key)),
            Some(b) => {
                let path = if key.is_empty() {
                    format!("/{}", sigv4::uri_encode(b, false))
                } else {
                    format!("/{}/{}", sigv4::uri_encode(b, false), enc_key)
                };
                (scheme, base, path)
            }
        })
    }

    /// 서명해서 보낸다. 2xx가 아니면 오류 본문을 해석해 S3Err로 돌려준다.
    /// 버킷이 다른 리전에 있다는 응답이면 그 리전을 기억하고 한 번 다시 보낸다.
    async fn send(&self, req: Req<'_>) -> Result<reqwest::Response, S3Err> {
        let Req { method, bucket, key, query, headers, body, unsigned } = req;
        let mut body = Some(body);
        let mut retried = false;
        loop {
            let region = self.region_for(bucket);
            let (scheme, host, uri) = self.target(bucket, key, &region)?;
            let cq = sigv4::canonical_query(&query);
            let b = body.as_deref().unwrap_or(&[]);
            let payload_hash = if b.is_empty() {
                EMPTY_SHA256.to_string()
            } else if unsigned && scheme == "https" {
                "UNSIGNED-PAYLOAD".to_string()
            } else {
                sigv4::sha256_hex(b)
            };
            let amz_date = sigv4::amz_date(crate::ssh_logger::now_secs());
            let mut sign_headers: Vec<(String, String)> = vec![
                ("host".into(), host.clone()),
                ("x-amz-content-sha256".into(), payload_hash.clone()),
                ("x-amz-date".into(), amz_date.clone()),
            ];
            sign_headers.extend(headers.iter().map(|(k, v)| (k.to_string(), v.clone())));
            let auth = sigv4::authorization(&self.access_key, &self.secret_key, &amz_date, &region, method.as_str(), &uri, &cq, &sign_headers, &payload_hash);

            let url_s = if cq.is_empty() { format!("{}://{}{}", scheme, host, uri) } else { format!("{}://{}{}?{}", scheme, host, uri, cq) };
            let url = reqwest::Url::parse(&url_s).map_err(|e| S3Err::local(format!("Invalid request URL: {}", e)))?;
            // 큰 본문(PUT·UploadPart)은 업로드용 클라이언트로 보내고 크기에 맞춘 제한 시간을 둔다
            let upload = unsigned && !b.is_empty();
            let mut rb = if upload {
                self.upload_client.request(method.clone(), url).timeout(upload_timeout(b.len()))
            } else {
                self.client.request(method.clone(), url)
            };
            for (k, v) in &sign_headers {
                rb = rb.header(k.as_str(), v.as_str());
            }
            rb = rb.header("authorization", auth);
            // 리전을 아직 모르는 버킷이면 다시 보낼 수 있게 본문을 복사해 둔다 (보통 목록을 먼저 읽어서 이미 알고 있음)
            let can_retry = !retried && bucket.is_some_and(|b| !self.regions().contains_key(b));
            let send_body = if can_retry { body.clone().unwrap_or_default() } else { body.take().unwrap_or_default() };
            if method == Method::PUT || method == Method::POST {
                rb = rb.header("content-length", send_body.len().to_string());
                rb = rb.body(send_body);
            }
            let resp = rb.send().await.map_err(net_err)?;
            let status = resp.status();
            if status.is_success() {
                // 이 리전으로 통했으니 기억해 둔다 (다음부터 다시 보낼 대비로 본문을 복사하지 않음)
                if let Some(b) = bucket {
                    self.regions().entry(b.to_string()).or_insert(region);
                }
                return Ok(resp);
            }

            let hdr_region = resp.headers().get("x-amz-bucket-region").and_then(|v| v.to_str().ok()).map(|s| s.to_string());
            let mut err = parse_error(status.as_u16(), &resp.bytes().await.unwrap_or_default());
            err.region = hdr_region.or(err.region);
            let region_problem = matches!(status.as_u16(), 301 | 307)
                || (status.as_u16() == 400 && (err.code == "AuthorizationHeaderMalformed" || err.code.is_empty()));
            if let (Some(b), Some(r), true, false) = (bucket, err.region.clone(), region_problem, retried) {
                if !r.is_empty() && r != region {
                    self.regions().insert(b.to_string(), r);
                    if body.is_some() {
                        retried = true;
                        continue;
                    }
                }
            }
            if matches!(status.as_u16(), 301 | 307) && err.message.is_empty() {
                err.message = match &err.region {
                    Some(r) => format!("The bucket is in region {}. Try again.", r),
                    None => "The bucket must be accessed through a different endpoint (check the region or endpoint)".into(),
                };
            }
            return Err(err);
        }
    }

    /// 보내고 XML 본문을 읽는다. 200이어도 본문이 <Error>면 오류 (CompleteMultipartUpload·CopyObject)
    async fn send_xml(&self, req: Req<'_>) -> Result<Xml, S3Err> {
        let resp = self.send(req).await?;
        let status = resp.status().as_u16();
        let data = resp.bytes().await.map_err(net_err)?;
        let text = String::from_utf8_lossy(&data);
        let x = Xml::parse(&text).map_err(S3Err::local)?;
        if x.name == "Error" {
            return Err(parse_error(status, &data));
        }
        Ok(x)
    }

    // ── S3 작업 ──

    /// 버킷 목록 (이름, 만든 시각)
    async fn list_buckets(&self) -> Result<Vec<(String, Option<i64>)>, S3Err> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut req = Req::new(Method::GET, None, "");
            if let Some(t) = &token {
                req = req.q("continuation-token", t.clone());
            }
            let x = self.send_xml(req).await?;
            if let Some(bs) = x.child("Buckets") {
                for b in bs.all("Bucket") {
                    out.push((b.get("Name"), sigv4::parse_iso8601(&b.get("CreationDate"))));
                }
            }
            let next = x.get("ContinuationToken");
            if next.is_empty() || token.as_deref() == Some(next.as_str()) {
                break;
            }
            token = Some(next);
        }
        Ok(out)
    }

    /// ListObjectsV2. 모든 페이지를 읽는다 (limit가 있으면 첫 페이지만, 그 개수까지).
    /// 돌려주는 것: (객체 목록, 공통 접두어 목록)
    async fn list_objects(&self, bucket: &str, prefix: &str, delimiter: bool, limit: Option<u32>) -> Result<(Vec<Obj>, Vec<String>), S3Err> {
        let mut objs = Vec::new();
        let mut prefixes = Vec::new();
        let mut token: Option<String> = None;
        loop {
            // 키를 URL 인코딩해서 받는다 (CR 같은 XML에 그대로 넣을 수 없는 글자가 든 키도 바뀌지 않게)
            let mut req = Req::new(Method::GET, Some(bucket), "").q("list-type", "2").q("encoding-type", "url");
            if !prefix.is_empty() {
                req = req.q("prefix", prefix);
            }
            if delimiter {
                req = req.q("delimiter", "/");
            }
            if let Some(n) = limit {
                req = req.q("max-keys", n.to_string());
            }
            if let Some(t) = &token {
                req = req.q("continuation-token", t.clone());
            }
            let x = self.send_xml(req).await?;
            // 서버가 인코딩했다고 알려 준 경우에만 푼다 (encoding-type을 무시하는 서버도 있음)
            let encoded = x.get("EncodingType").trim().eq_ignore_ascii_case("url");
            let dec = |s: String| if encoded { url_decode(&s) } else { s };
            for c in x.all("Contents") {
                objs.push(Obj {
                    key: dec(c.get("Key")),
                    size: c.get("Size").trim().parse().unwrap_or(0),
                    modified: sigv4::parse_iso8601(&c.get("LastModified")),
                });
            }
            for p in x.all("CommonPrefixes") {
                prefixes.push(dec(p.get("Prefix")));
            }
            let truncated = x.get("IsTruncated").trim().eq_ignore_ascii_case("true");
            let next = x.get("NextContinuationToken");
            if limit.is_some() || !truncated || next.is_empty() || token.as_deref() == Some(next.as_str()) {
                break;
            }
            token = Some(next);
        }
        Ok((objs, prefixes))
    }

    /// 객체 크기 (없으면 None)
    async fn head_object(&self, bucket: &str, key: &str) -> Result<Option<u64>, S3Err> {
        match self.send(Req::new(Method::HEAD, Some(bucket), key)).await {
            Ok(resp) => Ok(Some(
                resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|s| s.parse().ok()).unwrap_or(0),
            )),
            Err(e) if e.status == 404 => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn put_object(&self, bucket: &str, key: &str, body: Vec<u8>) -> Result<(), S3Err> {
        self.send(Req::new(Method::PUT, Some(bucket), key).body(body, true)).await.map(|_| ())
    }

    async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), S3Err> {
        self.send(Req::new(Method::DELETE, Some(bucket), key)).await.map(|_| ())
    }

    async fn create_multipart(&self, bucket: &str, key: &str) -> Result<String, S3Err> {
        let x = self.send_xml(Req::new(Method::POST, Some(bucket), key).q("uploads", "")).await?;
        let id = x.get("UploadId");
        if id.is_empty() {
            return Err(S3Err::local("The server did not return an upload id"));
        }
        Ok(id)
    }

    async fn upload_part(&self, bucket: &str, key: &str, upload_id: &str, n: u64, body: Vec<u8>) -> Result<String, S3Err> {
        let resp = self
            .send(Req::new(Method::PUT, Some(bucket), key).q("partNumber", n.to_string()).q("uploadId", upload_id).body(body, true))
            .await?;
        resp.headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string())
            .ok_or_else(|| S3Err::local("The server did not return an ETag for the uploaded part"))
    }

    async fn complete_multipart(&self, bucket: &str, key: &str, upload_id: &str, parts: &[(u64, String)]) -> Result<(), S3Err> {
        let mut xml = String::from("<CompleteMultipartUpload xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">");
        for (n, etag) in parts {
            xml.push_str(&format!("<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>", n, quick_xml::escape::escape(etag.as_str())));
        }
        xml.push_str("</CompleteMultipartUpload>");
        self.send_xml(Req::new(Method::POST, Some(bucket), key).q("uploadId", upload_id).body(xml.into_bytes(), false))
            .await
            .map(|_| ())
    }

    /// 멀티파트 업로드 중단. 실패하면 올리다 만 조각이 버킷에 남으므로(AWS는 요금이 붙음) 부르는 쪽이 오류 문구에 남긴다
    async fn abort_multipart(&self, bucket: &str, key: &str, upload_id: &str) -> Result<(), S3Err> {
        match self.send(Req::new(Method::DELETE, Some(bucket), key).q("uploadId", upload_id)).await {
            // 그런 업로드가 없으면 이미 끝났거나 중단된 것이라 남은 조각이 없다 (마무리 요청이 가 있는 사이에 취소했거나 그 답을 받지 못했을 때)
            Err(e) if e.status == 404 => Ok(()),
            r => r.map(|_| ()),
        }
    }

    /// 서버 안에서 복사 (5 GiB를 넘으면 UploadPartCopy로 나눠서)
    async fn copy_object(&self, src_bucket: &str, src_key: &str, dst_bucket: &str, dst_key: &str, size: u64) -> Result<(), S3Err> {
        let source = format!("/{}/{}", src_bucket, sigv4::uri_encode(src_key, true));
        if size <= COPY_MAX {
            return self.send_xml(Req::new(Method::PUT, Some(dst_bucket), dst_key).h("x-amz-copy-source", source)).await.map(|_| ());
        }
        let part = COPY_PART.max(size.div_ceil(MAX_PARTS));
        let upload_id = self.create_multipart(dst_bucket, dst_key).await?;
        let mut r = async {
            let mut parts = Vec::new();
            let mut start = 0u64;
            let mut n = 1u64;
            while start < size {
                let end = (start + part).min(size) - 1;
                let x = self
                    .send_xml(
                        Req::new(Method::PUT, Some(dst_bucket), dst_key)
                            .q("partNumber", n.to_string())
                            .q("uploadId", upload_id.as_str())
                            .h("x-amz-copy-source", source.clone())
                            .h("x-amz-copy-source-range", format!("bytes={}-{}", start, end)),
                    )
                    .await?;
                let etag = x.get("ETag");
                if etag.is_empty() {
                    return Err(S3Err::local("The server did not return an ETag for the copied part"));
                }
                parts.push((n, etag));
                start = end + 1;
                n += 1;
            }
            self.complete_multipart(dst_bucket, dst_key, &upload_id, &parts).await
        }
        .await;
        if let Err(e) = &mut r {
            if let Err(a) = self.abort_multipart(dst_bucket, dst_key, &upload_id).await {
                e.message = format!("{} ({})", e.message, abort_failed(&a));
            }
        }
        r
    }

    /// 버킷 만들기 (AWS에서 us-east-1이 아니면 LocationConstraint 필요)
    async fn create_bucket(&self, bucket: &str) -> Result<(), S3Err> {
        let region = self.region.as_str();
        let body = if region == "us-east-1" || region == "auto" {
            Vec::new()
        } else {
            format!(
                "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><LocationConstraint>{}</LocationConstraint></CreateBucketConfiguration>",
                quick_xml::escape::escape(region)
            )
            .into_bytes()
        };
        self.send(Req::new(Method::PUT, Some(bucket), "").body(body, false)).await.map(|_| ())
    }

    /// 접두어 아래(하위 포함) 모든 객체
    async fn list_all(&self, bucket: &str, prefix: &str) -> Result<Vec<Obj>, S3Err> {
        self.list_objects(bucket, prefix, false, None).await.map(|(o, _)| o)
    }
}

/// 멀티파트 중단이 실패했을 때 원래 오류 뒤에 붙이는 안내
fn abort_failed(e: &S3Err) -> String {
    format!("failed to abort the multipart upload, incomplete parts may remain in the bucket: {}", e)
}

struct Obj {
    key: String,
    size: u64,
    modified: Option<i64>,
}

// ─── 가상 경로 ───────────────────────────────────────────────────────────────

/// "/bucket/a/b" → (Some("bucket"), "a/b"), "/" → (None, "")
fn split(path: &str) -> (Option<String>, String) {
    let p = path.trim_start_matches('/');
    let (bucket, key) = p.split_once('/').unwrap_or((p, ""));
    (Some(bucket.to_string()).filter(|b| !b.is_empty()), key.to_string())
}

/// 폴더 키 → 목록 접두어 ("" 또는 "a/b/")
fn dir_prefix(key: &str) -> String {
    if key.is_empty() || key.ends_with('/') {
        key.to_string()
    } else {
        format!("{}/", key)
    }
}

fn need_bucket(path: &str) -> Result<(String, String), String> {
    match split(path) {
        (Some(b), k) => Ok((b, k)),
        (None, _) => Err("Open a bucket first (this is the bucket list)".into()),
    }
}

// ─── 명령 ───────────────────────────────────────────────────────────────────

/// S3 접속: 접속 정보를 확인하고 시작 경로("/" 또는 "/<bucket>/")를 돌려준다
#[tauri::command]
pub async fn connect_s3(state: tauri::State<'_, AppState>, session_id: String, opts: S3ConnectOpts) -> Result<String, String> {
    let access_key = opts.access_key.trim().to_string();
    let secret_key = opts.secret_key.trim().to_string();
    if access_key.is_empty() || secret_key.is_empty() {
        return Err("Access Key and Secret Key are required".into());
    }
    let region = if opts.region.trim().is_empty() { "us-east-1".to_string() } else { opts.region.trim().to_string() };
    let endpoint = parse_endpoint(&opts.endpoint)?;
    let bucket = opts.bucket.trim().trim_matches('/').to_string();
    let label = match &endpoint {
        Some(e) => format!("{}://{}", e.scheme, e.host),
        None => format!("s3.{}.amazonaws.com", region),
    };
    // 로그 파일 이름에는 포트를 빼고 적는다
    let log_host = match &endpoint {
        Some(e) => e.host.rsplit_once(':').filter(|(_, p)| p.parse::<u16>().is_ok()).map_or(e.host.as_str(), |(h, _)| h).to_string(),
        None => label.clone(),
    };

    let (client, upload_client) = http_client().await?;
    let conn = S3Conn {
        client,
        upload_client,
        access_key: access_key.clone(),
        secret_key,
        region: region.clone(),
        endpoint,
        path_style: opts.path_style,
        regions: Mutex::new(HashMap::new()),
    };

    // 가벼운 요청으로 키가 맞는지 확인한다. 버킷 목록 권한이 없는 키도 있으므로 버킷을 지정했으면 그 버킷만 확인
    let start = if bucket.is_empty() {
        conn.list_buckets().await?;
        "/".to_string()
    } else {
        conn.list_objects(&bucket, "", false, Some(1)).await?;
        format!("/{}/", bucket)
    };

    state.s3_manager.insert(session_id.clone(), conn);
    crate::sftp::start_file_log(&state, &session_id, &log_host, &access_key, crate::session::SessionType::S3).await;
    log(
        &state,
        &session_id,
        &format!("CONNECT {}@{} [region {}{}] (start {})", access_key, label, region, if opts.path_style { ", path-style" } else { "" }, start),
    )
    .await;
    Ok(start)
}

pub async fn list_dir(c: &S3Conn, path: &str) -> Result<Vec<FileEntry>, String> {
    let mut files: Vec<FileEntry> = Vec::new();
    // 크기가 없으면 폴더(또는 버킷)
    let mut add = |path: String, name: &str, size: Option<u64>, modified: Option<i64>| {
        files.push(FileEntry {
            path,
            name: name.to_string(),
            is_dir: size.is_none(),
            size: size.unwrap_or(0),
            modified: modified.map(format_time).unwrap_or_default(),
            permissions: String::new(),
        });
    };
    match split(path) {
        (None, _) => {
            for (name, created) in c.list_buckets().await? {
                add(format!("/{}", name), &name, None, created);
            }
        }
        (Some(bucket), key) => {
            let prefix = dir_prefix(&key);
            let (objs, prefixes) = c.list_objects(&bucket, &prefix, true, None).await?;
            let base = format!("/{}/{}", bucket, prefix);
            // 객체 "a"와 폴더 "a/"가 함께 있을 수 있다. 화면은 경로로 줄을 가리므로(고르기, 지우기) 그때는 폴더의 경로를 "/"로 끝낸다
            let objects: HashSet<&str> = objs.iter().filter_map(|o| o.key.strip_prefix(prefix.as_str())).collect();
            let dir_path = |name: &str| format!("{}{}{}", base, name, if objects.contains(name) { "/" } else { "" });
            let mut dirs = HashSet::new();
            for p in prefixes {
                let name = p.strip_prefix(prefix.as_str()).unwrap_or(&p).trim_end_matches('/').to_string();
                // 이름이 빈 폴더("a//b"처럼 "/"가 겹친 키)는 경로로 나타낼 수 없어 보여 주지 않는다 (지원하지 않음)
                if name.is_empty() || !dirs.insert(name.clone()) {
                    continue;
                }
                add(dir_path(&name), &name, None, None);
            }
            for o in &objs {
                // 지금 보고 있는 폴더 자신의 표시 객체("a/b/")는 빼고
                let Some(rest) = o.key.strip_prefix(prefix.as_str()) else { continue };
                if rest.is_empty() {
                    continue;
                }
                // "/"로 끝나는 객체는 폴더 표시. 규격대로면 위의 접두어 목록으로 오지만, 객체로도 주는 서버가 있을 수 있다
                if let Some(name) = rest.strip_suffix('/') {
                    if !name.is_empty() && !name.contains('/') && dirs.insert(name.to_string()) {
                        add(dir_path(name), name, None, o.modified);
                    }
                    continue;
                }
                add(format!("{}{}", base, rest), rest, Some(o.size), o.modified);
            }
        }
    }
    Ok(files)
}

pub async fn mkdir(c: &S3Conn, path: &str) -> Result<(), String> {
    let (bucket, key) = split(path);
    let bucket = bucket.ok_or("Cannot create a folder here")?;
    if key.is_empty() {
        // 버킷 목록에서 "새 폴더" = 새 버킷
        c.create_bucket(&bucket).await?;
        return Ok(());
    }
    // 0바이트 "이름/" 객체가 폴더 표시가 된다
    c.put_object(&bucket, &dir_prefix(&key), Vec::new()).await?;
    Ok(())
}

pub async fn rename(c: &S3Conn, old_path: &str, new_path: &str) -> Result<(), String> {
    let (ob, ok) = split(old_path);
    let (nb, nk) = split(new_path);
    let (Some(ob), Some(nb)) = (ob, nb) else { return Err("Cannot rename here".into()) };
    if ok.is_empty() || nk.is_empty() {
        return Err("S3 buckets cannot be renamed".into());
    }
    let (ok, nk) = (ok.trim_end_matches('/').to_string(), nk.trim_end_matches('/').to_string());
    if ob == nb && ok == nk {
        return Ok(());
    }

    let exists = || format!("{} already exists", split_parent(new_path).1);
    // 원본을 지우지 못하면 둘 다 남는다. 복사한 것을 도로 지우지는 않는다: 지웠다는 답만 받지 못한 것이면 원본은 이미 없다
    let undeleted = |e: String| format!("Copied to {}, but the original was not deleted: {}", split_parent(new_path).1, e);
    // 파일(객체)인지 먼저 본다. "/"로 끝나면 같은 이름의 객체가 따로 있는 폴더다 (list_dir)
    let size = if old_path.ends_with('/') { None } else { c.head_object(&ob, &ok).await? };
    if let Some(size) = size {
        // 같은 이름의 폴더도 막는다: 그대로 두면 파일 "b"와 폴더 "b/"가 함께 생긴다 (아래 폴더 이름 바꾸기, SFTP·FTP와 같다)
        if c.head_object(&nb, &nk).await?.is_some() || !c.list_objects(&nb, &dir_prefix(&nk), false, Some(1)).await?.0.is_empty() {
            return Err(exists());
        }
        c.copy_object(&ob, &ok, &nb, &nk, size).await?;
        return c.delete_object(&ob, &ok).await.map_err(|e| undeleted(e.into()));
    }

    // 폴더(접두어): 안의 객체를 모두 복사한 뒤 원본을 지운다
    let (op, np) = (dir_prefix(&ok), dir_prefix(&nk));
    if ob == nb && np.starts_with(op.as_str()) {
        return Err("Cannot move a folder into itself".into());
    }
    let objs = c.list_all(&ob, &op).await?;
    if objs.is_empty() {
        return Err(format!("Not found: {}", old_path));
    }
    if !c.list_objects(&nb, &np, false, Some(1)).await?.0.is_empty() || c.head_object(&nb, &nk).await?.is_some() {
        return Err(exists());
    }
    // 서버가 준 키가 접두어로 시작하지 않으면(비정상 응답) 아무것도 바꾸지 않고 멈춘다
    let mut pairs: Vec<(&Obj, String)> = Vec::with_capacity(objs.len());
    for o in &objs {
        let Some(rel) = o.key.strip_prefix(op.as_str()) else {
            return Err(format!("Unexpected object key from the server: {}", o.key));
        };
        pairs.push((o, format!("{}{}", np, rel)));
    }
    // 한꺼번에 몇 개씩 복사한다. 큰 객체는 서버가 복사하는 데 오래 걸려, 함께 시키면 응답 제한 시간을 넘길 수 있으므로 하나씩 한다.
    // 복사하다 실패하면 그때까지 새 이름으로 복사한 것을 지워서 처음 상태로 돌린다 (원본은 아직 하나도 지우지 않았다).
    // 그대로 두면 반쯤 복사된 폴더가 남고, 다시 시도해도 "already exists"에 막힌다
    let (small, large): (Vec<_>, Vec<_>) = pairs.into_iter().partition(|(o, _)| o.size <= SINGLE_PUT_MAX);
    let mut copied: Vec<String> = Vec::new();
    for group in small.chunks(PARALLEL).chain(large.chunks(1)) {
        let results = join_all(group.iter().map(|(o, dst)| c.copy_object(&ob, &o.key, &nb, dst, o.size))).await;
        let mut failed = None;
        for ((_, dst), r) in group.iter().zip(results) {
            // 응답을 받지 못했거나(연결 문제·시간 초과) 서버 오류면 실패한 복사도 서버에는 만들어졌을 수 있으므로 함께 지운다
            if r.as_ref().err().is_none_or(|e| e.status == 0 || e.status >= 500) {
                copied.push(dst.clone());
            }
            failed = failed.or(r.err());
        }
        let Some(e) = failed else { continue };
        // 지우는 것은 위에서 비어 있음을 확인한 새 접두어 아래에 이번에 만든 키뿐이다.
        // 원본 접두어 아래의 키는 (위 검사로 있을 수 없지만) 절대 지우지 않는다
        copied.retain(|k| nb != ob || !k.starts_with(op.as_str()));
        if copied.is_empty() {
            return Err(e.into());
        }
        let n = copied.len();
        return Err(match delete_keys(c, &nb, copied).await {
            Ok(()) => format!("{} (nothing was renamed; the partial copy was removed)", e),
            Err(d) => format!("{} (partially copied: up to {} objects remain under {} - {})", e, n, split_parent(new_path).1, d),
        });
    }
    delete_keys(c, &ob, objs.into_iter().map(|o| o.key).collect()).await.map_err(undeleted)
}

/// 객체 여러 개를 동시에 몇 개씩 지운다 (DeleteObjects는 Content-MD5가 필요해 하나씩 보냄)
async fn delete_keys(c: &S3Conn, bucket: &str, keys: Vec<String>) -> Result<(), String> {
    let results: Vec<Result<(), String>> = stream::iter(keys)
        .map(|k| async move { c.delete_object(bucket, &k).await.map_err(|e| format!("Failed to delete {}: {}", k, e)) })
        .buffer_unordered(PARALLEL)
        .collect()
        .await;
    results.into_iter().collect()
}

pub async fn delete(c: &S3Conn, path: &str, is_dir: bool) -> Result<(), String> {
    let (bucket, key) = split(path);
    let bucket = bucket.ok_or("Cannot delete the bucket list")?;
    if key.trim_end_matches('/').is_empty() {
        // 버킷: 비어 있을 때만 지운다
        if !c.list_objects(&bucket, "", false, Some(1)).await?.0.is_empty() {
            return Err(format!("Bucket {} is not empty. Delete its contents first.", bucket));
        }
        c.send(Req::new(Method::DELETE, Some(&bucket), "")).await?;
        // 같은 이름으로 다른 리전에 다시 만들 수 있다
        c.regions().remove(&bucket);
        return Ok(());
    }
    if is_dir {
        let prefix = dir_prefix(&key);
        let keys: Vec<String> = c.list_all(&bucket, &prefix).await?.into_iter().map(|o| o.key).collect();
        return delete_keys(c, &bucket, keys).await;
    }
    c.delete_object(&bucket, &key).await?;
    Ok(())
}

// ─── 전송 ───────────────────────────────────────────────────────────────────

/// 객체 하나를 로컬로. "<이름>.part"에 받은 뒤 다 받으면 원래 이름으로 바꾼다
/// (".part" 이름이 이미 있으면 덮어쓰지 않고 다른 임시 이름을 쓴다 — create_part)
async fn copy_down(c: &S3Conn, bucket: &str, key: &str, local: &Path, t: &mut Tracker<'_>, transfer_id: &str) -> Result<(), String> {
    // 요청이 실패하면 임시 파일을 만들지 않는다
    let resp = cancellable(transfer_id, c.send(Req::new(Method::GET, Some(bucket), key))).await??;
    let (part, dst) = create_part(local).await?;
    let r = copy_down_to(resp, dst, &part, t, transfer_id).await;
    finish_part(r, &part, local).await
}

/// resp: GET 응답, dst: 이미 만들어 둔 임시 파일, local: 그 경로 (오류 문구용)
async fn copy_down_to(
    mut resp: reqwest::Response,
    mut dst: tokio::fs::File,
    local: &Path,
    t: &mut Tracker<'_>,
    transfer_id: &str,
) -> Result<(), String> {
    loop {
        let chunk = cancellable(transfer_id, resp.chunk()).await?.map_err(|e| format!("Download failed: {}", net_err(e)))?;
        let Some(chunk) = chunk else { break };
        dst.write_all(&chunk).await.map_err(|e| format!("Failed to write {}: {}", local.display(), e))?;
        t.add(chunk.len());
    }
    dst.flush().await.map_err(|e| format!("Failed to write {}: {}", local.display(), e))
}

/// 로컬 파일 하나를 올린다. 16 MiB 이하는 PUT 한 번, 넘으면 멀티파트 (실패·취소 시 AbortMultipartUpload)
async fn copy_up(c: &S3Conn, local: &Path, bucket: &str, key: &str, size: u64, t: &mut Tracker<'_>, transfer_id: &str) -> Result<(), String> {
    let read_err = |e: std::io::Error| format!("Failed to read {}: {}", local.display(), e);
    if size <= SINGLE_PUT_MAX {
        let data = tokio::fs::read(local).await.map_err(read_err)?;
        let n = data.len();
        cancellable(transfer_id, c.put_object(bucket, key, data)).await??;
        t.add(n);
        return Ok(());
    }

    // 조각 크기: 16 MiB, 조각이 10000개를 넘으면 MiB 단위로 키운다
    let mib = 1024 * 1024;
    let part_size = PART_SIZE.max(size.div_ceil(MAX_PARTS).div_ceil(mib) * mib);
    let mut file = tokio::fs::File::open(local).await.map_err(read_err)?;
    let upload_id = c.create_multipart(bucket, key).await?;
    let r: Result<(), String> = async {
        let mut parts: Vec<(u64, String)> = Vec::new();
        let mut n = 1u64;
        loop {
            let mut buf = Vec::with_capacity(part_size as usize);
            (&mut file).take(part_size).read_to_end(&mut buf).await.map_err(read_err)?;
            if buf.is_empty() && n > 1 {
                break;
            }
            if n > MAX_PARTS {
                return Err(format!("{} grew too large while uploading", local.display()));
            }
            let len = buf.len();
            let etag = cancellable(transfer_id, c.upload_part(bucket, key, &upload_id, n, buf)).await??;
            parts.push((n, etag));
            t.add(len);
            if (len as u64) < part_size {
                break;
            }
            n += 1;
        }
        cancellable(transfer_id, c.complete_multipart(bucket, key, &upload_id, &parts)).await??;
        Ok(())
    }
    .await;
    match r {
        Ok(()) => Ok(()),
        // 취소("CANCELLED")도 앞머리는 그대로 두고 뒤에 붙인다 (화면은 앞머리로 취소를 알아본다)
        Err(e) => match c.abort_multipart(bucket, key, &upload_id).await {
            Ok(()) => Err(e),
            Err(a) => Err(format!("{} ({})", e, abort_failed(&a))),
        },
    }
}

/// 원격 객체·폴더들을 로컬로 받는다 (sftp_download와 같은 규칙)
pub async fn download(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    c: &S3Conn,
    session_id: &str,
    transfer_id: &str,
    items: &[RemoteItem],
    local_dir: Option<&str>,
    local_file: Option<&str>,
    overwrite: bool,
) -> Result<TransferResult, String> {
    // 1) 받을 파일 목록: (버킷, 키, 로컬 경로, 크기)
    let mut skipped = 0;
    let mut jobs: Vec<(String, String, PathBuf, u64)> = Vec::new();
    let mut make_dirs: Vec<PathBuf> = Vec::new();
    let save_as = local_file.filter(|_| items.len() == 1 && !items[0].is_dir);
    for item in items {
        let (bucket, key) = split(&item.path);
        let bucket = bucket.ok_or("Cannot download the bucket list")?;
        let local = local_target(item, save_as, local_dir)?;
        if item.is_dir {
            make_dirs.push(local.clone());
            let prefix = dir_prefix(&key);
            for o in cancellable(transfer_id, c.list_all(&bucket, &prefix)).await?? {
                // 접두어로 시작하지 않는 키(비정상 응답)는 어디에 둘지 알 수 없어 건너뛴다
                let Some(rel) = o.key.strip_prefix(prefix.as_str()) else {
                    skipped += 1;
                    continue;
                };
                if rel.is_empty() {
                    continue;
                }
                let is_marker = rel.ends_with('/');
                let rel = rel.trim_end_matches('/');
                // 로컬 이름으로 쓸 수 없는 조각("..", 빈 조각, 금지 문자)이 있으면 건너뛴다
                if rel.split('/').any(|s| safe_local_name(s).is_err()) {
                    skipped += 1;
                    continue;
                }
                let target = local.join(rel);
                if is_marker {
                    make_dirs.push(target);
                } else {
                    if let Some(parent) = target.parent() {
                        make_dirs.push(parent.to_path_buf());
                    }
                    jobs.push((bucket.clone(), o.key, target, o.size));
                }
            }
        } else {
            jobs.push((bucket, key, local, item.size));
        }
    }
    // 같은 이름의 로컬 파일이 있으면 먼저 묻는다 (다른 이름으로 저장은 저장 창이 이미 물어봄)
    if !overwrite && save_as.is_none() {
        not_cancelled(transfer_id)?;
        // 네트워크 드라이브에서는 파일마다 오래 걸릴 수 있다
        jobs = blocking(move || check_existing(jobs.iter().map(|j| &j.2)).map(|()| jobs)).await?;
    }
    make_dirs.sort();
    make_dirs.dedup();
    for d in &make_dirs {
        tokio::fs::create_dir_all(d).await.map_err(|e| format!("Failed to create {}: {}", d.display(), e))?;
    }

    // 2) 차례로 받기
    let mut t = Tracker::new(app, transfer_id, jobs.iter().map(|j| j.3));
    let mut twins = CaseTwins::new(&make_dirs);
    for (bucket, key, local, _) in &jobs {
        if twins.seen(local) {
            skipped += 1;
            log(state, session_id, &format!("DOWNLOAD /{}/{} - {}", bucket, key, CaseTwins::SKIPPED)).await;
            continue;
        }
        t.start(split_parent(key).1);
        let r = copy_down(c, bucket, key, local, &mut t, transfer_id).await;
        log_result(state, session_id, format!("DOWNLOAD /{}/{} -> {}", bucket, key, local.display()), r).await?;
        t.file_done();
    }
    Ok(t.result(skipped))
}

/// 폴더(접두어)에 있는 이름들 (파일과 폴더)
async fn names_in(c: &S3Conn, bucket: &str, prefix: &str) -> Result<HashSet<String>, S3Err> {
    let (objs, prefixes) = c.list_objects(bucket, prefix, true, None).await?;
    let paths = objs.into_iter().map(|o| o.key).chain(prefixes);
    Ok(paths.filter_map(|p| p.strip_prefix(prefix).map(|n| n.trim_end_matches('/').to_string())).filter(|n| !n.is_empty()).collect())
}

/// 로컬 파일·폴더들을 원격 폴더(remote_dir)로 올린다 (sftp_upload와 같은 규칙)
pub async fn upload(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    c: &S3Conn,
    session_id: &str,
    transfer_id: &str,
    local_paths: Vec<String>,
    remote_dir: String,
    overwrite: bool,
) -> Result<TransferResult, String> {
    // 버킷 목록("/")에는 올릴 수 없다
    need_bucket(&remote_dir)?;
    // 1) 올릴 파일 목록 (폴더는 안쪽까지)
    let (jobs, make_dirs, mut skipped) = crate::sftp::collect_upload_async(local_paths, remote_dir, transfer_id.to_string()).await?;
    // 같은 이름이 있으면 먼저 묻는다 (폴더마다 목록을 한 번씩만 읽음)
    if !overwrite {
        let mut dirs: Vec<&str> = jobs.iter().map(|j| split_parent(&j.1).0).collect();
        dirs.sort_unstable();
        dirs.dedup();
        let mut listed: HashMap<&str, HashSet<String>> = HashMap::new();
        for group in dirs.chunks(PARALLEL) {
            let lists = join_all(group.iter().map(|dir| async move {
                let (b, k) = need_bucket(dir).map_err(S3Err::local)?;
                names_in(c, &b, &dir_prefix(&k)).await
            }));
            for (&dir, names) in group.iter().zip(cancellable(transfer_id, lists).await?) {
                let names = match names {
                    Ok(n) => n,
                    // 목록 권한이 없는 키(올리기만 되는 키 등, 403)나 없는 버킷(404)은 확인할 방법이 없다.
                    // 정상 올리기가 막히지 않게 겹치는 것이 없는 것으로 본다 (S3는 없는 폴더의 목록을 오류가 아니라 빈 목록으로 준다)
                    Err(e) if matches!(e.status, 403 | 404) => HashSet::new(),
                    // 그 밖의 오류(연결 문제, 서버 오류) → 확인하지 못한 채 덮어쓰지 않고 멈춘다
                    Err(e) => return Err(format!("Failed to list {}: {}", dir, e)),
                };
                listed.insert(dir, names);
            }
        }
        let existing: Vec<String> = jobs.iter().map(|j| split_parent(&j.1)).filter(|(dir, name)| listed[dir].contains(*name)).map(|(_, name)| name.to_string()).collect();
        not_cancelled(transfer_id)?;
        none_exists(&existing)?;
    }
    // 빈 폴더는 폴더 표시 객체("이름/")를 만들어야 보인다 (안에 파일이 있으면 필요 없음)
    // 안에 무엇이 있는 폴더 = 올릴 파일·폴더 경로의 상위 경로들 (한 번만 모아 둔다)
    let mut parents: HashSet<&str> = HashSet::new();
    for p in jobs.iter().map(|j| j.1.as_str()).chain(make_dirs.iter().map(|d| d.as_str())) {
        let mut cur = p;
        while let Some((up, _)) = cur.rsplit_once('/') {
            // 이미 넣은 경로면 그 위쪽도 모두 들어 있다
            if !parents.insert(up) {
                break;
            }
            cur = up;
        }
    }
    for d in &make_dirs {
        if !parents.contains(d.as_str()) {
            not_cancelled(transfer_id)?;
            let (b, k) = need_bucket(d)?;
            // 이미 있으면 같은 내용으로 덮어쓴다. 실패하면 그 빈 폴더만 빠지므로 멈추지 않고 건너뛴 수에 더한다
            if let Err(e) = c.put_object(&b, &dir_prefix(&k), Vec::new()).await {
                skipped += 1;
                log(state, session_id, &format!("MKDIR {} - FAILED: {}", d, e)).await;
            }
        }
    }

    // 2) 차례로 올리기
    let mut t = Tracker::new(app, transfer_id, jobs.iter().map(|j| j.2));
    for (local, remote, size) in &jobs {
        let (b, k) = need_bucket(remote)?;
        t.start(file_name(local));
        let r = copy_up(c, local, &b, &k, *size, &mut t, transfer_id).await;
        log_result(state, session_id, format!("UPLOAD {} -> {}", local.display(), remote), r).await?;
        t.file_done();
    }
    Ok(t.result(skipped))
}
