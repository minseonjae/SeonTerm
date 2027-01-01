//! SFTP 파일 브라우저 백엔드
//!
//! - 접속은 ssh_client::connect (호환 알고리즘·keyboard-interactive·타임아웃·keepalive)
//! - 세션은 Arc로 꺼내 쓰고 전역 잠금은 바로 푼다 → 큰 파일 전송 중에도 다른 탭이 멈추지 않음
//! - 업로드/다운로드는 조각 단위로 스트리밍하고 `sftp-progress` 이벤트로 진행률을 보낸다
//! - FTP 세션(connect_ftp로 연결)도 같은 명령을 쓴다: 세션 id로 FTP 연결이 있으면 ftp 모듈로 넘긴다
//! - S3 세션(connect_s3로 연결)도 마찬가지로 세션 id로 S3 연결이 있으면 s3 모듈로 넘긴다

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use futures_util::stream::{self, StreamExt};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::{Metadata, ReadDir};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::StatusCode;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::OwnedMutexGuard;

use crate::local_fs::blocking;
use crate::ssh_client::{self, ConnectOpts, HostKeyPolicy, SshConn};
use crate::AppState;

pub struct SftpConn {
    sftp: SftpSession,
    /// 어느 서버인지 (Turn)
    server: String,
    /// 지금 하고 있는 전송 수 (Moving)
    moving: Mutex<usize>,
    /// 올리는 동안 읽기로 잡아 둔다 → 연결을 닫기 전에 올리던 것의 뒷정리를 기다린다 (disconnect_sftp)
    uploading: tokio::sync::RwLock<()>,
    // 연결(점프 호스트 포함)을 들고 있어야 SSH 연결이 유지된다
    _ssh: SshConn,
}

/// 요청 하나의 답을 기다리는 시간 (초, russh-sftp의 기본값). 이만큼 답이 없으면 끊긴 것으로 본다
const WAIT: u64 = 10;
/// 전송하는 동안 기다리는 시간. 그동안 정말 끊긴 것은 SSH의 keepalive(ssh_client의 config)와 올리기의 step으로 안다
/// (올리느라 소켓이 막힌 채 회선이 죽으면, 함께 하던 받기는 둘 다 알려 주지 못해 이만큼 기다린다. 취소는 바로 된다).
/// 시간은 요청마다 따로 재는데, 받기는 255KB짜리 요청 16개를 앞서 보내 둔다. 10초로는 1초에 400KB가 안 되는 회선에서
/// 뒤의 요청이 늘 시간을 넘겨, 멀쩡한 연결이 끊긴 것으로 나온다. 그사이 여는 폴더의 답도 받는 자료 뒤에 줄을 선다
const WAIT_MOVING: u64 = 300;

/// 전송 하나. 있는 동안 연결의 기다리는 시간을 늘려 둔다
struct Moving(Arc<SftpConn>);

impl Moving {
    fn start(conn: &Arc<SftpConn>) -> Self {
        *conn.moving() += 1;
        conn.sftp.set_timeout(WAIT_MOVING);
        Moving(conn.clone())
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        let conn = self.0.clone();
        tauri::async_runtime::spawn(async move {
            // 받다가 취소하면 앞서 청해 둔 자료가 아직 오는 중이다 → 그 뒤에 보낸 요청의 답이 온 다음에 되돌린다
            let _ = conn.sftp.canonicalize(".").await;
            let mut n = conn.moving();
            *n -= 1;
            if *n == 0 {
                conn.sftp.set_timeout(WAIT);
            }
        });
    }
}

impl SftpConn {
    fn moving(&self) -> MutexGuard<'_, usize> {
        self.moving.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 세션 id → 연결 (SFTP·FTP·S3 공용)
pub struct Conns<T>(Mutex<HashMap<String, Arc<T>>>);

impl<T> Default for Conns<T> {
    fn default() -> Self {
        Conns(Default::default())
    }
}

impl<T> Conns<T> {
    fn map(&self) -> MutexGuard<'_, HashMap<String, Arc<T>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, id: &str) -> Option<Arc<T>> {
        self.map().get(id).cloned()
    }

    /// 같은 id로 있던 연결을 돌려준다
    pub fn insert(&self, id: String, conn: T) -> Option<Arc<T>> {
        self.map().insert(id, Arc::new(conn))
    }

    pub fn remove(&self, id: &str) -> Option<Arc<T>> {
        self.map().remove(id)
    }
}

#[derive(Serialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: String,
    pub permissions: String,
}

#[derive(Clone, Serialize)]
struct Progress {
    transfer_id: String,
    /// 지금 전송 중인 파일 이름
    name: String,
    /// 전체 바이트 기준 진행
    done: u64,
    total: u64,
    files_done: usize,
    files_total: usize,
}

/// 파일을 읽고 쓰는 조각. SFTP로 올릴 때 요청 하나에는 32KB에서 머리글(25)과 파일 핸들(최대 256)을 뺀 만큼 들어가므로, 딱 두 요청에 담기게 한다
/// (64KB로 자르면 58바이트짜리 요청이 하나씩 더 나간다. 한꺼번에 보낼 수 있는 요청은 16개라, 그 3분의 1이 헛돌아 먼 서버일수록 느려진다)
pub(crate) const CHUNK: usize = 2 * (32 * 1024 - 25 - 256);

/// 연결이 끊겼을 때 프런트가 알아볼 수 있도록 붙이는 접두어
pub(crate) const LOST: &str = "SFTP_DISCONNECTED: ";

fn session(state: &tauri::State<'_, AppState>, id: &str) -> Result<Arc<SftpConn>, String> {
    state.sftp_manager.get(id).ok_or_else(|| format!("{}not connected", LOST))
}

/// russh-sftp 오류 → 메시지 (연결이 끊겼으면 LOST 접두어).
/// 서버가 답한 글에는 파일 이름이 들어 있을 수 있으므로("open timeout.log: permission denied") 글 전체가 같을 때만 끊긴 것으로 본다
fn err(context: &str, e: impl std::fmt::Display) -> String {
    let msg = e.to_string();
    match msg.as_str() {
        // 끊긴 뒤에 보낸 요청(앞의 둘), 답을 기다리다 끊긴 요청. 라이브러리 안의 말이라 그대로 보여 줘도 알 수 없다
        "session closed" | "SendError: channel closed" | "sender dropped" => format!("{}{}: connection lost", LOST, context),
        // 제때 답이 오지 않은 요청
        "Timeout" => format!("{}{}: {}", LOST, context, msg),
        _ => format!("{}: {}", context, msg),
    }
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{}{}", dir, name)
    } else {
        format!("{}/{}", dir, name)
    }
}

/// 원격 경로를 (폴더, 이름)으로 나눈다
pub(crate) fn split_parent(path: &str) -> (&str, &str) {
    let p = path.trim_end_matches('/');
    let (dir, name) = p.rsplit_once('/').unwrap_or((".", p));
    (if dir.is_empty() { "/" } else { dir }, name)
}

#[tauri::command]
pub async fn connect_sftp(
    state: tauri::State<'_, AppState>,
    session_id: String,
    opts: ConnectOpts,
) -> Result<String, String> {
    let ssh = ssh_client::connect(&opts, HostKeyPolicy::Strict).await?;
    let mut channel = ssh
        .handle
        .channel_open_session()
        .await
        .map_err(|e| format!("Failed to open channel: {}", e))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| format!("Failed to start SFTP: {}", e))?;
    // 위는 요청을 보내기만 한 것이다. 답을 보지 않으면 SFTP를 꺼 둔 서버에서 10초를 기다린 뒤 "Timeout"으로만 나온다.
    // 답을 빠뜨리는 서버도 SFTP는 될 수 있으므로 끝없이 기다리지는 않는다
    let refused = async {
        loop {
            match channel.wait().await {
                Some(russh::ChannelMsg::Success) => return false,
                Some(russh::ChannelMsg::Failure) | None => return true,
                _ => {}
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), refused).await == Ok(true) {
        return Err("Server refused the SFTP subsystem".into());
    }
    let sftp = SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| format!("Failed to start SFTP: {}", e))?;

    // 시작 폴더: 홈 디렉터리 (실패하면 /)
    let home = sftp.canonicalize(".").await.unwrap_or_else(|_| "/".to_string());

    let server = format!("{}@{}:{} {}", opts.username, opts.host, opts.port, opts.jump_host);
    state.sftp_manager.insert(session_id.clone(), SftpConn { sftp, server, moving: Mutex::new(0), uploading: Default::default(), _ssh: ssh });
    start_file_log(&state, &session_id, &opts.host, &opts.username, crate::session::SessionType::SFTP).await;
    log(&state, &session_id, &format!("CONNECT {}@{}:{} (home {})", opts.username, opts.host, opts.port, home)).await;
    Ok(home)
}

/// SFTP·FTP·S3 작업 로그를 연다 (설정에서 켠 경우)
pub(crate) async fn start_file_log(
    state: &tauri::State<'_, AppState>,
    session_id: &str,
    host: &str,
    username: &str,
    session_type: crate::session::SessionType,
) {
    let settings = state.session_store.lock().await.get_settings();
    if settings.enable_sftp_log {
        let mut lm = state.ssh_log_manager.lock().await;
        match lm.start_log(session_id, session_type, host, username, &settings) {
            Ok(()) => lm.enable_writing(session_id),
            Err(e) => lm.report_error(&e),
        }
    }
}

/// 작업 한 줄 기록 (로그가 꺼져 있으면 아무것도 안 함)
pub(crate) async fn log(state: &tauri::State<'_, AppState>, id: &str, msg: &str) {
    state.ssh_log_manager.lock().await.write_line(id, msg);
}

/// 작업 결과를 기록하고 그대로 돌려준다
pub(crate) async fn log_result(state: &tauri::State<'_, AppState>, id: &str, what: String, r: Result<(), String>) -> Result<(), String> {
    match &r {
        Ok(_) => log(state, id, &format!("{} - OK", what)).await,
        Err(e) => log(state, id, &format!("{} - FAILED: {}", what, e)).await,
    }
    r
}

/// 서버에 한꺼번에 몇 개씩 묻거나 시킬지 (하나씩 하면 먼 서버에서는 답을 기다리는 데 시간을 다 쓴다)
const PARALLEL: usize = 16;
/// 폴더 목록을 한꺼번에 몇 개씩 읽을지. 읽는 동안 서버에 열려 있으므로 적게 둔다
const DIR_PARALLEL: usize = 8;

#[tauri::command]
pub async fn sftp_list_dir(state: tauri::State<'_, AppState>, session_id: String, path: String) -> Result<Vec<FileEntry>, String> {
    let mut files = if let Some(c) = state.ftp_manager.get(&session_id) {
        crate::ftp::list_dir(c, path).await?
    } else if let Some(c) = state.s3_manager.get(&session_id) {
        crate::s3::list_dir(&c, &path).await?
    } else {
        list_dir(&session(&state, &session_id)?.sftp, &path).await?
    };
    // 폴더 먼저, 그다음 이름(대소문자 무시). 소문자 이름은 항목마다 한 번만 만든다
    files.sort_by_cached_key(|f| (!f.is_dir, f.name.to_lowercase()));
    Ok(files)
}

async fn list_dir(sftp: &SftpSession, path: &str) -> Result<Vec<FileEntry>, String> {
    let entries = sftp.read_dir(path).await.map_err(|e| err("Failed to list directory", e))?;
    let files = stream::iter(entries)
        .map(|entry| async move {
            let name = entry.file_name();
            let full_path = join(path, &name);
            let meta = entry.metadata();
            // 심볼릭 링크는 가리키는 대상이 폴더인지 확인
            let is_dir = meta.is_dir() || (meta.is_symlink() && sftp.metadata(&full_path).await.is_ok_and(|m| m.is_dir()));
            FileEntry {
                name,
                path: full_path,
                is_dir,
                size: meta.size.unwrap_or(0),
                modified: meta.mtime.map(|t| format_time(t as i64)).unwrap_or_default(),
                permissions: format_permissions(meta.permissions.unwrap_or(0)),
            }
        })
        .buffered(PARALLEL)
        .collect()
        .await;
    Ok(files)
}

// ─── 전송 (여러 파일·폴더, 진행률, 취소) ─────────────────────────────────────

/// 취소 요청된 전송 id 목록
fn cancel_set() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

pub(crate) fn is_cancelled(transfer_id: &str) -> bool {
    cancel_set().lock().map(|s| s.contains(transfer_id)).unwrap_or(false)
}

/// 진행 중인 전송 취소 (SFTP·S3는 조각을 기다리는 중에도, FTP는 다음 조각을 보내기 전에 멈춘다)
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

/// 미래(요청)를 기다리되 전송이 취소되면 바로 그만둔다 (기다리던 요청은 버려진다)
pub(crate) async fn cancellable<T>(transfer_id: &str, fut: impl Future<Output = T>) -> Result<T, String> {
    tokio::pin!(fut);
    loop {
        // 기다리기 전에 먼저 본다: 금방 끝나는 요청이 이어질 때도 취소를 알아챈다
        not_cancelled(transfer_id)?;
        tokio::select! {
            r = &mut fut => return Ok(r),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
}

#[derive(Deserialize)]
pub struct RemoteItem {
    pub path: String,
    pub is_dir: bool,
    /// 목록에 나온 크기 (진행률에만 쓴다. 링크처럼 모르면 0)
    #[serde(default)]
    pub size: u64,
}

#[derive(Serialize)]
pub struct TransferResult {
    files: usize,
    /// 옮길 수 없어서 건너뛴 항목 수 (폴더를 가리키는 링크, 파이프 같은 특수 파일, 이 PC에서 쓸 수 없거나 겹치는 이름 등)
    skipped: usize,
}

/// 덮어쓸 파일이 있으면 전송하지 않았음을 알리는 오류를 돌려준다: "SFTP_EXISTS|개수|이름1, 이름2..."
pub(crate) fn none_exists(names: &[String]) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    Err(format!("SFTP_EXISTS|{}|{}", names.len(), names[..names.len().min(5)].join(", ")))
}

/// 전송 하나의 진행률. 150ms마다, 그리고 파일이 바뀔 때와 끝날 때 `sftp-progress` 이벤트를 보낸다
pub(crate) struct Tracker<'a> {
    app: &'a tauri::AppHandle,
    p: Progress,
    last: Instant,
}

impl<'a> Tracker<'a> {
    /// sizes: 보낼 파일들의 크기
    pub(crate) fn new(app: &'a tauri::AppHandle, transfer_id: &str, sizes: impl ExactSizeIterator<Item = u64>) -> Self {
        let files_total = sizes.len();
        let mut t = Self {
            app,
            p: Progress {
                transfer_id: transfer_id.into(),
                name: String::new(),
                done: 0,
                total: sizes.sum(),
                files_done: 0,
                files_total,
            },
            last: Instant::now(),
        };
        t.emit();
        t
    }
    fn emit(&mut self) {
        self.last = Instant::now();
        let _ = self.app.emit("sftp-progress", self.p.clone());
    }
    /// 파일 하나를 시작한다
    pub(crate) fn start(&mut self, name: impl Into<String>) {
        self.p.name = name.into();
        self.emit();
    }
    /// n바이트를 더 옮겼다
    pub(crate) fn add(&mut self, n: usize) {
        self.p.done += n as u64;
        // 처음에 안 크기는 틀릴 수 있다 (링크는 링크 자신의 크기로 온다, 받는 사이에 커지는 파일)
        self.p.total = self.p.total.max(self.p.done);
        if self.last.elapsed() > Duration::from_millis(150) {
            self.emit();
        }
    }
    /// 파일 하나를 마쳤다
    pub(crate) fn file_done(&mut self) {
        self.p.files_done += 1;
    }
    pub(crate) fn result(&self, skipped: usize) -> TransferResult {
        TransferResult { files: self.p.files_done, skipped }
    }
}

/// 끝나면 (실패하거나 취소해서 도중에 그만둘 때도) 마지막 상태를 보낸다
impl Drop for Tracker<'_> {
    fn drop(&mut self) {
        self.emit();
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

/// 받은 항목을 둘 로컬 경로. 다른 이름으로 저장(save_as)할 때는 사용자가 고른 경로를 쓰므로 원격 이름을 검사하지 않는다
pub(crate) fn local_target(item: &RemoteItem, save_as: Option<&str>, local_dir: Option<&str>) -> Result<PathBuf, String> {
    if let Some(f) = save_as {
        return Ok(f.into());
    }
    let name = safe_local_name(split_parent(&item.path).1)?;
    Ok(Path::new(local_dir.ok_or("No target folder")?).join(name))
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
    // 예약된 장치 이름: 확장자가 붙어도("NUL.txt") 파일이 아니라 장치로 열린다. COM·LPT 뒤에는 위 첨자 숫자도 된다
    let stem = name.split_once('.').map_or(name, |(s, _)| s).trim_end_matches(' ').to_ascii_uppercase();
    let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).unwrap_or_default();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || matches!(port, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
}

/// 받는 동안 쓰는 임시 파일 이름: "<이름>.part", n이 1 이상이면 "<이름>.<n>.part"
fn part_path(local: &Path, n: u32) -> PathBuf {
    let mut part = local.as_os_str().to_owned();
    if n > 0 {
        part.push(format!(".{}", n));
    }
    part.push(".part");
    PathBuf::from(part)
}

/// 임시 파일 이름을 몇 개까지 바꿔 가며 시도할지
const PART_TRIES: u32 = 100;

/// 받는 동안 쓸 임시 파일을 새로 만든다.
/// 같은 이름의 파일이 이미 있으면 사용자의 파일일 수 있으므로 덮어쓰지 않고 다른 이름("<이름>.1.part"…)을 쓴다.
pub(crate) fn create_part_blocking(local: &Path) -> Result<(PathBuf, std::fs::File), String> {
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
pub(crate) async fn create_part(local: &Path) -> Result<(PathBuf, tokio::fs::File), String> {
    let local = local.to_path_buf();
    let (part, f) = blocking(move || create_part_blocking(&local)).await?;
    Ok((part, tokio::fs::File::from_std(f)))
}

/// 다 받았으면 임시 파일(part)을 원래 이름으로 바꾸고, 실패했으면 지운다 (SFTP·S3용)
pub(crate) async fn finish_part(r: Result<(), String>, part: &Path, local: &Path) -> Result<(), String> {
    let r = match r {
        Ok(()) => tokio::fs::rename(part, local).await.map_err(|e| format!("Failed to save {}: {}", local.display(), e)),
        e => e,
    };
    if r.is_err() {
        let _ = tokio::fs::remove_file(part).await;
    }
    r
}

/// 받을 자리에 같은 이름의 파일이 있으면 덮어쓸지 묻게 하는 오류를 돌려준다
pub(crate) fn check_existing<'a>(targets: impl Iterator<Item = &'a PathBuf>) -> Result<(), String> {
    let existing: Vec<String> = targets.filter(|p| p.exists()).map(|p| file_name(p)).collect();
    none_exists(&existing)
}

/// 로컬 경로의 마지막 이름
pub(crate) fn file_name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// 이번에 받는 파일들의 소문자 경로 → 받은 경로. 대소문자만 다른 이름("A.txt"와 "a.txt")은 macOS·Windows에서 같은 파일이라,
/// 그대로 받으면 뒤의 것이 앞의 것을 덮어쓴다. 이번에 만든 폴더도 넣는다: 폴더와 겹치는 파일("build/"와 "BUILD", S3의 "a/b"와 "a")은
/// 저장할 수 없어, 그대로 받으면 거기서 전체가 멈춘다
#[derive(Default)]
pub(crate) struct CaseTwins<'a>(HashMap<String, &'a Path>);

impl<'a> CaseTwins<'a> {
    pub(crate) const SKIPPED: &'static str = "SKIPPED: a file or folder with the same name (ignoring letter case) was already downloaded";

    /// dirs: 이번에 만든 폴더들. S3는 맨 안쪽 폴더만 넣기도 하므로 그 위의 폴더까지 넣는다
    pub(crate) fn new(dirs: &'a [PathBuf]) -> Self {
        let mut twins = Self::default();
        let all: HashSet<&Path> = dirs.iter().flat_map(|d| d.components().as_path().ancestors()).collect();
        for d in all {
            twins.seen(d);
        }
        twins
    }

    /// 앞에서 받은 파일이나 만든 폴더와 디스크에서 같은 것이면 true (건너뛰어야 한다)
    pub(crate) fn seen(&mut self, local: &'a Path) -> bool {
        let path = local.to_string_lossy();
        // 한글을 자모로 푼 이름(Mac에서 올린 것)과 합친 이름도 macOS의 디스크에서는 같은 파일이다
        let path = if cfg!(target_os = "macos") { crate::rdp_clipfile::compose_hangul(&path) } else { path.into_owned() };
        self.0.insert(path.to_lowercase(), local).is_some_and(|before| crate::local_fs::same_file(before, local))
    }
}

/// 서버가 "그런 파일·폴더가 없다"고 분명히 답한 오류인지
fn is_not_found(e: &SftpError) -> bool {
    matches!(e, SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

/// 폴더 여러 개의 목록을 한꺼번에 읽는다. 하나가 실패해도 함께 보낸 것은 끝까지 기다린다 (도중에 그만두면 서버에 폴더가 열린 채 남는다)
async fn read_dirs(sftp: &SftpSession, dirs: &[&str]) -> Vec<Result<ReadDir, SftpError>> {
    let mut lists = join_all(dirs.iter().map(|d| sftp.read_dir(*d))).await;
    // 한꺼번에 열 수 있는 수가 적은 서버가 있다 → 까닭을 말하지 않고 거절한 것은 하나씩 다시 읽어 본다
    for (d, r) in dirs.iter().zip(&mut lists) {
        let retry = match r {
            Err(SftpError::Status(s)) => s.status_code == StatusCode::Failure,
            Err(SftpError::Limited(_)) => true,
            _ => false,
        };
        if retry && dirs.len() > 1 {
            *r = sftp.read_dir(*d).await;
        }
    }
    lists
}

/// 파이프·장치·소켓인지. 파이프는 열면 서버가 답을 하지 않아 연결까지 못 쓰게 되고, 소켓은 열리지 않는다. 종류를 알려 주지 않는 서버면 false
fn is_special(m: &Metadata) -> bool {
    matches!(m.permissions.unwrap_or(0) & 0o170000, 0o010000 | 0o020000 | 0o060000 | 0o140000)
}

/// 폴더 아래의 파일들(원격 경로, 상대 경로, 크기)과 폴더들(상대 경로. 처음 것은 자기 자신이라 비어 있고, 위 폴더가 먼저 온다)
pub(crate) type Tree = (Vec<(String, String, u64)>, Vec<String>);

/// 원격 폴더 아래의 모든 파일과 폴더를 모은다
/// `check_names`: 받기처럼 로컬에 파일을 만들 때만 서버가 준 이름을 검사한다 (삭제에는 필요 없음)
/// 받기에서 로컬 이름으로 쓸 수 없거나 열 수 없는 항목은 그 항목만(폴더면 그 안까지) 건너뛰고 `skipped`에 더한다.
/// 하위의 심볼릭 링크는 따라가지 않는다: 삭제는 링크만 지우고, 받기는 폴더를 가리키는 링크를 건너뛴다.
/// `transfer_id`: 목록을 만드는 사이에 취소하면 멈춘다 (삭제는 빈 글)
async fn walk_remote(sftp: &SftpSession, root: &str, check_names: bool, skipped: &mut usize, transfer_id: &str) -> Result<Tree, String> {
    let mut files = Vec::new();
    let mut dirs = vec![String::new()];
    let mut level = vec![(root.to_string(), String::new())];
    while !level.is_empty() {
        // 깊이가 같은 폴더들을 함께 읽는다 (폴더마다 네 번 넘게 오가므로, 하나씩 하면 먼 서버에서는 폴더 수백 개에 몇십 초가 걸린다)
        for group in std::mem::take(&mut level).chunks(DIR_PARALLEL) {
            not_cancelled(transfer_id)?;
            let paths: Vec<&str> = group.iter().map(|(dir, _)| dir.as_str()).collect();
            for ((dir, rel), entries) in group.iter().zip(read_dirs(sftp, &paths).await) {
                let entries = entries.map_err(|e| err(&format!("Failed to list {}", dir), e))?;
                let mut found = stream::iter(entries)
                    .map(|e| async move {
                        let (name, meta) = (e.file_name(), e.metadata());
                        let full = join(dir, &name);
                        let skip = check_names && (safe_local_name(&name).is_err() || !can_open(sftp, &name, &full, &meta).await);
                        (name, full, meta, skip)
                    })
                    .buffered(PARALLEL);
                while let Some((name, full, meta, skip)) = found.next().await {
                    not_cancelled(transfer_id)?;
                    if skip {
                        *skipped += 1;
                        continue;
                    }
                    let rel_path = if rel.is_empty() { name } else { format!("{}/{}", rel, name) };
                    if meta.is_dir() {
                        dirs.push(rel_path.clone());
                        level.push((full, rel_path));
                    } else {
                        files.push((full, rel_path, meta.size.unwrap_or(0)));
                    }
                }
            }
        }
    }
    Ok((files, dirs))
}

/// 받을 때 열 수 있는 항목인지. 폴더를 가리키는 링크, 끊어진 링크, 파이프·소켓·장치, UTF-8이 아닌 이름(깨진 글자로 와서 그 이름으로는 찾지 못한다)이면 false.
/// 하나라도 그냥 열면 오류가 나서 폴더 받기 전체가 멈춘다
async fn can_open(sftp: &SftpSession, name: &str, full: &str, meta: &Metadata) -> bool {
    if !meta.is_symlink() && !name.contains(char::REPLACEMENT_CHARACTER) {
        return !is_special(meta);
    }
    match sftp.metadata(full).await {
        Ok(m) => !is_special(&m) && !(meta.is_symlink() && m.is_dir()),
        Err(e) => !is_not_found(&e),
    }
}

/// 원격 파일 하나를 로컬로.
/// "<이름>.part"에 받은 뒤 다 받으면 원래 이름으로 바꾼다 → 받다가 끊기거나 취소돼도 같은 이름의 기존 파일은 그대로 남는다.
/// (".part" 이름이 이미 있으면 덮어쓰지 않고 다른 임시 이름을 쓴다 — create_part)
async fn copy_down(conn: &Arc<SftpConn>, remote: &str, local: &Path, t: &mut Tracker<'_>, transfer_id: &str) -> Result<(), String> {
    let (part, dst) = create_part(local).await?;
    let r = copy_down_to(conn, remote, dst, &part, t, transfer_id).await;
    finish_part(r, &part, local).await
}

/// dst: 이미 만들어 둔 임시 파일, local: 그 경로 (오류 문구용)
async fn copy_down_to(
    conn: &Arc<SftpConn>,
    remote: &str,
    mut dst: tokio::fs::File,
    local: &Path,
    t: &mut Tracker<'_>,
    transfer_id: &str,
) -> Result<(), String> {
    // 여는 요청은 도중에 버리면 서버에 파일이 열린 채 남는다 → 뒤에서 끝까지 하게 두고, 취소하면 기다리지만 않는다 (늦게 열린 것은 버려지면서 닫힌다)
    let (c, path) = (conn.clone(), remote.to_string());
    let open = tauri::async_runtime::spawn(async move { c.sftp.open(path).await });
    let opened = cancellable(transfer_id, open).await?.map_err(|e| e.to_string())?;
    let mut src = opened.map_err(|e| err(&format!("Failed to open {}", remote), e))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = cancellable(transfer_id, src.read(&mut buf)).await?.map_err(|e| err("Download failed", e))?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n]).await.map_err(|e| format!("Failed to write {}: {}", local.display(), e))?;
        t.add(n);
    }
    // 파일 쓰기는 뒤에서 처리되므로 마지막 조각의 오류(디스크 가득 참 등)는 여기서 나온다
    dst.flush().await.map_err(|e| format!("Failed to write {}: {}", local.display(), e))
}

/// 원격 파일의 크기와 수정 시각 (없거나 알 수 없으면 None)
async fn stamp(sftp: &SftpSession, remote: &str) -> Option<(Option<u64>, Option<u32>)> {
    sftp.metadata(remote).await.ok().map(|m| (m.size, m.mtime))
}

/// 원격 파일 하나를 올릴 차례 (SFTP·FTP). 같은 파일을 겹쳐 올리면 두 내용이 섞이고, 그만둔 쪽이 온전한 파일을 지울 수도 있다
/// → 한 번에 하나만 올린다. 들고 있는 동안 내 차례이고, 나머지는 온 순서대로 기다린다 (다른 탭에서 올린 것도)
pub(crate) struct Turn(OwnedMutexGuard<()>);

impl Turn {
    pub(crate) async fn wait(server: &str, remote: &str) -> Self {
        static FILES: Mutex<BTreeMap<String, Weak<tokio::sync::Mutex<()>>>> = Mutex::new(BTreeMap::new());
        let file = {
            let mut files = FILES.lock().unwrap_or_else(|e| e.into_inner());
            files.retain(|_, f| f.strong_count() > 0);
            let key = format!("{} {}", server, remote);
            files.get(&key).and_then(Weak::upgrade).unwrap_or_else(|| {
                let f = Arc::default();
                files.insert(key, Arc::downgrade(&f));
                f
            })
        };
        Turn(file.lock_owned().await)
    }

    /// 답이 오지 않을 때 뒷정리를 언제까지 기다릴지: 1분. 기다리는 것이 있으면 15초쯤 (그쪽이 비우고 새로 쓰므로 지우지 않아도 된다.
    /// 더 짧으면 느린 회선에서 앞서 보낸 것(0.5MB까지)이 아직 가는 중인데 포기한다)
    async fn give_up(&self) {
        for n in 1..=12 {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if n >= 3 && Arc::strong_count(OwnedMutexGuard::mutex(&self.0)) > 1 {
                break;
            }
        }
    }
}

/// 올리다 만(잘린) 원격 파일을 지운다. 파일은 닫아 둔 뒤에 부른다. before: 올리기 전에 있던 파일의 정보, sent: 보내려 한 크기
async fn remove_partial(sftp: &SftpSession, remote: &str, before: Option<(Option<u64>, Option<u32>)>, sent: u64, turn: &Turn) {
    // 먼저 물어보고, 답을 듣지 못하면 지우기를 보내지 않는다: 회선이 죽었거나 함께 받는 자료가 밀려 있으면
    // 한참 뒤에 닿아, 그사이 다시 올린 파일을 지운다
    let ask = async { tokio::join!(stamp(sftp, remote), sftp.symlink_metadata(remote)) };
    let (now, link) = tokio::select! {
        r = ask => r,
        _ = turn.give_up() => return,
    };
    // 올리기 전 그대로: 다 받은 뒤에야 기존 파일과 바꾸는 서버는(S3에 저장하는 SFTP 서비스 등) 올리기가 실패하면 기존 파일을 지켜 둔다
    let kept = before.is_some() && now == before;
    // 보낸 것보다 크면 그사이 다른 기기나 다른 주소로 올린 것이다
    let other = now.and_then(|(size, _)| size).is_some_and(|n| n > sent);
    // 링크를 지우면 링크만 없어지고 잘린 실제 파일은 남으므로 그대로 둔다 (다시 올리면 제자리에 저장된다)
    if kept || other || link.is_ok_and(|m| m.is_symlink()) {
        return;
    }
    let _ = tokio::time::timeout(Duration::from_secs(60), sftp.remove_file(remote)).await;
}

/// 올리기의 한 걸음(조각 쓰기, 닫기)을 mins분까지만 기다린다. 올리는 중에 회선이 죽으면 보내던 것이 소켓에서 막혀
/// SSH가 keepalive도 보내지 못하므로, 여기서 알아채지 않으면 WAIT_MOVING까지 기다린다
async fn step(mins: u64, fut: impl Future<Output = std::io::Result<()>>) -> std::io::Result<()> {
    tokio::time::timeout(Duration::from_secs(mins * 60), fut).await.unwrap_or_else(|_| Err(SftpError::Timeout.into()))
}

/// 로컬 파일 하나를 원격으로. 취소되거나 실패하면 올리다 만 파일이 정상 이름으로 남지 않게 지운다
async fn copy_up(
    conn: &SftpConn,
    local: &Path,
    remote: &str,
    overwrite: bool,
    t: &mut Tracker<'_>,
    transfer_id: &str,
) -> Result<(), String> {
    let sftp = &conn.sftp;
    let turn = cancellable(transfer_id, Turn::wait(&conn.server, remote)).await?;
    let read_err = |e: std::io::Error| format!("Failed to read {}: {}", local.display(), e);
    let mut src = tokio::fs::File::open(local).await.map_err(read_err)?;
    let before = if overwrite { cancellable(transfer_id, stamp(sftp, remote)).await? } else { None };
    let mut buf = vec![0u8; CHUNK];
    // 올리기를 시작하면 서버의 기존 파일이 비워진다 → 그 전에 첫 조각을 읽어, 읽을 수 없는 파일(다른 프로그램이 잠근 것 등)이면 여기서 멈춘다
    let mut n = src.read(&mut buf).await.map_err(read_err)?;
    // 앞 파일을 마무리하는 동안 취소했을 때도 마찬가지다
    not_cancelled(transfer_id)?;
    let mut sent = 0;
    let mut dst = sftp.create(remote).await.map_err(|e| err(&format!("Failed to create {}", remote), e))?;
    let result: Result<(), String> = async {
        let mut first = true;
        while n > 0 {
            sent += n as u64;
            let write = step(1, dst.write_all(&buf[..n]));
            // 취소는 첫 조각을 보낸 뒤부터 본다: 한 조각짜리 작은 파일은 시작했으면 끝까지 올린다
            // (여기서 멈추면 한 바이트도 못 올린 채 서버의 기존 파일만 없어진다)
            let r = if first { write.await } else { cancellable(transfer_id, write).await? };
            r.map_err(|e| err("Upload failed", e))?;
            first = false;
            t.add(n);
            n = src.read(&mut buf).await.map_err(read_err)?;
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        // 버리면 닫기 요청이 나간다. 답은 기다리지 않는다: 서버는 온 순서대로 처리한다 (열린 파일은 지우지 못하는 서버가 있어 먼저 닫는다)
        drop(dst);
        // 답이 없어서 그만둔 것이면 물어볼 것도 없다
        if !e.starts_with(LOST) {
            remove_partial(sftp, remote, before, sent, &turn).await;
        }
        return Err(e);
    }
    // 쓰기는 응답을 기다리지 않고 보내므로, 마지막 조각들의 실패(디스크 가득 참, 용량 제한 등)는 닫을 때 나온다.
    // 그 답을 다 받은 뒤에 닫기의 답을 또 기다리므로 두 걸음이다
    if let Err(e) = step(2, dst.shutdown()).await {
        drop(dst);
        // 응답이 늦은 것뿐이면(시간 초과) 서버에는 다 저장됐을 수 있으므로 지우지 않는다
        if e.kind() != std::io::ErrorKind::TimedOut {
            remove_partial(sftp, remote, before, sent, &turn).await;
        }
        return Err(err("Failed to close remote file", e));
    }
    Ok(())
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
    overwrite: bool,
) -> Result<TransferResult, String> {
    let r = if let Some(c) = state.ftp_manager.get(&session_id) {
        crate::ftp::download(app, c, session_id, transfer_id.clone(), items, local_dir, local_file, overwrite).await
    } else if let Some(c) = state.s3_manager.get(&session_id) {
        crate::s3::download(&app, &state, &c, &session_id, &transfer_id, &items, local_dir.as_deref(), local_file.as_deref(), overwrite).await
    } else {
        download(&app, &state, &session_id, &transfer_id, &items, local_dir.as_deref(), local_file.as_deref(), overwrite).await
    };
    // 중간에 오류로 끝나도 취소 표시가 남지 않게 여기서 지운다
    cancel_set().lock().map(|mut s| s.remove(&transfer_id)).ok();
    r
}

async fn download(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    session_id: &str,
    transfer_id: &str,
    items: &[RemoteItem],
    local_dir: Option<&str>,
    local_file: Option<&str>,
    overwrite: bool,
) -> Result<TransferResult, String> {
    let conn = session(state, session_id)?;
    let sftp = &conn.sftp;
    let _moving = Moving::start(&conn);

    // 1) 받을 파일 목록 만들기
    // 고른 파일의 정보는 한꺼번에 몇 개씩 묻는다 (하나씩 하면 먼 서버에서는 수백 개를 골랐을 때 한참 뒤에야 받기 시작한다)
    let mut metas = Vec::with_capacity(items.len());
    for group in items.chunks(PARALLEL) {
        let asks = group.iter().map(|item| async move { if item.is_dir { Metadata::default() } else { sftp.metadata(&item.path).await.unwrap_or_default() } });
        metas.extend(cancellable(transfer_id, join_all(asks)).await?);
    }
    let mut skipped = 0;
    let mut jobs: Vec<(String, PathBuf, u64)> = Vec::new();
    let mut make_dirs: Vec<PathBuf> = Vec::new();
    let save_as = local_file.filter(|_| items.len() == 1 && !items[0].is_dir);
    for (item, meta) in items.iter().zip(metas) {
        let local = local_target(item, save_as, local_dir)?;
        if item.is_dir {
            let (files, dirs) = walk_remote(sftp, &item.path, true, &mut skipped, transfer_id).await?;
            make_dirs.extend(dirs.iter().map(|d| local.join(d)));
            jobs.extend(files.into_iter().map(|(r, rel, size)| (r, local.join(rel), size)));
        } else if is_special(&meta) {
            skipped += 1;
        } else {
            jobs.push((item.path.clone(), local, meta.size.unwrap_or(item.size)));
        }
    }
    // 같은 이름의 로컬 파일이 있으면 먼저 묻는다 (다른 이름으로 저장은 저장 창이 이미 물어봄)
    if !overwrite && save_as.is_none() {
        not_cancelled(transfer_id)?;
        // 네트워크 드라이브에서는 파일마다 오래 걸릴 수 있다
        jobs = blocking(move || check_existing(jobs.iter().map(|j| &j.1)).map(|()| jobs)).await?;
    }
    for d in &make_dirs {
        tokio::fs::create_dir_all(d).await.map_err(|e| format!("Failed to create {}: {}", d.display(), e))?;
    }

    // 2) 차례로 받기
    let mut t = Tracker::new(app, transfer_id, jobs.iter().map(|j| j.2));
    let mut twins = CaseTwins::new(&make_dirs);
    for (remote, local, _) in &jobs {
        if twins.seen(local) {
            skipped += 1;
            log(state, session_id, &format!("DOWNLOAD {} - {}", remote, CaseTwins::SKIPPED)).await;
            continue;
        }
        t.start(split_parent(remote).1);
        let r = copy_down(&conn, remote, local, &mut t, transfer_id).await;
        log_result(state, session_id, format!("DOWNLOAD {} -> {}", remote, local.display()), r).await?;
        t.file_done();
    }
    Ok(t.result(skipped))
}

/// 올릴 것: 파일(로컬 경로, 원격 경로, 크기), 만들 원격 폴더, 건너뛴 수
type Upload = (Vec<(PathBuf, String, u64)>, Vec<String>, usize);

/// 올릴 로컬 파일 목록을 만든다 (SFTP·FTP·S3 공용)
pub(crate) fn collect_upload(local_paths: &[String], remote_dir: &str, transfer_id: &str) -> Result<Upload, String> {
    let mut skipped = 0;
    let mut jobs = Vec::new();
    let mut make_dirs = Vec::new();
    for lp in local_paths {
        let p = PathBuf::from(lp);
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "upload".into());
        let meta = std::fs::metadata(&p).map_err(|e| format!("Cannot read {}: {}", lp, e))?;
        let remote = join(remote_dir, &name);
        if meta.is_dir() {
            make_dirs.push(remote.clone());
            // 링크를 따라가므로 같은 폴더를 다시 도는 순환을 막는다
            let mut seen = HashSet::new();
            if let Ok(c) = std::fs::canonicalize(&p) {
                seen.insert(c);
            }
            let mut stack = vec![(p, remote)];
            while let Some((dir, rdir)) = stack.pop() {
                not_cancelled(transfer_id)?;
                let rd = std::fs::read_dir(&dir).map_err(|e| format!("Cannot read {}: {}", dir.display(), e))?;
                for e in rd {
                    let Ok(e) = e else {
                        skipped += 1;
                        continue;
                    };
                    let rpath = join(&rdir, &e.file_name().to_string_lossy());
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
                        // 파이프는 열면 끝없이 기다리고 소켓은 열리지 않으므로 보통 파일만 올린다
                        Ok(m) if m.is_file() => jobs.push((e.path(), rpath, m.len())),
                        _ => skipped += 1,
                    }
                }
            }
        } else if meta.is_file() {
            jobs.push((p, remote, meta.len()));
        } else {
            skipped += 1;
        }
    }
    // 여러 폴더에서 고른 파일의 이름이 같으면(찾기 결과에서 끌어다 놓은 것 등) 앞의 것만 올린다. 그대로 두면 뒤의 것이 말없이 덮어쓴다
    let (found, mut names) = (jobs.len(), HashSet::new());
    jobs.retain(|(_, remote, _)| names.insert(remote.clone()));
    skipped += found - jobs.len();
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
    overwrite: bool,
) -> Result<TransferResult, String> {
    let r = if let Some(c) = state.ftp_manager.get(&session_id) {
        crate::ftp::upload(app, c, session_id, transfer_id.clone(), local_paths, remote_dir, overwrite).await
    } else if let Some(c) = state.s3_manager.get(&session_id) {
        crate::s3::upload(&app, &state, &c, &session_id, &transfer_id, local_paths, remote_dir, overwrite).await
    } else {
        upload(&app, &state, &session_id, &transfer_id, local_paths, remote_dir, overwrite).await
    };
    // 중간에 오류로 끝나도 취소 표시가 남지 않게 여기서 지운다
    cancel_set().lock().map(|mut s| s.remove(&transfer_id)).ok();
    r
}

/// collect_upload를 별도 스레드에서 실행한다 (큰 폴더를 훑는 동안 비동기 작업이 멈추지 않게)
pub(crate) async fn collect_upload_async(local_paths: Vec<String>, remote_dir: String, transfer_id: String) -> Result<Upload, String> {
    blocking(move || collect_upload(&local_paths, &remote_dir, &transfer_id)).await
}

async fn upload(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    session_id: &str,
    transfer_id: &str,
    local_paths: Vec<String>,
    remote_dir: String,
    overwrite: bool,
) -> Result<TransferResult, String> {
    let conn = session(state, session_id)?;
    let sftp = &conn.sftp;
    let _moving = Moving::start(&conn);
    let _uploading = conn.uploading.read().await;

    // 1) 올릴 파일 목록 만들기 (폴더는 안쪽까지)
    let (jobs, mut make_dirs, skipped) = collect_upload_async(local_paths, remote_dir, transfer_id.to_string()).await?;
    // 같은 이름의 원격 파일이 있으면 먼저 묻는다 (폴더마다 목록을 한 번씩만 읽음)
    if !overwrite {
        let mut dirs: Vec<&str> = jobs.iter().map(|j| split_parent(&j.1).0).collect();
        dirs.sort_unstable();
        dirs.dedup();
        // 폴더별 이름 목록. None = 목록을 읽을 수 없는 폴더라서 파일마다 따로 확인한다
        let mut listed: HashMap<&str, Option<HashSet<String>>> = HashMap::new();
        for group in dirs.chunks(DIR_PARALLEL) {
            not_cancelled(transfer_id)?;
            for (&dir, names) in group.iter().zip(read_dirs(sftp, group).await) {
                let names = match names {
                    Ok(entries) => Some(entries.map(|e| e.file_name()).collect()),
                    // 폴더가 아직 없다(이번에 새로 만들 폴더) → 겹칠 파일이 없다
                    Err(e) if is_not_found(&e) => Some(HashSet::new()),
                    // 서버가 다른 이유로 거절(목록 읽기 권한 없음 등) → 파일마다 따로 확인한다
                    Err(SftpError::Status(_)) => None,
                    // 연결 문제 → 확인하지 못한 채 덮어쓰지 않고 멈춘다
                    Err(e) => return Err(err(&format!("Failed to list {}", dir), e)),
                };
                listed.insert(dir, names);
            }
        }
        let mut existing = Vec::new();
        for (_, remote, _) in &jobs {
            not_cancelled(transfer_id)?;
            let (dir, name) = split_parent(remote);
            let exists = match &listed[dir] {
                Some(names) => names.contains(name),
                // 서버가 "있다"고 답한 경우만 있는 것으로 본다 (없음·알 수 없음은 그대로 진행)
                None => sftp.symlink_metadata(remote).await.is_ok(),
            };
            if exists {
                existing.push(name.to_string());
            }
        }
        not_cancelled(transfer_id)?;
        none_exists(&existing)?;
    }
    // 이미 있으면 실패해도 무시. 위 폴더가 먼저 있어야 하므로 깊이가 같은 폴더끼리 한꺼번에 몇 개씩 만든다
    let depth = |d: &String| d.matches('/').count();
    make_dirs.sort_by_key(depth);
    for same in make_dirs.chunk_by(|a, b| depth(a) == depth(b)) {
        for group in same.chunks(PARALLEL) {
            cancellable(transfer_id, join_all(group.iter().map(|d| sftp.create_dir(d)))).await?;
        }
    }

    // 2) 차례로 올리기
    let mut t = Tracker::new(app, transfer_id, jobs.iter().map(|j| j.2));
    for (local, remote, _) in &jobs {
        t.start(file_name(local));
        let r = copy_up(&conn, local, remote, overwrite, &mut t, transfer_id).await;
        log_result(state, session_id, format!("UPLOAD {} -> {}", local.display(), remote), r).await?;
        t.file_done();
    }
    Ok(t.result(skipped))
}

/// 삭제. 폴더는 안의 내용까지 모두 지운다.
#[tauri::command]
pub async fn sftp_delete(state: tauri::State<'_, AppState>, session_id: String, path: String, is_dir: bool) -> Result<(), String> {
    let r = if let Some(c) = state.ftp_manager.get(&session_id) {
        crate::ftp::delete(c, path.clone(), is_dir).await
    } else if let Some(c) = state.s3_manager.get(&session_id) {
        crate::s3::delete(&c, &path, is_dir).await
    } else {
        delete(&session(&state, &session_id)?.sftp, &path, is_dir).await
    };
    log_result(&state, &session_id, format!("DELETE {}", path), r).await
}

async fn delete(sftp: &SftpSession, path: &str, is_dir: bool) -> Result<(), String> {
    // 폴더를 가리키는 링크는 목록에 폴더로 보이지만, 링크만 지워야 한다 (대상 내용은 건드리지 않음).
    // 링크인지 확인하지 못하면 지우지 않는다: 링크를 폴더로 알고 지우면 링크가 가리키는 폴더의 내용이 지워진다 (FTP도 같다)
    let is_link = is_dir && sftp.symlink_metadata(path).await.map_err(|e| err(&format!("Failed to delete {}", path), e))?.is_symlink();
    if !is_dir || is_link {
        return sftp.remove_file(path).await.map_err(|e| err("Failed to delete file", e));
    }
    let (files, dirs) = walk_remote(sftp, path, false, &mut 0, "").await?;
    for (f, _, _) in files {
        sftp.remove_file(&f).await.map_err(|e| err(&format!("Failed to delete {}", f), e))?;
    }
    // 위 폴더가 먼저 들어 있으므로 거꾸로 지운다
    for d in dirs.iter().rev() {
        let full = if d.is_empty() { path.to_string() } else { join(path, d) };
        sftp.remove_dir(&full).await.map_err(|e| err(&format!("Failed to delete {}", full), e))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn sftp_mkdir(state: tauri::State<'_, AppState>, session_id: String, path: String) -> Result<(), String> {
    let r = if let Some(c) = state.ftp_manager.get(&session_id) {
        crate::ftp::mkdir(c, path.clone()).await
    } else if let Some(c) = state.s3_manager.get(&session_id) {
        crate::s3::mkdir(&c, &path).await
    } else {
        session(&state, &session_id)?.sftp.create_dir(&path).await.map_err(|e| err("Failed to create folder", e))
    };
    log_result(&state, &session_id, format!("MKDIR {}", path), r).await
}

#[tauri::command]
pub async fn sftp_rename(state: tauri::State<'_, AppState>, session_id: String, old_path: String, new_path: String) -> Result<(), String> {
    let r = if let Some(c) = state.ftp_manager.get(&session_id) {
        crate::ftp::rename(c, old_path.clone(), new_path.clone()).await
    } else if let Some(c) = state.s3_manager.get(&session_id) {
        crate::s3::rename(&c, &old_path, &new_path).await
    } else {
        session(&state, &session_id)?.sftp.rename(&old_path, &new_path).await.map_err(|e| err("Failed to rename", e))
    };
    log_result(&state, &session_id, format!("RENAME {} -> {}", old_path, new_path), r).await
}

/// 권한 변경 (mode 예: 0o755). S3에는 권한이 없어 화면이 부르지 않는다
#[tauri::command]
pub async fn sftp_chmod(state: tauri::State<'_, AppState>, session_id: String, path: String, mode: u32) -> Result<(), String> {
    let mode = mode & 0o7777;
    let r = if let Some(c) = state.ftp_manager.get(&session_id) {
        crate::ftp::chmod(c, path.clone(), mode).await
    } else {
        let attrs = Metadata { permissions: Some(mode), ..Default::default() };
        session(&state, &session_id)?.sftp.set_metadata(&path, attrs).await.map_err(|e| err("Failed to change permissions", e))
    };
    log_result(&state, &session_id, format!("CHMOD {:o} {}", mode, path), r).await
}

#[tauri::command]
pub async fn disconnect_sftp(state: tauri::State<'_, AppState>, session_id: String) -> Result<(), String> {
    if let Some(c) = state.ftp_manager.remove(&session_id) {
        // QUIT은 서버가 응답하지 않으면 시간이 걸리므로 기다리지 않는다
        tokio::task::spawn_blocking(move || c.close());
    }
    state.s3_manager.remove(&session_id);
    if let Some(c) = state.sftp_manager.remove(&session_id) {
        // 하던 전송은 화면이 먼저 취소한다. 바로 닫으면 올리다 만 파일을 지우라는 말이 서버에 가지 못하고 정상 이름으로 남는다
        // → 올리던 것의 뒷정리(remove_partial, 1분까지)가 끝난 뒤에 닫는다. 받던 것은 기다리지 않는다
        tauri::async_runtime::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(60), c.uploading.write()).await;
            let _ = c.sftp.close().await;
        });
    }
    let mut logs = state.ssh_log_manager.lock().await;
    logs.write_line(&session_id, "DISCONNECT");
    logs.stop_log(&session_id);
    Ok(())
}

/// 유닉스 시간 → 이 PC 시간대의 "YYYY-MM-DD HH:MM"
pub(crate) fn format_time(secs: i64) -> String {
    let (y, m, d, h, min, _) = crate::ssh_logger::local_parts(secs);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", y, m, d, h, min)
}

pub(crate) fn format_permissions(mode: u32) -> String {
    let mut s = String::from(match mode & 0o170000 {
        0o040000 => "d",
        0o120000 => "l",
        _ => "-",
    });
    // 소유자, 그룹, 그 밖. 실행 자리는 setuid·setgid·sticky가 있으면 s/S, t/T로 표시
    for (shift, special, c) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let on = |bit: u32| mode >> shift & bit != 0;
        s.push(if on(4) { 'r' } else { '-' });
        s.push(if on(2) { 'w' } else { '-' });
        s.push(match (mode & special != 0, on(1)) {
            (true, true) => c,
            (true, false) => c.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    s
}
