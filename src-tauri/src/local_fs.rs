//! SFTP 탭 왼쪽 "내 PC" 칸에서 쓰는 로컬 파일 목록·폴더 작업
//!
//! - 경로 조립(PathBuf::join)은 모두 여기서 하고 전체 경로를 돌려준다 → 화면 코드는 로컬 경로를 직접 붙이지 않는다
//! - Windows(역슬래시·드라이브 문자)와 macOS/Linux 경로를 모두 받는다
//! - 느린 드라이브(네트워크 폴더 등)에서도 화면이 멈추지 않게 파일 작업은 별도 스레드에서 한다
//! - 삭제는 휴지통 없이 바로 지워져 위험하므로 일부러 만들지 않았다

use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct LocalEntry {
    pub name: String,
    /// 전체 경로 (이 PC 형식 그대로)
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// "YYYY-MM-DD HH:MM" (이 PC 시간대, SFTP 목록과 같은 형식)
    pub modified: String,
    /// 숨김 파일 (점으로 시작하거나 Windows 숨김 속성)
    pub hidden: bool,
}

/// 파일 작업을 별도 스레드에서 실행
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| format!("Internal error: {}", e))?
}

/// 입력한 경로를 정리한다. Windows에서 "C:"만 쓰면 그 드라이브의 루트("C:\")로 본다.
/// 상대 경로는 어디를 가리킬지 알 수 없으므로 받지 않는다.
fn normalize(path: &str) -> Result<PathBuf, String> {
    let p = path.trim();
    if p.is_empty() {
        return Err("Empty path".into());
    }
    #[cfg(windows)]
    let owned = if p.len() == 2 && p.ends_with(':') { format!("{}\\", p) } else { p.to_string() };
    #[cfg(not(windows))]
    let owned = p.to_string();
    let pb = PathBuf::from(owned);
    if !pb.is_absolute() {
        return Err(format!("Not an absolute path: {}", p));
    }
    Ok(pb)
}

/// 새 이름이 경로 조각 하나인지 확인 (폴더 구분자나 ".." 금지)
fn check_name(name: &str) -> Result<&str, String> {
    let n = name.trim();
    let bad = n.is_empty() || n == "." || n == ".." || n.contains(['/', '\0']) || (cfg!(windows) && n.contains(['\\', ':']));
    if bad {
        Err(format!("Invalid name: {:?}", name))
    } else {
        Ok(n)
    }
}

fn format_time(t: std::time::SystemTime) -> String {
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => {
            let (y, m, day, h, min, _) = crate::ssh_logger::local_parts(d.as_secs() as i64);
            format!("{:04}-{:02}-{:02} {:02}:{:02}", y, m, day, h, min)
        }
        Err(_) => String::new(),
    }
}

#[cfg(windows)]
fn hidden_attr(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x2 != 0 // FILE_ATTRIBUTE_HIDDEN
}

#[cfg(not(windows))]
fn hidden_attr(_meta: &std::fs::Metadata) -> bool {
    false
}

/// 두 경로가 디스크의 같은 파일인지 (이름의 대소문자만 다른 경우 판단용)
#[cfg(unix)]
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a.symlink_metadata(), b.symlink_metadata()) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// Windows(NTFS)는 기본적으로 대소문자를 구분하지 않는다
#[cfg(not(unix))]
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// 시작 폴더: 사용자 홈 폴더
#[tauri::command]
pub fn local_home() -> Result<String, String> {
    dirs::home_dir().map(|p| p.to_string_lossy().to_string()).ok_or_else(|| "No home folder".to_string())
}

/// 폴더 안 목록. 정보를 읽을 수 없는 항목은 목록 전체를 실패시키지 않고 건너뛴다.
#[tauri::command]
pub async fn local_list_dir(path: String) -> Result<Vec<LocalEntry>, String> {
    let dir = normalize(&path)?;
    blocking(move || {
        let rd = std::fs::read_dir(&dir).map_err(|e| format!("Failed to list {}: {}", dir.display(), e))?;
        let mut out = Vec::new();
        for e in rd.flatten() {
            let full = e.path();
            // 링크 정보 (숨김 속성은 링크 자신의 것)
            let Ok(own) = e.metadata() else { continue };
            // 링크는 대상까지 따라가서 폴더인지 정한다. 대상이 없는 링크는 링크 자체를 파일로 보여 준다
            let meta = std::fs::metadata(&full).unwrap_or_else(|_| own.clone());
            let name = e.file_name().to_string_lossy().to_string();
            out.push(LocalEntry {
                hidden: name.starts_with('.') || hidden_attr(&own),
                is_dir: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.len() },
                modified: meta.modified().map(format_time).unwrap_or_default(),
                path: full.to_string_lossy().to_string(),
                name,
            });
        }
        // 폴더 먼저, 그다음 이름(대소문자 무시). 소문자 이름은 항목마다 한 번만 만든다
        out.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
        Ok(out)
    })
    .await
}

/// 상위 폴더 (드라이브·파일 시스템의 루트면 None)
#[tauri::command]
pub fn local_parent(path: String) -> Option<String> {
    let p = normalize(&path).ok()?;
    p.parent().filter(|x| !x.as_os_str().is_empty()).map(|x| x.to_string_lossy().to_string())
}

/// 고를 수 있는 루트: Windows는 있는 드라이브("C:\" 등), 그 외는 "/"
#[tauri::command]
pub async fn local_roots() -> Result<Vec<String>, String> {
    blocking(|| {
        #[cfg(windows)]
        {
            Ok((b'A'..=b'Z')
                .map(|c| format!("{}:\\", c as char))
                .filter(|r| Path::new(r).exists())
                .collect())
        }
        #[cfg(not(windows))]
        {
            Ok(vec!["/".to_string()])
        }
    })
    .await
}

/// 새 폴더 (dir 아래에 name). 만든 폴더의 전체 경로를 돌려준다
#[tauri::command]
pub async fn local_mkdir(dir: String, name: String) -> Result<String, String> {
    let target = normalize(&dir)?.join(check_name(&name)?);
    blocking(move || {
        if target.exists() {
            return Err(format!("Already exists: {}", target.display()));
        }
        std::fs::create_dir(&target).map_err(|e| format!("Failed to create folder {}: {}", target.display(), e))?;
        Ok(target.to_string_lossy().to_string())
    })
    .await
}

/// 이름 바꾸기 (같은 폴더 안에서). 같은 이름이 이미 있으면 덮어쓰지 않고 실패한다
#[tauri::command]
pub async fn local_rename(path: String, new_name: String) -> Result<String, String> {
    let old = normalize(&path)?;
    let name = check_name(&new_name)?.to_string();
    let parent: PathBuf = old.parent().map(Path::to_path_buf).ok_or("Cannot rename a root folder")?;
    let target = parent.join(name);
    blocking(move || {
        // 대소문자만 바꾸는 경우(대소문자를 구분하지 않는 디스크에서는 같은 파일로 보임)는 허용
        if target.symlink_metadata().is_ok() && !same_file(&old, &target) {
            return Err(format!("Already exists: {}", target.display()));
        }
        std::fs::rename(&old, &target).map_err(|e| format!("Failed to rename {}: {}", old.display(), e))?;
        Ok(target.to_string_lossy().to_string())
    })
    .await
}
