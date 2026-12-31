//! SFTP 파일 브라우저 백엔드
//!
//! - 접속은 ssh_client::connect (호환 알고리즘·keyboard-interactive·타임아웃·keepalive)
//! - 세션은 Arc로 꺼내 쓰고 전역 잠금은 바로 푼다 → 큰 파일 전송 중에도 다른 탭이 멈추지 않음
//! - 업로드/다운로드는 조각 단위로 스트리밍하고 `sftp-progress` 이벤트로 진행률을 보낸다
//! - FTP 세션(connect_ftp로 연결)도 같은 명령을 쓴다: 세션 id로 FTP 연결이 있으면 ftp 모듈로 넘긴다
//! - S3 세션(connect_s3로 연결)도 마찬가지로 세션 id로 S3 연결이 있으면 s3 모듈로 넘긴다

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::ssh_client::{self, ConnectOpts, HostKeyPolicy, SshConn};
use crate::AppState;

pub struct SftpConnection {
    pub session: Arc<SftpSession>,
    // 연결(점프 호스트 포함)을 들고 있어야 SSH 연결이 유지된다
    _conn: SshConn,
}

pub struct SftpManager {
    pub connections: HashMap<String, SftpConnection>,
}

impl SftpManager {
    pub fn new() -> Self {
        SftpManager { connections: HashMap::new() }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: String,
    pub permissions: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct Progress {
    session_id: String,
    transfer_id: String,
    /// 지금 전송 중인 파일 이름
    pub(crate) name: String,
    /// 전체 바이트 기준 진행
    pub(crate) done: u64,
    total: u64,
    pub(crate) files_done: usize,
    files_total: usize,
    upload: bool,
}

pub(crate) const CHUNK: usize = 64 * 1024;

/// 연결이 끊겼을 때 프런트가 알아볼 수 있도록 붙이는 접두어
pub(crate) const LOST: &str = "SFTP_DISCONNECTED: ";

async fn session(state: &tauri::State<'_, AppState>, id: &str) -> Result<Arc<SftpSession>, String> {
    let manager = state.sftp_manager.lock().await;
    manager
        .connections
        .get(id)
        .map(|c| c.session.clone())
        .ok_or_else(|| format!("{}not connected", LOST))
}

/// russh-sftp 오류 → 메시지 (세션이 닫혔으면 LOST 접두어)
fn err(context: &str, e: impl std::fmt::Display) -> String {
    let msg = e.to_string();
    let lower = msg.to_lowercase();
    if lower.contains("session closed") || lower.contains("channel closed") || lower.contains("timeout") || lower.contains("eof") {
        format!("{}{}: {}", LOST, context, msg)
    } else {
        format!("{}: {}", context, msg)
    }
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{}{}", dir, name)
    } else {
        format!("{}/{}", dir, name)
    }
}

#[tauri::command]
pub async fn connect_sftp(
    state: tauri::State<'_, AppState>,
    session_id: String,
    opts: ConnectOpts,
) -> Result<String, String> {
    let conn = ssh_client::connect(&opts, HostKeyPolicy::Strict).await?;
    let (host, port, username) = (opts.host.clone(), opts.port, opts.username.clone());

    let channel = conn
        .handle
        .channel_open_session()
        .await
        .map_err(|e| format!("Failed to open channel: {}", e))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| format!("Server refused the SFTP subsystem: {}", e))?;
    let sftp = SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| format!("Failed to start SFTP: {}", e))?;

    // 시작 폴더: 홈 디렉터리 (실패하면 /)
    let home = sftp.canonicalize(".").await.unwrap_or_else(|_| "/".to_string());

    state.sftp_manager.lock().await.connections.insert(
        session_id.clone(),
        SftpConnection { session: Arc::new(sftp), _conn: conn },
    );

    start_file_log(&state, &session_id, &host, port, &username, crate::session::SessionType::SFTP).await;
    log(&state, &session_id, &format!("CONNECT {}@{}:{} (home {})", username, host, port, home)).await;
    Ok(home)
}

/// SFTP·FTP 작업 로그를 연다 (설정에서 켠 경우)
pub(crate) async fn start_file_log(
    state: &tauri::State<'_, AppState>,
    session_id: &str,
    host: &str,
    port: u16,
    username: &str,
    session_type: crate::session::SessionType,
) {
    let settings = state.session_store.lock().await.get_settings();
    if settings.enable_sftp_log {
        let log_sess = crate::session::Session {
            id: session_id.to_string(),
            name: host.to_string(),
            session_type,
            host: host.to_string(),
            port,
            username: username.to_string(),
            ..Default::default()
        };
        let mut lm = state.ssh_log_manager.lock().await;
        match lm.start_log(session_id, &log_sess, &settings) {
            Ok(()) => lm.enable_writing(session_id),
            Err(e) => lm.report_error(&e),
        }
    }
}

/// SFTP 작업 한 줄 기록 (로그가 꺼져 있으면 아무것도 안 함)
pub(crate) async fn log(state: &tauri::State<'_, AppState>, id: &str, msg: &str) {
    state.ssh_log_manager.lock().await.write_line(id, msg);
}

/// 작업 결과를 기록하고 그대로 돌려준다
pub(crate) async fn log_result<T>(state: &tauri::State<'_, AppState>, id: &str, what: String, r: Result<T, String>) -> Result<T, String> {
    match &r {
        Ok(_) => log(state, id, &format!("{} - OK", what)).await,
        Err(e) => log(state, id, &format!("{} - FAILED: {}", what, e)).await,
    }
    r
}

/// 목록에서 심볼릭 링크를 한꺼번에 몇 개씩 확인할지 (하나씩 하면 링크가 많은 폴더는 먼 서버에서 몇 초씩 걸린다)
const LINK_PARALLEL: usize = 16;

#[tauri::command]
pub async fn sftp_list_dir(state: tauri::State<'_, AppState>, session_id: String, path: String) -> Result<Vec<FileEntry>, String> {
    if let Some(c) = state.ftp_manager.get(&session_id) {
        return crate::ftp::list_dir(c, path).await;
    }
    if let Some(c) = state.s3_manager.get(&session_id) {
        return crate::s3::list_dir(c, path).await;
    }
    let sftp = session(&state, &session_id).await?;
    let entries = sftp.read_dir(&path).await.map_err(|e| err("Failed to list directory", e))?;

    let (sftp, path) = (&sftp, &path);
    let mut files: Vec<FileEntry> = stream::iter(entries.filter(|e| !matches!(e.file_name().as_str(), "." | "..")))
        .map(|entry| async move {
            let name = entry.file_name();
            let full_path = join(path, &name);
            let meta = entry.metadata();
            let mut is_dir = entry.file_type().is_dir();
            // 심볼릭 링크는 가리키는 대상이 폴더인지 확인
            if entry.file_type().is_symlink() {
                if let Ok(target) = sftp.metadata(&full_path).await {
                    is_dir = target.is_dir();
                }
            }
            FileEntry {
                name,
                path: full_path,
                is_dir,
                size: meta.size.unwrap_or(0),
                modified: meta.mtime.map(|t| format_time(t as i64)).unwrap_or_default(),
                permissions: format_permissions(meta.permissions.unwrap_or(0)),
            }
        })
        .buffered(LINK_PARALLEL)
        .collect()
        .await;

    files.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(files)
}

// ─── 전송 (여러 파일·폴더, 진행률, 취소) ─────────────────────────────────────

/// 취소 요청된 전송 id 목록
pub(crate) fn cancel_set() -> &'static std::sync::Mutex<HashSet<String>> {
    static SET: OnceLock<std::sync::Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| std::sync::Mutex::new(HashSet::new()))
}

pub(crate) fn is_cancelled(transfer_id: &str) -> bool {
    cancel_set().lock().map(|s| s.contains(transfer_id)).unwrap_or(false)
}

/// 진행 중인 전송 취소 (다음 조각을 보내기 전에 멈춘다)
#[tauri::command]
pub fn sftp_cancel(transfer_id: String) {
    if let Ok(mut s) = cancel_set().lock() {
        s.insert(transfer_id);
    }
}

pub(crate) const CANCELLED: &str = "CANCELLED";

/// 취소했으면 오류로 멈춘다
pub(crate) fn not_cancelled(transfer_id: &str) -> Result<(), String> {
    if is_cancelled(transfer_id) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoteItem {
    pub path: String,
    pub is_dir: bool,
}

#[derive(Serialize)]
pub struct TransferResult {
    pub files: usize,
    pub bytes: u64,
    /// 읽을 수 없어서 건너뛴 항목 수 (권한 없음, 폴더를 가리키는 링크 등)
    pub skipped: usize,
}

/// 덮어쓸 파일이 있어서 전송하지 않았음을 알리는 오류 접두어: "SFTP_EXISTS|개수|이름1, 이름2..."
const EXISTS: &str = "SFTP_EXISTS";

pub(crate) fn exists_error(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(5).map(|s| s.as_str()).collect();
    format!("{}|{}|{}", EXISTS, names.len(), shown.join(", "))
}

/// 진행률 이벤트 보내기 (150ms 간격)
pub(crate) struct Tracker<'a> {
    app: &'a tauri::AppHandle,
    pub(crate) p: Progress,
    last: Instant,
}

impl<'a> Tracker<'a> {
    pub(crate) fn new(app: &'a tauri::AppHandle, session_id: &str, transfer_id: &str, upload: bool, total: u64, files_total: usize) -> Self {
        Self {
            app,
            p: Progress {
                session_id: session_id.into(),
                transfer_id: transfer_id.into(),
                name: String::new(),
                done: 0,
                total,
                files_done: 0,
                files_total,
                upload,
            },
            last: Instant::now() - Duration::from_secs(1),
        }
    }
    pub(crate) fn emit(&mut self, force: bool) {
        if force || self.last.elapsed() > Duration::from_millis(150) {
            self.last = Instant::now();
            let _ = self.app.emit("sftp-progress", self.p.clone());
        }
    }
}

/// 서버가 알려 준 파일 이름을 로컬 경로 조각으로 써도 되는지 확인한다.
/// 악성 서버가 "../../.zshrc"나 "a\\..\\b" 같은 이름을 주면 받기 폴더 밖에 파일이 써질 수 있으므로 거부한다.
/// Windows에서는 그 PC에서 파일 이름으로 쓸 수 없는 이름도 거부한다 (macOS 등에서는 그대로 받는다).
pub(crate) fn safe_local_name(name: &str) -> Result<&str, String> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', '\0'])
        || (cfg!(windows) && windows_bad_name(name));
    if bad {
        Err(format!("Unsafe file name from server: {:?}", name))
    } else {
        Ok(name)
    }
}

/// Windows에서 파일 이름으로 쓸 수 없거나, 쓰면 다른 것을 가리키게 되는 이름인지
fn windows_bad_name(name: &str) -> bool {
    // "C:" 같은 드라이브 지정, 대체 데이터 스트림(":"), 금지 문자, 제어 문자
    if name.contains([':', '<', '>', '"', '|', '?', '*']) || name.chars().any(|c| c < ' ') {
        return true;
    }
    // 끝의 점·공백은 Windows가 말없이 떼어 내서 다른 이름의 파일이 된다
    if name.ends_with(['.', ' ']) {
        return true;
    }
    // 예약된 장치 이름: 확장자가 붙어도("NUL.txt") 파일이 아니라 장치로 열린다
    let stem = name.split_once('.').map_or(name, |(s, _)| s).trim_end_matches(' ').to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// 받는 동안 쓰는 임시 파일 이름: "<이름>.part", n이 1 이상이면 "<이름>.<n>.part"
fn part_path(local: &std::path::Path, n: u32) -> std::path::PathBuf {
    let mut part = local.as_os_str().to_owned();
    if n > 0 {
        part.push(format!(".{}", n));
    }
    part.push(".part");
    std::path::PathBuf::from(part)
}

/// 임시 파일 이름을 몇 개까지 바꿔 가며 시도할지
const PART_TRIES: u32 = 100;

/// 받는 동안 쓸 임시 파일을 새로 만든다.
/// 같은 이름의 파일이 이미 있으면 사용자의 파일일 수 있으므로 덮어쓰지 않고 다른 이름("<이름>.1.part"…)을 쓴다.
pub(crate) fn create_part_blocking(local: &std::path::Path) -> Result<(std::path::PathBuf, std::fs::File), String> {
    for n in 0..PART_TRIES {
        let part = part_path(local, n);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&part) {
            Ok(f) => return Ok((part, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Failed to create {}: {}", part.display(), e)),
        }
    }
    Err(format!("Failed to create a temporary file for {}: too many .part files", local.display()))
}

/// create_part_blocking을 작업 스레드에서 (SFTP·S3용)
pub(crate) async fn create_part(local: &std::path::Path) -> Result<(std::path::PathBuf, tokio::fs::File), String> {
    let local = local.to_path_buf();
    let (part, f) = tokio::task::spawn_blocking(move || create_part_blocking(&local)).await.map_err(|e| format!("Internal error: {}", e))??;
    Ok((part, tokio::fs::File::from_std(f)))
}

/// 받을 자리에 같은 이름의 파일이 있으면 덮어쓸지 묻게 하는 오류를 돌려준다
pub(crate) fn check_existing<'a>(targets: impl Iterator<Item = &'a std::path::PathBuf>) -> Result<(), String> {
    let existing: Vec<String> = targets
        .filter(|p| p.exists())
        .map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())
        .collect();
    if existing.is_empty() {
        Ok(())
    } else {
        Err(exists_error(&existing))
    }
}

/// 서버가 "그런 파일·폴더가 없다"고 분명히 답한 오류인지
fn is_not_found(e: &russh_sftp::client::error::Error) -> bool {
    matches!(e, russh_sftp::client::error::Error::Status(s) if s.status_code == russh_sftp::protocol::StatusCode::NoSuchFile)
}

/// 원격 경로 아래 모든 파일을 (원격 경로, 상대 경로, 크기)로, 폴더를 상대 경로로 모은다
/// `check_names`: 받기처럼 로컬에 파일을 만들 때만 서버가 준 이름을 검사한다 (삭제에는 필요 없음)
/// 받기에서 로컬 이름으로 쓸 수 없는 항목은 그 항목만(폴더면 그 안까지) 건너뛰고 `skipped`에 더한다.
/// 하위의 심볼릭 링크는 따라가지 않는다: 삭제는 링크만 지우고, 받기는 폴더를 가리키는 링크를 건너뛴다(건너뛴 수는 `skipped`에 더함).
/// `transfer_id`: 목록을 만드는 사이에 취소하면 멈춘다 (삭제는 빈 글)
async fn walk_remote(
    sftp: &SftpSession,
    root: &str,
    check_names: bool,
    skipped: &mut usize,
    transfer_id: &str,
) -> Result<(Vec<(String, String, u64)>, Vec<String>), String> {
    let mut files = Vec::new();
    let mut dirs = vec![String::new()];
    let mut stack = vec![(root.to_string(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        not_cancelled(transfer_id)?;
        let entries = sftp.read_dir(&dir).await.map_err(|e| err(&format!("Failed to list {}", dir), e))?;
        for e in entries {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            if check_names && safe_local_name(&name).is_err() {
                *skipped += 1;
                continue;
            }
            let full = join(&dir, &name);
            let rel_path = if rel.is_empty() { name.clone() } else { format!("{}/{}", rel, name) };
            // 받기: 폴더를 가리키는 링크는 파일처럼 열면 실패하므로 건너뛴다
            if check_names && e.file_type().is_symlink() {
                not_cancelled(transfer_id)?;
                if matches!(sftp.metadata(&full).await, Ok(m) if m.is_dir()) {
                    *skipped += 1;
                    continue;
                }
            }
            if e.file_type().is_dir() {
                dirs.push(rel_path.clone());
                stack.push((full, rel_path));
            } else {
                files.push((full, rel_path, e.metadata().size.unwrap_or(0)));
            }
        }
    }
    Ok((files, dirs))
}

/// 원격 파일 하나를 로컬로.
/// "<이름>.part"에 받은 뒤 다 받으면 원래 이름으로 바꾼다 → 받다가 끊기거나 취소돼도 같은 이름의 기존 파일은 그대로 남는다.
/// (".part" 이름이 이미 있으면 덮어쓰지 않고 다른 임시 이름을 쓴다 — create_part)
async fn copy_down(sftp: &SftpSession, remote: &str, local: &std::path::Path, t: &mut Tracker<'_>, transfer_id: &str) -> Result<u64, String> {
    let (part, dst) = create_part(local).await?;
    let r = copy_down_to(sftp, remote, dst, &part, t, transfer_id).await;
    let r = match r {
        Ok(n) => tokio::fs::rename(&part, local)
            .await
            .map(|_| n)
            .map_err(|e| format!("Failed to save {}: {}", local.display(), e)),
        Err(e) => Err(e),
    };
    if r.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    r
}

/// dst: 이미 만들어 둔 임시 파일, local: 그 경로 (오류 문구용)
async fn copy_down_to(
    sftp: &SftpSession,
    remote: &str,
    mut dst: tokio::fs::File,
    local: &std::path::Path,
    t: &mut Tracker<'_>,
    transfer_id: &str,
) -> Result<u64, String> {
    let mut src = sftp.open(remote).await.map_err(|e| err(&format!("Failed to open {}", remote), e))?;
    let mut buf = vec![0u8; CHUNK];
    let mut n_total = 0u64;
    loop {
        if is_cancelled(transfer_id) {
            return Err(CANCELLED.into());
        }
        let n = src.read(&mut buf).await.map_err(|e| err("Download failed", e))?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await.map_err(|e| format!("Failed to write {}: {}", local.display(), e))?;
        n_total += n as u64;
        t.p.done += n as u64;
        t.emit(false);
    }
    // 파일 쓰기는 뒤에서 처리되므로 마지막 조각의 오류(디스크 가득 참 등)는 여기서 나온다
    dst.flush().await.map_err(|e| format!("Failed to write {}: {}", local.display(), e))?;
    Ok(n_total)
}

/// 원격 파일의 크기와 수정 시각 (없거나 알 수 없으면 None)
async fn stamp(sftp: &SftpSession, remote: &str) -> Option<(Option<u64>, Option<u32>)> {
    sftp.metadata(remote).await.ok().map(|m| (m.size, m.mtime))
}

/// 올리다 만(잘린) 원격 파일을 지운다 (연결이 끊겼으면 지우기도 실패하고 넘어간다).
/// 덮어쓰던 파일이 올리기 전(before) 그대로면 지우지 않는다: 다 받은 뒤에야 기존 파일과 바꾸는 서버는
/// (S3에 저장하는 SFTP 서비스 등) 올리기가 실패하면 기존 파일을 그대로 지켜 둔다
async fn remove_partial(sftp: &SftpSession, remote: &str, before: Option<(Option<u64>, Option<u32>)>) {
    if before.is_some() {
        let now = stamp(sftp, remote).await;
        // 링크를 지우면 링크만 없어지고 잘린 실제 파일은 남으므로 그대로 둔다 (다시 올리면 제자리에 저장된다).
        // 지금 알 수 없으면(응답이 늦음) 지우기를 보내 둔다: 서버가 다시 답하기 시작하면 처리된다
        if now == before || (now.is_some() && sftp.symlink_metadata(remote).await.is_ok_and(|m| m.is_symlink())) {
            return;
        }
    }
    let _ = sftp.remove_file(remote).await;
}

/// 로컬 파일 하나를 원격으로. 취소되거나 실패하면 올리다 만 파일이 정상 이름으로 남지 않게 지운다
async fn copy_up(
    sftp: &SftpSession,
    local: &std::path::Path,
    remote: &str,
    overwrite: bool,
    t: &mut Tracker<'_>,
    transfer_id: &str,
) -> Result<u64, String> {
    let mut src = tokio::fs::File::open(local).await.map_err(|e| format!("Failed to read {}: {}", local.display(), e))?;
    let before = if overwrite { stamp(sftp, remote).await } else { None };
    let mut buf = vec![0u8; CHUNK];
    // 올리기를 시작하면 서버의 기존 파일이 비워진다 → 그 전에 첫 조각을 읽어, 읽을 수 없는 파일(다른 프로그램이 잠근 것 등)이면 여기서 멈춘다
    let mut first = Some(src.read(&mut buf).await.map_err(|e| format!("Failed to read {}: {}", local.display(), e))?);
    // 앞 파일을 마무리하는 동안 취소했을 때도 마찬가지다
    if is_cancelled(transfer_id) {
        return Err(CANCELLED.into());
    }
    let mut dst = sftp.create(remote).await.map_err(|e| err(&format!("Failed to create {}", remote), e))?;
    let mut n_total = 0u64;
    loop {
        let read = match first.take() {
            Some(n) => Ok(n),
            None => src.read(&mut buf).await,
        };
        let step = match read {
            Ok(0) => break,
            // 취소는 첫 조각을 보낸 뒤부터 본다: 한 조각짜리 작은 파일은 시작했으면 끝까지 올린다
            // (여기서 멈추면 한 바이트도 못 올린 채 서버의 기존 파일만 없어진다)
            Ok(_) if n_total > 0 && is_cancelled(transfer_id) => Err(CANCELLED.into()),
            Ok(n) => dst.write_all(&buf[..n]).await.map(|_| n).map_err(|e| err("Upload failed", e)),
            Err(e) => Err(format!("Failed to read {}: {}", local.display(), e)),
        };
        let n = match step {
            Ok(n) => n,
            Err(e) => {
                let _ = dst.shutdown().await;
                // 지우기 전에 dst를 버린다: 밀린 쓰기가 또 실패하면 shutdown이 닫지 못하고 끝나는데, 버리면 닫기 요청이 나간다
                // (열린 파일은 지우지 못하는 서버가 있다)
                drop(dst);
                remove_partial(sftp, remote, before).await;
                return Err(e);
            }
        };
        n_total += n as u64;
        t.p.done += n as u64;
        t.emit(false);
    }
    // 쓰기는 응답을 기다리지 않고 보내므로, 마지막 조각들의 실패(디스크 가득 참, 용량 제한 등)는 닫을 때 나온다
    if let Err(e) = dst.shutdown().await {
        drop(dst);
        // 응답이 늦은 것뿐이면(시간 초과) 서버에는 다 저장됐을 수 있으므로 지우지 않는다
        if e.kind() != std::io::ErrorKind::TimedOut {
            remove_partial(sftp, remote, before).await;
        }
        return Err(err("Failed to close remote file", e));
    }
    Ok(n_total)
}

/// 원격 파일·폴더들을 로컬로 받는다.
/// - local_file: 파일 하나만 받을 때 저장할 정확한 경로 (다른 이름으로 저장)
/// - local_dir: 그 외에는 이 폴더 아래에 원래 이름으로 (폴더는 통째로)
#[tauri::command]
pub async fn sftp_download(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    session_id: String,
    transfer_id: String,
    items: Vec<RemoteItem>,
    local_dir: Option<String>,
    local_file: Option<String>,
    overwrite: Option<bool>,
) -> Result<TransferResult, String> {
    if let Some(c) = state.ftp_manager.get(&session_id) {
        return crate::ftp::download(app, c, session_id, transfer_id, items, local_dir, local_file, overwrite).await;
    }
    if let Some(c) = state.s3_manager.get(&session_id) {
        return crate::s3::download(app, &state, c, session_id, transfer_id, items, local_dir, local_file, overwrite).await;
    }
    let r = download_inner(&app, &state, &session_id, &transfer_id, &items, local_dir.as_deref(), local_file.as_deref(), overwrite.unwrap_or(false)).await;
    // 중간에 오류로 끝나도 취소 표시가 남지 않게 여기서 지운다
    cancel_set().lock().map(|mut s| s.remove(&transfer_id)).ok();
    r
}

#[allow(clippy::too_many_arguments)]
async fn download_inner(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    session_id: &str,
    transfer_id: &str,
    items: &[RemoteItem],
    local_dir: Option<&str>,
    local_file: Option<&str>,
    overwrite: bool,
) -> Result<TransferResult, String> {
    let sftp = session(state, session_id).await?;

    // 1) 받을 파일 목록 만들기
    let mut skipped = 0;
    let mut jobs: Vec<(String, std::path::PathBuf, u64)> = Vec::new();
    let mut make_dirs: Vec<std::path::PathBuf> = Vec::new();
    for item in items {
        let trimmed = item.path.trim_end_matches('/');
        let name = trimmed.rsplit_once('/').map_or(trimmed, |(_, n)| n).to_string();
        // 다른 이름으로 저장(local_file)할 때는 사용자가 고른 경로를 쓰므로 원격 이름을 검사하지 않는다
        if item.is_dir || local_file.is_none() || items.len() != 1 {
            safe_local_name(&name)?;
        }
        if item.is_dir {
            let base = std::path::Path::new(local_dir.ok_or("No target folder")?).join(&name);
            let (files, dirs) = walk_remote(&sftp, &item.path, true, &mut skipped, transfer_id).await?;
            make_dirs.extend(dirs.iter().map(|d| base.join(d)));
            jobs.extend(files.into_iter().map(|(r, rel, size)| (r, base.join(rel), size)));
        } else {
            let target = match (local_file, items.len()) {
                (Some(f), 1) => std::path::PathBuf::from(f),
                _ => std::path::Path::new(local_dir.ok_or("No target folder")?).join(&name),
            };
            not_cancelled(transfer_id)?;
            let size = sftp.metadata(&item.path).await.ok().and_then(|m| m.size).unwrap_or(0);
            jobs.push((item.path.clone(), target, size));
        }
    }
    // 같은 이름의 로컬 파일이 있으면 먼저 묻는다 (다른 이름으로 저장은 저장 창이 이미 물어봄)
    let save_as = local_file.is_some() && items.len() == 1 && !items[0].is_dir;
    if !overwrite && !save_as {
        not_cancelled(transfer_id)?;
        check_existing(jobs.iter().map(|j| &j.1))?;
    }
    for d in &make_dirs {
        tokio::fs::create_dir_all(d).await.map_err(|e| format!("Failed to create {}: {}", d.display(), e))?;
    }

    // 2) 차례로 받기
    let total: u64 = jobs.iter().map(|j| j.2).sum();
    let mut t = Tracker::new(app, session_id, transfer_id, false, total, jobs.len());
    t.emit(true);
    let mut result = Ok(());
    for (remote, local, _) in &jobs {
        t.p.name = remote.rsplit('/').next().unwrap_or(remote).to_string();
        t.emit(true);
        let r = copy_down(&sftp, remote, local, &mut t, transfer_id).await;
        log_result(state, session_id, format!("DOWNLOAD {} -> {}", remote, local.display()), r.clone()).await.ok();
        if let Err(e) = r {
            result = Err(e);
            break;
        }
        t.p.files_done += 1;
    }
    t.emit(true);
    result.map(|_| TransferResult { files: t.p.files_done, bytes: t.p.done, skipped })
}

/// 올릴 로컬 파일 목록: (로컬 경로, 원격 경로, 크기), 만들 원격 폴더, 건너뛴 수 (SFTP·FTP 공용)
pub(crate) fn collect_upload(
    local_paths: &[String],
    remote_dir: &str,
) -> Result<(Vec<(std::path::PathBuf, String, u64)>, Vec<String>, usize), String> {
    let mut skipped = 0;
    let mut jobs: Vec<(std::path::PathBuf, String, u64)> = Vec::new();
    let mut make_dirs: Vec<String> = Vec::new();
    for lp in local_paths {
        let p = std::path::PathBuf::from(lp);
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "upload".into());
        let meta = std::fs::metadata(&p).map_err(|e| format!("Cannot read {}: {}", lp, e))?;
        if meta.is_dir() {
            let base = join(remote_dir, &name);
            make_dirs.push(base.clone());
            // 링크를 따라가므로 같은 폴더를 다시 도는 순환을 막는다
            let mut seen = HashSet::new();
            if let Ok(c) = std::fs::canonicalize(&p) {
                seen.insert(c);
            }
            let mut stack = vec![(p.clone(), base)];
            while let Some((dir, rdir)) = stack.pop() {
                let rd = std::fs::read_dir(&dir).map_err(|e| format!("Cannot read {}: {}", dir.display(), e))?;
                for e in rd {
                    let Ok(e) = e else {
                        skipped += 1;
                        continue;
                    };
                    let ename = e.file_name().to_string_lossy().to_string();
                    let rpath = join(&rdir, &ename);
                    // fs::metadata는 링크를 따라가서 대상이 폴더인지 파일인지 알려 준다
                    match std::fs::metadata(e.path()) {
                        Ok(m) if m.is_dir() => {
                            let first = std::fs::canonicalize(e.path()).map(|c| seen.insert(c)).unwrap_or(true);
                            if !first {
                                skipped += 1;
                                continue;
                            }
                            make_dirs.push(rpath.clone());
                            stack.push((e.path(), rpath));
                        }
                        Ok(m) => jobs.push((e.path(), rpath, m.len())),
                        Err(_) => skipped += 1,
                    }
                }
            }
        } else {
            jobs.push((p, join(remote_dir, &name), meta.len()));
        }
    }
    Ok((jobs, make_dirs, skipped))
}

/// 로컬 파일·폴더들을 원격 폴더(remote_dir)로 올린다 (폴더는 통째로)
#[tauri::command]
pub async fn sftp_upload(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    session_id: String,
    transfer_id: String,
    local_paths: Vec<String>,
    remote_dir: String,
    overwrite: Option<bool>,
) -> Result<TransferResult, String> {
    if let Some(c) = state.ftp_manager.get(&session_id) {
        return crate::ftp::upload(app, c, session_id, transfer_id, local_paths, remote_dir, overwrite).await;
    }
    if let Some(c) = state.s3_manager.get(&session_id) {
        return crate::s3::upload(app, &state, c, session_id, transfer_id, local_paths, remote_dir, overwrite).await;
    }
    let r = upload_inner(&app, &state, &session_id, &transfer_id, local_paths, remote_dir, overwrite.unwrap_or(false)).await;
    // 중간에 오류로 끝나도 취소 표시가 남지 않게 여기서 지운다
    cancel_set().lock().map(|mut s| s.remove(&transfer_id)).ok();
    r
}

/// collect_upload를 별도 스레드에서 실행한다 (큰 폴더를 훑는 동안 비동기 작업이 멈추지 않게)
pub(crate) async fn collect_upload_async(
    local_paths: Vec<String>,
    remote_dir: String,
) -> Result<(Vec<(std::path::PathBuf, String, u64)>, Vec<String>, usize), String> {
    tokio::task::spawn_blocking(move || collect_upload(&local_paths, &remote_dir))
        .await
        .map_err(|e| format!("Internal error: {}", e))?
}

async fn upload_inner(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    session_id: &str,
    transfer_id: &str,
    local_paths: Vec<String>,
    remote_dir: String,
    overwrite: bool,
) -> Result<TransferResult, String> {
    let sftp = session(state, session_id).await?;

    // 1) 올릴 파일 목록 만들기 (폴더는 안쪽까지)
    let (jobs, make_dirs, skipped) = collect_upload_async(local_paths, remote_dir).await?;
    // 같은 이름의 원격 파일이 있으면 먼저 묻는다 (폴더마다 목록을 한 번씩만 읽음)
    if !overwrite {
        // 폴더별 이름 목록. None = 목록을 읽을 수 없는 폴더라서 파일마다 따로 확인한다
        let mut listed: HashMap<String, Option<HashSet<String>>> = HashMap::new();
        let mut existing = Vec::new();
        for (_, remote, _) in &jobs {
            not_cancelled(transfer_id)?;
            let (dir, name) = remote.rsplit_once('/').unwrap_or(("", remote));
            let dir = if dir.is_empty() { "/" } else { dir };
            if !listed.contains_key(dir) {
                let names = match sftp.read_dir(dir).await {
                    Ok(entries) => Some(entries.map(|e| e.file_name()).collect()),
                    // 폴더가 아직 없다(이번에 새로 만들 폴더) → 겹칠 파일이 없다
                    Err(e) if is_not_found(&e) => Some(HashSet::new()),
                    // 서버가 다른 이유로 거절(목록 읽기 권한 없음 등) → 파일마다 따로 확인한다
                    Err(russh_sftp::client::error::Error::Status(_)) => None,
                    // 연결 문제 → 확인하지 못한 채 덮어쓰지 않고 멈춘다
                    Err(e) => return Err(err(&format!("Failed to list {}", dir), e)),
                };
                listed.insert(dir.to_string(), names);
            }
            let exists = match &listed[dir] {
                Some(names) => names.contains(name),
                // 서버가 "있다"고 답한 경우만 있는 것으로 본다 (없음·알 수 없음은 그대로 진행)
                None => sftp.symlink_metadata(remote).await.is_ok(),
            };
            if exists {
                existing.push(name.to_string());
            }
        }
        if !existing.is_empty() {
            return Err(exists_error(&existing));
        }
    }
    for d in &make_dirs {
        not_cancelled(transfer_id)?;
        // 이미 있으면 실패해도 무시
        let _ = sftp.create_dir(d).await;
    }

    // 2) 차례로 올리기
    let total: u64 = jobs.iter().map(|j| j.2).sum();
    let mut t = Tracker::new(app, session_id, transfer_id, true, total, jobs.len());
    t.emit(true);
    let mut result = Ok(());
    for (local, remote, _) in &jobs {
        t.p.name = local.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        t.emit(true);
        let r = copy_up(&sftp, local, remote, overwrite, &mut t, transfer_id).await;
        log_result(state, session_id, format!("UPLOAD {} -> {}", local.display(), remote), r.clone()).await.ok();
        if let Err(e) = r {
            result = Err(e);
            break;
        }
        t.p.files_done += 1;
    }
    t.emit(true);
    result.map(|_| TransferResult { files: t.p.files_done, bytes: t.p.done, skipped })
}

/// 삭제. 폴더는 안의 내용까지 모두 지운다.
#[tauri::command]
pub async fn sftp_delete(state: tauri::State<'_, AppState>, session_id: String, path: String, is_dir: bool) -> Result<(), String> {
    if let Some(c) = state.ftp_manager.get(&session_id) {
        let r = crate::ftp::delete(c, path.clone(), is_dir).await;
        return log_result(&state, &session_id, format!("DELETE {}", path), r).await;
    }
    if let Some(c) = state.s3_manager.get(&session_id) {
        let r = crate::s3::delete(c, path.clone(), is_dir).await;
        return log_result(&state, &session_id, format!("DELETE {}", path), r).await;
    }
    let sftp = session(&state, &session_id).await?;
    let r: Result<(), String> = async {
        // 폴더를 가리키는 링크는 목록에 폴더로 보이지만, 링크만 지워야 한다 (대상 내용은 건드리지 않음)
        let is_link = sftp.symlink_metadata(&path).await.map(|m| m.is_symlink()).unwrap_or(false);
        if is_dir && !is_link {
            let (files, mut dirs) = walk_remote(&sftp, &path, false, &mut 0, "").await?;
            for (f, _, _) in files {
                sftp.remove_file(&f).await.map_err(|e| err(&format!("Failed to delete {}", f), e))?;
            }
            // 깊은 폴더부터 지운다
            dirs.sort_by_key(|d| std::cmp::Reverse(d.matches('/').count() + if d.is_empty() { 0 } else { 1 }));
            for d in dirs {
                let full = if d.is_empty() { path.clone() } else { join(&path, &d) };
                sftp.remove_dir(&full).await.map_err(|e| err(&format!("Failed to delete {}", full), e))?;
            }
        } else {
            sftp.remove_file(&path).await.map_err(|e| err("Failed to delete file", e))?;
        }
        Ok(())
    }
    .await;
    log_result(&state, &session_id, format!("DELETE {}", path), r).await
}

#[tauri::command]
pub async fn sftp_mkdir(state: tauri::State<'_, AppState>, session_id: String, path: String) -> Result<(), String> {
    if let Some(c) = state.ftp_manager.get(&session_id) {
        let r = crate::ftp::mkdir(c, path.clone()).await;
        return log_result(&state, &session_id, format!("MKDIR {}", path), r).await;
    }
    if let Some(c) = state.s3_manager.get(&session_id) {
        let r = crate::s3::mkdir(c, path.clone()).await;
        return log_result(&state, &session_id, format!("MKDIR {}", path), r).await;
    }
    let sftp = session(&state, &session_id).await?;
    let r = sftp.create_dir(&path).await.map_err(|e| err("Failed to create folder", e));
    log_result(&state, &session_id, format!("MKDIR {}", path), r).await
}

#[tauri::command]
pub async fn sftp_rename(state: tauri::State<'_, AppState>, session_id: String, old_path: String, new_path: String) -> Result<(), String> {
    if let Some(c) = state.ftp_manager.get(&session_id) {
        let r = crate::ftp::rename(c, old_path.clone(), new_path.clone()).await;
        return log_result(&state, &session_id, format!("RENAME {} -> {}", old_path, new_path), r).await;
    }
    if let Some(c) = state.s3_manager.get(&session_id) {
        let r = crate::s3::rename(c, old_path.clone(), new_path.clone()).await;
        return log_result(&state, &session_id, format!("RENAME {} -> {}", old_path, new_path), r).await;
    }
    let sftp = session(&state, &session_id).await?;
    let r = sftp.rename(&old_path, &new_path).await.map_err(|e| err("Failed to rename", e));
    log_result(&state, &session_id, format!("RENAME {} -> {}", old_path, new_path), r).await
}

/// 권한 변경 (mode 예: 0o755)
#[tauri::command]
pub async fn sftp_chmod(state: tauri::State<'_, AppState>, session_id: String, path: String, mode: u32) -> Result<(), String> {
    if let Some(c) = state.ftp_manager.get(&session_id) {
        let r = crate::ftp::chmod(c, path.clone(), mode & 0o7777).await;
        return log_result(&state, &session_id, format!("CHMOD {:o} {}", mode & 0o7777, path), r).await;
    }
    if state.s3_manager.get(&session_id).is_some() {
        let r = crate::s3::chmod();
        return log_result(&state, &session_id, format!("CHMOD {:o} {}", mode & 0o7777, path), r).await;
    }
    let sftp = session(&state, &session_id).await?;
    let mut attrs = russh_sftp::protocol::FileAttributes::empty();
    attrs.permissions = Some(mode & 0o7777);
    let r = sftp.set_metadata(&path, attrs).await.map_err(|e| err("Failed to change permissions", e));
    log_result(&state, &session_id, format!("CHMOD {:o} {}", mode & 0o7777, path), r).await
}

#[tauri::command]
pub async fn disconnect_sftp(state: tauri::State<'_, AppState>, session_id: String) -> Result<(), String> {
    if let Some(c) = state.ftp_manager.remove(&session_id) {
        // QUIT은 서버가 응답하지 않으면 시간이 걸리므로 기다리지 않는다
        tokio::task::spawn_blocking(move || c.close());
        log(&state, &session_id, "DISCONNECT").await;
    }
    if state.s3_manager.remove(&session_id).is_some() {
        log(&state, &session_id, "DISCONNECT").await;
    }
    let conn = state.sftp_manager.lock().await.connections.remove(&session_id);
    if let Some(conn) = conn {
        let _ = conn.session.close().await;
        log(&state, &session_id, "DISCONNECT").await;
    }
    state.ssh_log_manager.lock().await.stop_log(&session_id);
    Ok(())
}

/// 유닉스 시간 → 이 PC 시간대의 "YYYY-MM-DD HH:MM"
pub(crate) fn format_time(secs: i64) -> String {
    let (y, m, d, h, min, _) = crate::ssh_logger::local_parts(secs);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", y, m, d, h, min)
}

pub(crate) fn format_permissions(mode: u32) -> String {
    let kind = match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        _ => '-',
    };
    let bits = [0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001];
    let chars = ['r', 'w', 'x', 'r', 'w', 'x', 'r', 'w', 'x'];
    let mut s = String::with_capacity(10);
    s.push(kind);
    for (i, (b, c)) in bits.iter().zip(chars.iter()).enumerate() {
        // 실행 자리(2, 5, 8번째)는 setuid·setgid·sticky가 있으면 s/S, t/T로 표시
        let special = match i {
            2 => mode & 0o4000 != 0,
            5 => mode & 0o2000 != 0,
            8 => mode & 0o1000 != 0,
            _ => false,
        };
        let x = mode & b != 0;
        s.push(match (special, i) {
            (true, 8) => if x { 't' } else { 'T' },
            (true, _) => if x { 's' } else { 'S' },
            _ => if x { *c } else { '-' },
        });
    }
    s
}
