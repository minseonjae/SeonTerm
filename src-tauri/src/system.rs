//! OS별 차이를 흡수하는 작은 명령들 (로컬 셸 선택, 폴더 열기)

use serde::Serialize;
use tauri::Manager;
use tauri_plugin_opener::OpenerExt;

#[derive(Serialize)]
pub struct ShellInfo {
    pub command: String,
    pub args: Vec<String>,
    pub name: String,
}

/// 현재 OS에서 로컬 터미널로 띄울 기본 셸
#[tauri::command]
pub fn default_shell() -> ShellInfo {
    #[cfg(target_os = "windows")]
    {
        // PowerShell 7(pwsh)이 있으면 우선, 없으면 Windows PowerShell
        let has_pwsh = std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).any(|p| p.join("pwsh.exe").is_file()))
            .unwrap_or(false);
        let command = if has_pwsh { "pwsh.exe" } else { "powershell.exe" };
        ShellInfo {
            command: command.to_string(),
            args: vec!["-NoLogo".to_string()],
            name: "PowerShell".to_string(),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let fallback = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" };
        let command = std::env::var("SHELL").unwrap_or_else(|_| fallback.to_string());
        let name = std::path::Path::new(&command)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "shell".to_string());
        ShellInfo {
            command,
            // 로그인 셸 옵션(-l)은 받는 셸에만 붙인다 (셸 목록과 같은 규칙)
            args: crate::shells::login_args(&name),
            name,
        }
    }
}

/// 클립보드 텍스트 읽기 (웹뷰의 navigator.clipboard는 매번 권한을 물어서 Rust에서 직접 읽는다)
#[tauri::command]
pub fn clipboard_read() -> Result<String, String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .or_else(|e| match e {
            // 클립보드가 비었거나 텍스트가 아니면 빈 문자열
            arboard::Error::ContentNotAvailable => Ok(String::new()),
            other => Err(other),
        })
        .map_err(|e| format!("Clipboard read failed: {}", e))
}

/// 클립보드 일련번호: 무엇이든 새로 복사할 때마다 바뀐다.
/// 받은 파일을 고친 뒤 다시 복사하면 경로가 같아서, 새로 복사한 것인지는 이 값으로만 알 수 있다
pub fn clipboard_serial() -> i64 {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_void};
        #[link(name = "AppKit", kind = "framework")]
        extern "C" {}
        #[link(name = "objc")]
        extern "C" {
            fn objc_getClass(name: *const c_char) -> *mut c_void;
            fn sel_registerName(name: *const c_char) -> *mut c_void;
            fn objc_msgSend();
        }
        // SAFETY: [[NSPasteboard generalPasteboard] changeCount]. 둘 다 인자가 없고, 앞은 객체, 뒤는 NSInteger를 돌려준다
        unsafe {
            let send = objc_msgSend as unsafe extern "C" fn();
            let get: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = std::mem::transmute(send);
            let count: unsafe extern "C" fn(*mut c_void, *mut c_void) -> isize = std::mem::transmute(send);
            let board = get(objc_getClass(c"NSPasteboard".as_ptr()), sel_registerName(c"generalPasteboard".as_ptr()));
            count(board, sel_registerName(c"changeCount".as_ptr())) as i64
        }
    }
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetClipboardSequenceNumber() -> u32;
        }
        // SAFETY: 인자 없이 번호만 돌려준다
        i64::from(unsafe { GetClipboardSequenceNumber() })
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    0
}

/// 클립보드의 파일·폴더 (Finder·탐색기에서 복사한 것)
#[derive(Serialize)]
pub struct ClipFiles {
    serial: i64,
    /// 파일이 아니면 빈 목록
    files: Vec<String>,
}

#[tauri::command]
pub fn clipboard_files() -> ClipFiles {
    let serial = clipboard_serial();
    let files = arboard::Clipboard::new()
        .and_then(|mut c| c.get().file_list())
        .map(|v| v.into_iter().map(|p| p.to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    ClipFiles { serial, files }
}

/// RDP 원격에서 받은 항목을 고른 채로 다운로드 폴더를 연다. 그사이 옮기거나 지웠으면 폴더만 연다 (경로는 프런트에서 받지 않음)
#[tauri::command]
pub fn open_rdp_clip_folder(app: tauri::AppHandle) -> Result<(), String> {
    let files = crate::rdp_clipfile::last_received();
    if !files.is_empty() && app.opener().reveal_items_in_dir(files.iter().take(100)).is_ok() {
        return Ok(());
    }
    let dir = crate::rdp_clipfile::download_dir().ok_or("No Downloads folder")?;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// 클립보드에 텍스트 쓰기
#[tauri::command]
pub fn clipboard_write(text: String) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text))
        .map_err(|e| format!("Clipboard write failed: {}", e))
}

/// 오픈소스 라이선스 고지 파일(THIRD_PARTY_NOTICES.txt)을 기본 텍스트 편집기로 연다
#[tauri::command]
pub fn open_notices(app: tauri::AppHandle) -> Result<(), String> {
    let installed = app
        .path()
        .resource_dir()
        .map(|d| d.join("THIRD_PARTY_NOTICES.txt"))
        .ok()
        .filter(|p| p.is_file());
    // 개발 실행 중에는 프로젝트 폴더의 파일을 쓴다 (배포한 앱에는 만든 PC의 폴더 이름이 들어가지 않게 뺀다)
    #[cfg(debug_assertions)]
    let installed = installed
        .or_else(|| Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../THIRD_PARTY_NOTICES.txt")).filter(|p| p.is_file()));
    // 설치하지 않고 쓰는 Windows 실행 파일(portable)에는 고지 파일이 따로 없다 → 안에 넣어 둔 것을 임시 폴더에 꺼내 연다
    #[cfg(all(windows, not(debug_assertions)))]
    let installed = installed.or_else(|| {
        let p = std::env::temp_dir().join("SeonTerm-THIRD_PARTY_NOTICES.txt");
        std::fs::write(&p, include_bytes!("../../THIRD_PARTY_NOTICES.txt")).ok().map(|_| p)
    });
    let path = installed.ok_or("Notices file not found")?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("Failed to open notices: {}", e))
}

/// 로그 폴더를 OS 파일 탐색기로 연다 (없으면 만든다)
#[tauri::command]
pub async fn open_log_directory(app: tauri::AppHandle, kind: String, dir: Option<String>) -> Result<String, String> {
    let state = app.state::<crate::AppState>();
    let settings = state.session_store.lock().await.get_settings();
    // dir: 설정 창에서 고쳤지만 아직 저장하지 않은 폴더
    let configured = dir.unwrap_or(if kind == "sftp" { settings.sftp_log_directory } else { settings.ssh_log_directory });
    let dir = if configured.trim().is_empty() {
        state.ssh_log_manager.lock().await.get_directory()
    } else {
        configured.trim().to_string()
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {}", dir, e))?;
    app.opener()
        .open_path(&dir, None::<&str>)
        .map_err(|e| format!("Failed to open {}: {}", dir, e))?;
    Ok(dir)
}

/// 터미널에서 누른 링크를 기본 브라우저로 연다 (http·https만)
#[tauri::command]
pub fn open_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!("Not a web link: {}", url));
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| format!("Failed to open link: {}", e))
}

/// SSH 서버 포트에 TCP 연결이 되는지만 확인한다 (ID 입력 화면을 띄우기 전에 사용, 5초 제한)
#[tauri::command]
pub async fn check_tcp(host: String, port: u16, jump: Option<String>) -> Result<(), String> {
    // 점프 호스트를 거치면 첫 점프 서버로 확인한다. ~/.ssh/config에 적은 이름일 수 있다
    let hop = jump.and_then(|j| crate::import::jump_hops(&j)?.into_iter().next());
    let (host, port) = hop.map_or((host, port), |h| (h.host, h.port.unwrap_or(22)));
    let connect = tokio::net::TcpStream::connect((host.as_str(), port));
    match tokio::time::timeout(std::time::Duration::from_secs(5), connect).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("connection timed out (5s)".to_string()),
    }
}
