//! RDP 클립보드 파일 복사 (CLIPRDR 파일 스트림)
//!
//! - 내 PC → 원격: 내 PC 클립보드의 파일·폴더를 파일 목록(FileGroupDescriptorW)으로 알리고,
//!   원격이 붙여넣으면서 요청하는 크기·내용(FileContentsRequest)을 읽어서 준다.
//! - 원격 → 내 PC: 원격이 복사한 파일 목록을 받아 두었다가, 사용자가 "받기"를 누르면
//!   파일 내용을 조각조각 요청해 다운로드 폴더에 저장하고, 내 PC 클립보드에도 파일로 올린다.
//!
//! 파일 이름·경로는 원격이 보낸 값이므로 믿지 않는다: 받기 폴더 밖으로 나가는 경로는 거른다.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ironrdp_cliprdr::pdu::{ClipboardFileAttributes, FileContentsFlags, FileContentsRequest, FileDescriptor};

/// 한 번에 요청하는 파일 조각 크기
pub const CHUNK: u32 = 1 << 20;
/// 원격 요청 한 번에 읽어 주는 최대 크기 (원격이 아주 큰 조각을 요청해도 메모리를 지키고 화면이 멈추지 않게).
/// 원격은 짧게 받으면 나머지를 다시 요청한다
const MAX_SERVE: u32 = CHUNK;
/// 원격이 알려 주는 파일 하나의 최대 크기 (거짓 크기로 디스크를 채우는 것 방지)
const MAX_FILE: u64 = 1 << 40;
/// 내 PC → 원격으로 알릴 수 있는 최대 항목 수 (폴더 안 파일 포함)
pub const MAX_LOCAL_ITEMS: usize = 20_000;
/// CLIPRDR 파일 이름 최대 길이 (경로\이름, 문자 수). ironrdp가 이보다 긴 항목을 빼면
/// 번호가 밀리므로 여기서 먼저 같은 기준으로 거른다
const MAX_WIRE_NAME: usize = 259;

/// 받기 stream id (연결이 바뀌거나 받기를 다시 시작해도 겹치지 않게 프로세스 전체에서 늘린다)
static STREAM_SEQ: AtomicU32 = AtomicU32::new(1);
/// 받는 동안 쓰는 폴더 (다운로드 폴더 안). 다 받으면 다운로드 폴더로 옮기고 이 폴더는 지운다
const RECEIVING: &str = ".SeonTerm-receiving";
/// 지금 받고 있는 폴더들 (다른 RDP 탭이 새로 받기를 시작해도 지우지 않게, 앱을 끌 때 지울 수 있게)
static ACTIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// 앱을 끄는 중: 받던 스레드가 새 파일을 더 만들지 않게 한다
static QUITTING: AtomicBool = AtomicBool::new(false);
/// 마지막으로 받은 항목들 (폴더 열기가 골라서 보여 줌)
static LAST: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn lock(m: &'static Mutex<Vec<PathBuf>>) -> MutexGuard<'static, Vec<PathBuf>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 받은 파일을 저장하는 곳: 사용자의 다운로드 폴더 (Windows에서 위치를 옮겼으면 옮긴 곳)
pub fn download_dir() -> Option<PathBuf> {
    dirs::download_dir()
}

/// 마지막으로 받은 항목 가운데 아직 그 자리에 있는 것
pub fn last_received() -> Vec<PathBuf> {
    lock(&LAST).iter().filter(|p| p.exists()).cloned().collect()
}

/// ironrdp가 "절대 경로"로 보고 목록에서 빼는 이름 (FILECLIP_NO_FILE_PATHS). 같은 기준으로 미리 빼야 번호가 맞는다
fn wire_absolute(s: &str) -> bool {
    let mut c = s.chars();
    s.starts_with('/')
        || s.starts_with('\\')
        || matches!((c.next(), c.next()), (Some(a), Some(':')) if a.is_ascii_alphabetic())
}

/// macOS 파일 이름은 한글이 자모로 풀린(NFD) 형태라, 원격(Windows)에서 글자가 깨져 보이지 않게 한글 음절만 합친다
fn compose_hangul(s: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(s.len());
    for c in s.chars() {
        let u = c as u32;
        if let Some(&last) = out.last() {
            let l = last as u32;
            // 초성 + 중성
            if (0x1100..=0x1112).contains(&l) && (0x1161..=0x1175).contains(&u) {
                let syl = 0xAC00 + ((l - 0x1100) * 21 + (u - 0x1161)) * 28;
                *out.last_mut().unwrap() = char::from_u32(syl).unwrap_or(c);
                continue;
            }
            // 받침 없는 음절 + 종성
            if (0xAC00..=0xD7A3).contains(&l) && (l - 0xAC00).is_multiple_of(28) && (0x11A8..=0x11C2).contains(&u) {
                *out.last_mut().unwrap() = char::from_u32(l + (u - 0x11A7)).unwrap_or(c);
                continue;
            }
        }
        out.push(c);
    }
    out.into_iter().collect()
}

/// Windows FILETIME (1601-01-01부터 100ns 단위)
fn filetime(t: std::time::SystemTime) -> Option<u64> {
    let secs = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((secs.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(secs.subsec_nanos() / 100))
}

/// 내 PC 쪽 파일 목록: 원격에 알린 순서 그대로 (번호 = FileContentsRequest의 index)
#[derive(Debug, Default)]
pub struct LocalList {
    pub paths: Vec<PathBuf>,
}

/// 내 PC 클립보드의 파일·폴더를 원격에 알릴 목록으로 만든다.
/// 폴더는 폴더 항목을 먼저 넣고 그 안의 항목을 뒤에 넣는다 (Windows 탐색기가 폴더부터 만들 수 있게).
/// 바로가기(심볼릭 링크)는 따라가지 않는다 (순환 방지).
pub fn build_local_list(roots: &[PathBuf]) -> Result<(Vec<FileDescriptor>, LocalList), String> {
    let mut descs = Vec::new();
    let mut list = LocalList::default();
    for root in roots {
        let Some(name) = root.file_name().and_then(|n| n.to_str()).map(compose_hangul) else { continue };
        // 맨 위 이름이 걸리면 ironrdp가 그 아래 항목까지 모두 빼므로 통째로 건너뛴다
        if wire_absolute(&name) {
            continue;
        }
        add_entry(root, &name, None, &mut descs, &mut list)?;
    }
    Ok((descs, list))
}

fn add_entry(
    path: &Path,
    name: &str,
    rel: Option<&str>,
    descs: &mut Vec<FileDescriptor>,
    list: &mut LocalList,
) -> Result<(), String> {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return Ok(()) };
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    // UTF-16 길이로 잰다 (이모지 등은 2단위). ironrdp는 문자 수로 거르므로 이쪽이 항상 더 엄격해 번호가 어긋나지 않는다
    let wire_len = rel.map(|r| r.encode_utf16().count() + 1).unwrap_or(0) + name.encode_utf16().count();
    if name.is_empty() || wire_len > MAX_WIRE_NAME {
        return Ok(());
    }
    if descs.len() >= MAX_LOCAL_ITEMS {
        return Err("RDP_CLIP_TOO_MANY".into());
    }
    let mut d = FileDescriptor::new(name);
    if let Some(r) = rel {
        d = d.with_relative_path(r);
    }
    if let Some(t) = meta.modified().ok().and_then(filetime) {
        d = d.with_last_write_time(t);
    }
    if meta.is_dir() {
        descs.push(d.with_attributes(ClipboardFileAttributes::DIRECTORY).with_file_size(0));
        list.paths.push(path.to_path_buf());
        let child_rel = match rel {
            Some(r) => format!("{r}\\{name}"),
            None => name.to_string(),
        };
        let Ok(rd) = std::fs::read_dir(path) else { return Ok(()) };
        let mut children: Vec<_> = rd.filter_map(|e| e.ok()).collect();
        children.sort_by_key(|e| e.file_name());
        for c in children {
            let p = c.path();
            let Some(n) = p.file_name().and_then(|n| n.to_str()).map(compose_hangul) else { continue };
            add_entry(&p, &n, Some(&child_rel), descs, list)?;
        }
    } else if meta.is_file() {
        descs.push(d.with_attributes(ClipboardFileAttributes::ARCHIVE).with_file_size(meta.len()));
        list.paths.push(path.to_path_buf());
    }
    Ok(())
}

/// 원격이 요청한 크기·내용을 읽는다. Err면 오류 응답을 보낸다.
pub enum Served {
    Size(u64),
    Data(Vec<u8>),
}

pub fn serve(list: &LocalList, req: &FileContentsRequest) -> Result<Served, String> {
    let idx = usize::try_from(req.index).map_err(|_| "bad index")?;
    let path = list.paths.get(idx).ok_or("index out of range")?;
    // 복사한 뒤 바로가기(심볼릭 링크)로 바뀐 경우 링크 대상을 주지 않는다
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        return Err("symlink".into());
    }
    if req.flags.contains(FileContentsFlags::SIZE) {
        return Ok(Served::Size(if meta.is_dir() { 0 } else { meta.len() }));
    }
    if meta.is_dir() {
        return Err("directory has no contents".into());
    }
    let want = req.requested_size.min(MAX_SERVE) as usize;
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(req.position)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; want];
    let mut got = 0;
    while got < want {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    buf.truncate(got);
    Ok(Served::Data(buf))
}

// ─── 원격 → 내 PC 받기 ───────────────────────────────────────────────────────

/// 원격 파일 이름 하나를 받기 폴더 안의 안전한 상대 경로로 바꾼다. 안전하지 않으면 None
fn safe_rel(desc: &FileDescriptor) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    let parts = desc
        .relative_path
        .iter()
        .flat_map(|r| r.split('\\'))
        .chain(std::iter::once(desc.name.as_str()));
    for part in parts {
        let part = part.trim_end_matches([' ', '.']);
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.chars().any(|c| c < ' ' || "/\\:<>\"|?*".contains(c))
            || is_device_name(part)
        {
            return None;
        }
        out.push(part);
    }
    // 한 번 더: 절대 경로나 상위 폴더 이동이 끼면 버린다
    if out.components().all(|c| matches!(c, Component::Normal(_))) {
        Some(out)
    } else {
        None
    }
}

/// Windows 예약 장치 이름 (확장자·끝 공백과 상관없이: "CON.txt", "con ", "COM¹", "CONIN$" 등)
fn is_device_name(part: &str) -> bool {
    if ironrdp_cliprdr::is_windows_device_name(part) {
        return true;
    }
    let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p).is_some_and(|n| {
                matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}")
            })
        })
}

/// 원격에서 복사한 파일 목록 (받기 전)
#[derive(Debug, Clone)]
pub struct RemoteList {
    pub files: Vec<FileDescriptor>,
    pub clip_data_id: Option<u32>,
}

impl RemoteList {
    fn is_dir(d: &FileDescriptor) -> bool {
        d.attributes.is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY))
    }
    /// 화면에 보여 줄 요약: (맨 위 항목 이름들, 전체 크기, 크기를 모르는 파일이 있는지)
    pub fn summary(&self) -> (Vec<String>, u64, bool) {
        let tops = self
            .files
            .iter()
            .filter(|d| d.relative_path.as_deref().is_none_or(str::is_empty))
            .map(|d| d.name.clone())
            .collect();
        let files = self.files.iter().filter(|d| !Self::is_dir(d));
        let total = files.clone().filter_map(|d| d.file_size).fold(0u64, u64::saturating_add);
        let unknown = files.clone().any(|d| d.file_size.is_none());
        (tops, total, unknown)
    }
}

struct Current {
    index: usize,
    path: PathBuf,
    file: File,
    size: Option<u64>,
    offset: u64,
    stream_id: u32,
}

/// 진행 중인 받기 하나
pub struct Download {
    /// 받는 동안 쓰는 폴더
    dir: PathBuf,
    /// 다 받으면 옮길 곳 (다운로드 폴더)
    out: PathBuf,
    /// 받기 안내에 쓰던 목록을 그대로 함께 쓴다 (복제하지 않음)
    list: Arc<RemoteList>,
    queue: std::collections::VecDeque<usize>,
    cur: Option<Current>,
    tops: Vec<PathBuf>,
    /// 받지 못한 항목 이름 (내 PC에서 쓸 수 없는 이름)
    missed: Vec<String>,
    pub done: u64,
    pub total: u64,
    pub files_done: usize,
    pub files_total: usize,
    /// 이미 쓴 경로 (대소문자 무시) — 같은 이름이 두 번 오면 덮어쓰지 않고 이름을 바꾼다
    used: HashSet<String>,
}

/// 응답을 처리한 결과
pub enum Step {
    /// 이 요청을 보낸다
    Request(FileContentsRequest),
    /// 다 받음 → finish를 부른다
    Finished,
}

/// n번째로 써 볼 이름: 1이면 그대로, 2부터 "이름 (2).확장자". 폴더는 이름에 점이 있어도 "이름 (2)"
fn numbered(path: &Path, n: u32, is_dir: bool) -> std::ffi::OsString {
    let name = path.file_name().unwrap_or_default().to_os_string();
    if n < 2 {
        return name;
    }
    match (path.file_stem(), path.extension()) {
        (Some(stem), Some(ext)) if !is_dir => format!("{} ({n}).{}", stem.to_string_lossy(), ext.to_string_lossy()).into(),
        _ => format!("{} ({n})", name.to_string_lossy()).into(),
    }
}

/// 받은 항목 하나를 out 폴더로 옮긴다. 같은 이름이 있으면 덮어쓰지 않고 다음 이름을 쓴다
fn place(from: &Path, out: &Path) -> std::io::Result<PathBuf> {
    let is_dir = from.is_dir();
    for n in 1..=9999 {
        let to = out.join(numbered(from, n, is_dir));
        // 빈 파일·폴더로 이름부터 차지한다. 있는지만 보고 옮기면 그 사이에 생긴 사용자의 파일을 덮어쓸 수 있다
        let taken = if is_dir {
            std::fs::create_dir(&to)
        } else {
            File::options().write(true).create_new(true).open(&to).map(drop)
        };
        match taken {
            Ok(()) => {}
            // Windows는 같은 이름의 폴더가 있는 곳에 파일을 만들면 AlreadyExists가 아니라 권한 오류를 준다
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists || to.symlink_metadata().is_ok() => continue,
            Err(e) => return Err(e),
        }
        if let Err(e) = move_over(from, &to) {
            // 방금 직접 만든 것이라 지워도 된다
            let _ = if is_dir { std::fs::remove_dir_all(&to) } else { std::fs::remove_file(&to) };
            return Err(e);
        }
        return Ok(to);
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// from을 to(방금 만든 빈 파일·폴더) 자리로 옮긴다. 한 번에 옮기지 못하면 안에 든 것을 하나씩 옮기거나 복사한다
/// (Windows는 백신·색인이 폴더 안의 파일을 하나라도 열고 있으면 폴더를 옮기지 못함)
fn move_over(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    if !from.is_dir() {
        return std::fs::copy(from, to).map(drop);
    }
    for entry in std::fs::read_dir(from)? {
        let (path, dest) = entry.map(|e| (e.path(), to.join(e.file_name())))?;
        if path.is_dir() {
            std::fs::create_dir(&dest)?;
        }
        move_over(&path, &dest)?;
    }
    Ok(())
}

/// 받던 폴더를 지운다. 다른 탭도 받고 있지 않으면 그 부모(.SeonTerm-receiving)까지 지워 다운로드 폴더에 흔적을 남기지 않는다
fn discard(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
    // 잠금 안에서 지운다: 다른 탭이 이 안에 새 폴더를 만드는 사이에 부모가 없어지지 않게 (비어 있지 않으면 지워지지 않음)
    let mut active = lock(&ACTIVE);
    active.retain(|p| p != dir);
    if let Some(root) = dir.parent() {
        let _ = std::fs::remove_dir(root);
    }
}

/// 앱을 끌 때: 받다 만 것을 지운다
pub fn discard_all() {
    QUITTING.store(true, Ordering::Relaxed);
    let dirs = lock(&ACTIVE).clone();
    for dir in dirs {
        // 받던 스레드가 마지막 파일을 만들고 있으면 한 번에 지워지지 않는다
        for _ in 0..10 {
            discard(&dir);
            if !dir.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// 비정상 종료로 남은 받기 폴더(하루가 지난 것)와 예전 버전이 쓰던 임시 폴더를 지운다
fn sweep(root: &Path, now: u128) {
    const DAY: u128 = 24 * 60 * 60 * 1000;
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join("SeonTerm-clipboard"));
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for path in rd.flatten().map(|e| e.path()) {
        // 폴더 이름이 받기 시작한 시각이다. 다른 SeonTerm 창이 받는 중일 수 있어 오래된 것만 지운다
        let started = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.parse::<u128>().ok());
        if started.is_some_and(|t| t + DAY < now) && !lock(&ACTIVE).contains(&path) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

impl Download {
    /// 다운로드 폴더 안에 받는 동안 쓸 새 폴더를 만들고, 폴더 항목을 먼저 만든다
    pub fn start(list: Arc<RemoteList>, stamp: u128) -> Result<Self, String> {
        if list.files.iter().any(|d| d.file_size.is_some_and(|n| n > MAX_FILE)) {
            return Err("RDP_CLIP_TOO_LARGE".into());
        }
        let out = download_dir().ok_or("RDP_CLIP_NO_FOLDER|No Downloads folder")?;
        let no_folder = |e: std::io::Error| format!("RDP_CLIP_NO_FOLDER|{e}");
        let root = out.join(RECEIVING);
        // 같은 밀리초에 다른 탭이 시작해도 겹치지 않는 새 폴더
        // 폴더 만들기와 "받는 중" 등록을 한 잠금 안에서 해서, 다른 탭의 정리가 새 폴더를 지우지 못하게 한다
        let mut n = stamp;
        let dir = {
            let mut active = lock(&ACTIVE);
            std::fs::create_dir_all(&root).map_err(no_folder)?;
            let dir = loop {
                let d = root.join(n.to_string());
                match std::fs::create_dir(&d) {
                    Ok(()) => break d,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                    Err(e) => return Err(no_folder(e)),
                }
            };
            active.push(dir.clone());
            dir
        };
        let mut dl = Self {
            dir: dir.clone(),
            out,
            list: Arc::clone(&list),
            queue: std::collections::VecDeque::new(),
            cur: None,
            tops: Vec::new(),
            missed: Vec::new(),
            done: 0,
            total: 0,
            files_done: 0,
            files_total: 0,
            used: HashSet::new(),
        };
        for (i, d) in list.files.iter().enumerate() {
            let Some(rel) = safe_rel(d) else {
                dl.missed.push(d.name.clone());
                continue;
            };
            if RemoteList::is_dir(d) {
                let path = dir.join(&rel);
                if let Err(e) = std::fs::create_dir_all(&path) {
                    discard(&dir);
                    return Err(e.to_string());
                }
                if rel.components().count() == 1 && !dl.tops.contains(&path) {
                    dl.tops.push(path);
                }
            } else {
                dl.queue.push_back(i);
                dl.total = dl.total.saturating_add(d.file_size.unwrap_or(0));
                dl.files_total += 1;
            }
        }
        if dl.tops.is_empty() && dl.queue.is_empty() {
            discard(&dir);
            return Err("RDP_CLIP_NOTHING".into());
        }
        // 지우는 데 오래 걸릴 수 있어 따로 돈다
        std::thread::spawn(move || sweep(&root, stamp));
        Ok(dl)
    }

    fn request(&mut self, flags: FileContentsFlags, position: u64, size: u32) -> FileContentsRequest {
        let cur = self.cur.as_mut().expect("current file");
        cur.stream_id = STREAM_SEQ.fetch_add(1, Ordering::Relaxed).max(1);
        FileContentsRequest {
            stream_id: cur.stream_id,
            index: i32::try_from(cur.index).unwrap_or(i32::MAX),
            flags,
            position,
            requested_size: size,
            data_id: self.list.clip_data_id,
        }
    }

    /// 다음에 보낼 요청 (지금 파일을 이어 받거나, 다음 파일을 시작)
    pub fn next(&mut self) -> Result<Step, String> {
        loop {
            if let Some(cur) = &self.cur {
                match cur.size {
                    None => return Ok(Step::Request(self.request(FileContentsFlags::SIZE, 0, 8))),
                    Some(size) if cur.offset < size => {
                        let want = (size - cur.offset).min(u64::from(CHUNK)) as u32;
                        let off = cur.offset;
                        return Ok(Step::Request(self.request(FileContentsFlags::RANGE, off, want)));
                    }
                    Some(_) => {
                        // 이 파일은 끝 (fsync는 하지 않는다: macOS에서 아주 느림)
                        drop(self.cur.take());
                        self.files_done += 1;
                    }
                }
            }
            let Some(index) = self.queue.pop_front() else {
                return Ok(Step::Finished);
            };
            if QUITTING.load(Ordering::Relaxed) {
                return Err("quitting".into());
            }
            let d = &self.list.files[index];
            let size = d.file_size;
            let Some(rel) = safe_rel(d) else { continue };
            let path = self.unique(self.dir.join(&rel));
            if let Some(parent) = path.parent().filter(|p| *p != self.dir) {
                // 폴더는 목록에 없고 그 안의 파일만 온 경우: 여기서 만드는 폴더도 맨 위 항목으로 적어 둬야 옮겨진다
                let top = self.dir.join(rel.iter().next().unwrap_or_default());
                if !top.exists() {
                    self.tops.push(top);
                }
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            // 새 파일로만 만든다 (이미 있는 파일이나 링크를 따라가 덮어쓰지 않게)
            let file = File::options().write(true).create_new(true).open(&path).map_err(|e| e.to_string())?;
            if path.parent() == Some(self.dir.as_path()) {
                self.tops.push(path.clone());
            }
            self.cur = Some(Current { index, path, file, size, offset: 0, stream_id: 0 });
        }
    }

    /// 같은 이름(대소문자 무시)이 이미 있으면 "이름 (2).확장자"처럼 바꾼다
    fn unique(&mut self, path: PathBuf) -> PathBuf {
        let key = |p: &Path| p.to_string_lossy().to_lowercase();
        let mut candidate = path.clone();
        let mut n = 2;
        while self.used.contains(&key(&candidate)) || candidate.exists() {
            candidate = path.with_file_name(numbered(&path, n, false));
            n += 1;
        }
        self.used.insert(key(&candidate));
        candidate
    }

    /// 잠금을 지원하지 않는 서버(xrdp 등)는 파일을 목록의 번호로만 찾는다. 받는 중에 원격이 다른 것을 복사하면
    /// 새 목록의 파일 내용을 주어 두 파일이 섞이므로 멈춰야 한다. 멈춰야 하면 받던 파일의 이름을 돌려준다
    pub fn replaced_by(&self, new: &RemoteList) -> Option<String> {
        // 날짜는 보지 않는다: xrdp는 목록을 새로 보낼 때마다 지금 시각을 적는다
        let same = |(a, b): (&FileDescriptor, &FileDescriptor)| {
            a.name == b.name && a.relative_path == b.relative_path && a.file_size == b.file_size
        };
        let old = &self.list;
        if old.clip_data_id.is_some() || (old.files.len() == new.files.len() && old.files.iter().zip(&new.files).all(same)) {
            return None;
        }
        self.cur.as_ref().map(|c| old.files[c.index].name.clone())
    }

    /// 다 받았다(Step::Finished 뒤에 부른다): 맨 위 항목들을 다운로드 폴더로 옮긴다.
    /// 옮긴 경로와 저장하지 못한 항목의 이름을 돌려준다. 하나를 옮기지 못해도(백신이 지움 등) 나머지는 옮긴다
    pub fn finish(mut self) -> Result<(Vec<PathBuf>, Vec<String>), String> {
        let name = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let tops = std::mem::take(&mut self.tops);
        let mut missed = std::mem::take(&mut self.missed);
        // 이미 사라진 것은 옮기기 전에 적는다. 대소문자만 다른 두 폴더는 디스크에서 하나라, 옮기는 도중에 없어지는 것은 정상이다
        missed.extend(tops.iter().filter(|p| !p.exists()).map(name));
        let mut placed = Vec::with_capacity(tops.len());
        let mut failed = None;
        for p in tops.iter().filter(|p| p.exists()) {
            match place(p, &self.out) {
                Ok(to) => placed.push(to),
                Err(e) => {
                    missed.push(name(p));
                    failed = Some(e);
                }
            }
        }
        self.abort(); // 남은 것은 빈 폴더와 옮기지 못한 것뿐이다
        match failed {
            Some(e) if placed.is_empty() => Err(format!("RDP_CLIP_NO_FOLDER|{e}")),
            _ => {
                *lock(&LAST) = placed.clone();
                Ok((placed, missed))
            }
        }
    }

    /// 원격 응답 하나를 처리한다. 지금 기다리는 요청의 응답이 아니면 None
    pub fn on_response(&mut self, stream_id: u32, data: Option<&[u8]>) -> Option<Result<Step, String>> {
        let cur = self.cur.as_mut()?;
        if cur.stream_id != stream_id {
            return None;
        }
        let Some(data) = data else {
            return Some(Err(format!("RDP_CLIP_REMOTE_FAILED|{}", cur.path.file_name()?.to_string_lossy())));
        };
        match cur.size {
            None => {
                let Some(bytes) = data.get(..8).and_then(|b| <[u8; 8]>::try_from(b).ok()) else {
                    return Some(Err("RDP_CLIP_BAD_SIZE".into()));
                };
                let size = u64::from_le_bytes(bytes);
                if size > MAX_FILE {
                    return Some(Err("RDP_CLIP_TOO_LARGE".into()));
                }
                cur.size = Some(size);
                self.total = self.total.saturating_add(size);
            }
            Some(size) => {
                let left = size - cur.offset;
                let take = &data[..data.len().min(usize::try_from(left).unwrap_or(usize::MAX))];
                if take.is_empty() {
                    return Some(Err(format!("RDP_CLIP_REMOTE_FAILED|{}", cur.path.file_name()?.to_string_lossy())));
                }
                if let Err(e) = cur.file.write_all(take) {
                    return Some(Err(e.to_string()));
                }
                cur.offset += take.len() as u64;
                self.done += take.len() as u64;
            }
        }
        Some(self.next())
    }

    /// 취소·실패: 받던 폴더를 지운다.
    /// 많이 받은 뒤라면 지우는 데 오래 걸릴 수 있어 따로 돈다 (RDP 화면이 멈추지 않게).
    /// 쓰던 파일은 먼저 닫는다 (Windows는 열린 파일을 지우지 못함)
    pub fn abort(self) {
        let dir = self.dir.clone();
        drop(self);
        std::thread::spawn(move || discard(&dir));
    }
}

/// 잠긴(lock) 목록 스냅샷: 원격이 붙여넣는 도중 내 PC 클립보드가 바뀌어도 그때 목록으로 답한다
#[derive(Debug, Default)]
pub struct LocalLists {
    pub current: Arc<LocalList>,
    pub locked: HashMap<u32, Arc<LocalList>>,
}

impl LocalLists {
    pub fn for_request(&self, data_id: Option<u32>) -> &LocalList {
        data_id.and_then(|id| self.locked.get(&id)).unwrap_or(&self.current).as_ref()
    }
}
