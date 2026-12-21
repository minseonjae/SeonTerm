//! RDP 클립보드 파일 복사 (CLIPRDR 파일 스트림)
//!
//! - 내 PC → 원격: 내 PC 클립보드의 파일·폴더를 파일 목록(FileGroupDescriptorW)으로 알리고,
//!   원격이 붙여넣으면서 요청하는 크기·내용(FileContentsRequest)을 읽어서 준다.
//! - 원격 → 내 PC: 원격이 복사한 파일 목록을 받아 두었다가, 사용자가 "받기"를 누르면
//!   파일 내용을 조각조각 요청해 임시 폴더에 쓰고, 다 받으면 내 PC 클립보드에 파일로 올린다.
//!
//! 파일 이름·경로는 원격이 보낸 값이므로 믿지 않는다: 받기 폴더 밖으로 나가는 경로는 거른다.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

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
static STREAM_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
/// 지금 받고 있는 폴더들 (다른 RDP 탭이 새로 받기를 시작해도 지우지 않게)
static ACTIVE: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
/// 다 받아 클립보드에 올려 둔 폴더들 (사용자가 아직 붙여넣는 중일 수 있어 정리하지 않음)
static PLACED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// 받은 폴더를 클립보드에 올렸다고 기록한다 (탭마다 하나: 같은 탭의 예전 기록은 바꾼다)
fn mark_placed(old: Option<&Path>, new: &Path) {
    let mut placed = PLACED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = old {
        placed.retain(|p| p != old);
    }
    placed.push(new.to_path_buf());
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
            if (0xAC00..=0xD7A3).contains(&l) && (l - 0xAC00) % 28 == 0 && (0x11A8..=0x11C2).contains(&u) {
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
    pub dir: PathBuf,
    /// 받기 안내에 쓰던 목록을 그대로 함께 쓴다 (복제하지 않음)
    list: Arc<RemoteList>,
    queue: std::collections::VecDeque<usize>,
    cur: Option<Current>,
    tops: Vec<PathBuf>,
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
    /// 다 받음: 클립보드에 올릴 맨 위 항목들
    Finished(Vec<PathBuf>),
}

/// 받기 폴더들의 부모: 임시 폴더/SeonTerm-clipboard
pub fn clip_root() -> PathBuf {
    std::env::temp_dir().join("SeonTerm-clipboard")
}

impl Download {
    /// 새 받기 폴더를 만들고 폴더 항목을 먼저 만든다. 예전에 받은 폴더는 (다른 탭이 받는 중인 것 빼고) 뒤에서 지운다
    pub fn start(list: Arc<RemoteList>, stamp: u128) -> Result<Self, String> {
        if list.files.iter().any(|d| d.file_size.is_some_and(|n| n > MAX_FILE)) {
            return Err("RDP_CLIP_TOO_LARGE".into());
        }
        let root = clip_root();
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        // 같은 밀리초에 다른 탭이 시작해도 겹치지 않는 새 폴더
        // 폴더 만들기와 "받는 중" 등록을 한 잠금 안에서 해서, 다른 탭의 정리가 새 폴더를 지우지 못하게 한다
        let mut n = stamp;
        let dir = {
            let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
            let dir = loop {
                let d = root.join(n.to_string());
                match std::fs::create_dir(&d) {
                    Ok(()) => break d,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                    Err(e) => return Err(e.to_string()),
                }
            };
            active.push(dir.clone());
            dir
        };
        let mut dl = Self {
            dir: dir.clone(),
            list: Arc::clone(&list),
            queue: std::collections::VecDeque::new(),
            cur: None,
            tops: Vec::new(),
            done: 0,
            total: 0,
            files_done: 0,
            files_total: 0,
            used: HashSet::new(),
        };
        for (i, d) in list.files.iter().enumerate() {
            let Some(rel) = safe_rel(d) else { continue };
            if RemoteList::is_dir(d) {
                let path = dir.join(&rel);
                if let Err(e) = std::fs::create_dir_all(&path) {
                    dl.release();
                    let _ = std::fs::remove_dir_all(&dir);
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
            dl.release();
            let _ = std::fs::remove_dir_all(&dir);
            return Err("RDP_CLIP_NOTHING".into());
        }
        // 예전 받기 폴더 정리 (지금 받는 폴더들은 남김). 오래 걸릴 수 있어 따로 돈다
        // 지울지 말지는 폴더마다 잠금 안에서 다시 본다: 받는 중이거나 클립보드에 올려 둔 폴더는 남긴다.
        // 지우기는 잠금 밖에서 한다 (큰 폴더를 지우는 동안 다른 탭의 받기 시작·완료가 막히지 않게).
        // 새 폴더는 늘 새 이름으로 만들어지고 "받는 중 → 올려 둠" 사이에 빈틈이 없으므로,
        // 한 번 둘 다 아닌 것으로 확인된 폴더가 나중에 다시 쓰이는 일은 없다
        std::thread::spawn(move || {
            let Ok(rd) = std::fs::read_dir(clip_root()) else { return };
            for p in rd.flatten().map(|e| e.path()) {
                let stale = {
                    let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                    let placed = PLACED.lock().unwrap_or_else(|e| e.into_inner());
                    !active.contains(&p) && !placed.contains(&p)
                };
                if stale {
                    let _ = std::fs::remove_dir_all(&p);
                }
            }
        });
        Ok(dl)
    }

    fn request(&mut self, flags: FileContentsFlags, position: u64, size: u32) -> FileContentsRequest {
        let cur = self.cur.as_mut().expect("current file");
        cur.stream_id = STREAM_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed).max(1);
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
                        // 이 파일은 끝 (임시 사본이라 fsync는 하지 않는다: macOS에서 아주 느림)
                        drop(self.cur.take());
                        self.files_done += 1;
                    }
                }
            }
            let Some(index) = self.queue.pop_front() else {
                // "받는 중" 표시는 아직 풀지 않는다: 받은 쪽이 finish로 "올려 둠"에 먼저 넣은 뒤에 푼다
                return Ok(Step::Finished(self.tops.clone()));
            };
            let d = &self.list.files[index];
            let size = d.file_size;
            let Some(rel) = safe_rel(d) else { continue };
            let path = self.unique(self.dir.join(&rel));
            if let Some(parent) = path.parent() {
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
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let name = match path.extension() {
                Some(ext) => format!("{stem} ({n}).{}", ext.to_string_lossy()),
                None => format!("{stem} ({n})"),
            };
            candidate = path.with_file_name(name);
            n += 1;
        }
        self.used.insert(key(&candidate));
        candidate
    }

    /// 다 받았다(Step::Finished 뒤에 부른다): "올려 둠"에 먼저 넣고 나서 "받는 중" 표시를 푼다.
    /// 순서가 반대면 그 사이에 다른 탭의 정리가 방금 받은 폴더를 지울 수 있다.
    /// old: 이 탭이 전에 올려 둔 폴더 (기록을 새 폴더로 바꾼다)
    pub fn finish(&self, old: Option<&Path>) {
        mark_placed(old, &self.dir);
        self.release();
    }

    /// 받기가 끝났거나 멈췄다: 다른 탭의 정리 대상에서 다시 빠지지 않게 하던 표시를 푼다
    fn release(&self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|p| p != &self.dir);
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
        self.release();
        let dir = self.dir.clone();
        drop(self);
        std::thread::spawn(move || {
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}

/// 클립보드 파일 목록을 같은 것으로 볼지 (임시 폴더가 /var ↔ /private/var처럼 다르게 보이는 경우 포함)
pub fn same_paths(a: &[PathBuf], b: &[PathBuf]) -> bool {
    let canon = |p: &PathBuf| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| canon(x) == canon(y))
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
