//! 로컬 터미널로 띄울 수 있는 셸 목록 (실제로 있는 것만)
//!
//! 목록에서 고른 셸이 나중에 사라졌으면 화면 쪽이 `system::default_shell`(기존 기본 셸)로 대신 연다.

use serde::Serialize;

#[derive(Serialize, Clone, Debug)]
pub struct ShellInfo {
    /// 설정·탭 복원에 저장하는 값 (예: "pwsh", "wsl:Ubuntu", "default", "/bin/bash")
    pub id: String,
    /// 메뉴와 탭 제목에 보이는 이름
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
}

/// `list_shells` 결과. WSL 조회가 시간 안에 끝나지 않아 목록이 덜 찼으면 `incomplete`가 true (화면이 나중에 다시 묻는다)
#[derive(Serialize, Clone, Debug)]
pub struct ShellList {
    pub shells: Vec<ShellInfo>,
    pub incomplete: bool,
}

/// 이 PC에 있는 로컬 셸 목록. Windows에서는 WSL 배포판 조회가 몇 초 걸릴 수 있어 작업 스레드에서 실행한다
#[tauri::command]
pub async fn list_shells() -> ShellList {
    tauri::async_runtime::spawn_blocking(detect)
        .await
        .unwrap_or(ShellList { shells: Vec::new(), incomplete: true })
}

/// 저장된 셸 id 하나를 실행 정보로 바꾼다. 없으면 None (화면이 OS 기본 셸로 대신 연다).
/// 전체 목록을 기다리지 않으므로 WSL이 아닌 셸은 WSL 조회 없이 바로 열린다.
#[tauri::command]
pub async fn resolve_shell(id: String) -> Option<ShellInfo> {
    tauri::async_runtime::spawn_blocking(move || resolve(&id)).await.ok().flatten()
}

#[cfg(not(windows))]
fn resolve(id: &str) -> Option<ShellInfo> {
    detect().shells.into_iter().find(|s| s.id == id)
}

#[cfg(windows)]
fn resolve(id: &str) -> Option<ShellInfo> {
    let Some(distro) = id.strip_prefix("wsl:") else {
        return detect_fast().into_iter().find(|s| s.id == id);
    };
    let system_root = windows_system_root();
    // 사용자가 직접 고른 WSL 셸이므로 서비스가 늦게 떠도 목록보다 오래 기다린다
    match wsl_distros(&system_root, std::time::Duration::from_secs(10)) {
        Some(list) => list.iter().any(|d| d == distro).then(|| wsl_entry(distro.to_string())),
        // 그래도 응답이 없으면 배포판이 있는지 모르므로 id대로 바로 연다 (없으면 wsl.exe가 오류를 보여 준다)
        None if system_root.join(r"System32\wsl.exe").is_file() => Some(wsl_entry(distro.to_string())),
        None => None,
    }
}

#[cfg(windows)]
fn windows_system_root() -> std::path::PathBuf {
    std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
}

#[cfg(windows)]
fn wsl_entry(distro: String) -> ShellInfo {
    ShellInfo {
        id: format!("wsl:{}", distro),
        name: format!("{} (WSL)", distro),
        command: "wsl.exe".to_string(),
        args: vec!["-d".to_string(), distro, "--cd".to_string(), "~".to_string()],
    }
}

#[cfg(windows)]
fn detect() -> ShellList {
    let mut shells = detect_fast();
    // 첫 실행 때 WSL 서비스가 늦게 뜨면 오래 걸릴 수 있다. 3초 안에 답이 없으면 WSL 항목만 빼고 덜 찬 목록으로 알린다
    let distros = wsl_distros(&windows_system_root(), std::time::Duration::from_secs(3));
    let incomplete = distros.is_none();
    shells.extend(distros.unwrap_or_default().into_iter().map(wsl_entry));
    ShellList { shells, incomplete }
}

/// WSL을 뺀 셸 목록 (파일 확인만 하므로 빠르다)
#[cfg(windows)]
fn detect_fast() -> Vec<ShellInfo> {
    use std::path::PathBuf;

    let env_path = |key: &str| std::env::var_os(key).map(PathBuf::from);
    let system_root = windows_system_root();
    let program_files = env_path("ProgramFiles").unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    let mut list = Vec::new();
    let mut push = |id: &str, name: &str, command: PathBuf, args: &[&str]| {
        list.push(ShellInfo {
            id: id.to_string(),
            name: name.to_string(),
            command: command.to_string_lossy().to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
        });
    };
    let in_path = |file: &str| {
        std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|p| p.join(file)).find(|p| p.is_file()))
    };

    // PowerShell 7: PATH에서 먼저 찾고, 없으면 기본 설치 위치
    let pwsh = in_path("pwsh.exe").or_else(|| Some(program_files.join(r"PowerShell\7\pwsh.exe")).filter(|p| p.is_file()));
    if let Some(p) = pwsh {
        push("pwsh", "PowerShell 7", p, &["-NoLogo"]);
    }

    let powershell = system_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if powershell.is_file() {
        push("powershell", "Windows PowerShell", powershell, &["-NoLogo"]);
    }

    let cmd = env_path("ComSpec")
        .filter(|p| p.is_file())
        .unwrap_or_else(|| system_root.join(r"System32\cmd.exe"));
    if cmd.is_file() {
        push("cmd", "Command Prompt", cmd, &[]);
    }

    // Git Bash: 전체 사용자 설치 → 현재 사용자만 설치(%LOCALAPPDATA%\Programs\Git) → PATH의 git.exe 옆 bin\bash.exe(scoop 등).
    // PATH에서 bash.exe를 바로 찾지 않는다: System32\bash.exe는 WSL 실행기다.
    let git_bash = [Some(program_files.join("Git")), env_path("LOCALAPPDATA").map(|p| p.join(r"Programs\Git"))]
        .into_iter()
        .flatten()
        .map(|git| git.join(r"bin\bash.exe"))
        .chain(in_path("git.exe").and_then(|git| Some(git.parent()?.parent()?.join(r"bin\bash.exe"))))
        .find(|p| p.is_file());
    if let Some(p) = git_bash {
        push("gitbash", "Git Bash", p, &["--login", "-i"]);
    }
    list
}

/// `wsl.exe -l -q`로 설치된 배포판 이름을 읽는다. WSL이 없거나 실패하면 빈 목록, 시간 안에 답이 없으면 None
#[cfg(windows)]
fn wsl_distros(system_root: &std::path::Path, timeout: std::time::Duration) -> Option<Vec<String>> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // 있는지 확인한 그 파일을 전체 경로로 실행한다 (이름만 주면 PATH·현재 폴더의 다른 wsl.exe가 실행될 수 있음)
    let wsl = system_root.join(r"System32\wsl.exe");
    if !wsl.is_file() {
        return Some(Vec::new());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let out = Command::new(&wsl)
            .args(["-l", "-q"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let _ = tx.send(out);
    });
    let out = match rx.recv_timeout(timeout) {
        Ok(Ok(out)) => out,
        Ok(Err(_)) => return Some(Vec::new()),
        Err(_) => return None,
    };
    // 배포판이 없으면 안내 문구를 내고 실패 코드로 끝난다
    if !out.status.success() {
        return Some(Vec::new());
    }
    Some(
        decode_wsl_output(&out.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            // Docker Desktop의 내부용 배포판은 셸로 쓸 수 없다
            .filter(|l| !l.is_empty() && !l.starts_with("docker-desktop"))
            .collect(),
    )
}

/// wsl.exe 출력은 보통 UTF-16LE(앞에 BOM이 붙기도 함)이고, WSL_UTF8=1이면 UTF-8이다
#[cfg(windows)]
fn decode_wsl_output(bytes: &[u8]) -> String {
    let utf16 = bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count() * 2 >= bytes.len() / 2;
    let text = if utf16 {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).to_string()
    };
    text.replace(['\u{feff}', '\0'], "")
}

/// 로그인 셸 옵션(-l)을 받는 셸만 -l을 붙인다 (`system::default_shell`도 같은 규칙을 쓴다)
#[cfg(not(windows))]
pub(crate) fn login_args(name: &str) -> Vec<String> {
    match name {
        "sh" | "bash" | "zsh" | "ksh" | "mksh" | "dash" | "fish" | "tcsh" | "csh" | "nu" | "pwsh" | "xonsh" => vec!["-l".to_string()],
        _ => Vec::new(),
    }
}

#[cfg(not(windows))]
fn detect() -> ShellList {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    let mut list: Vec<ShellInfo> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let file_name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();

    // 1) 사용자의 로그인 셸($SHELL) — 기존 기본 셸과 같은 것
    if let Ok(shell) = std::env::var("SHELL") {
        let path = PathBuf::from(&shell);
        if path.is_file() {
            seen.insert(std::fs::canonicalize(&path).unwrap_or(path.clone()));
            let name = file_name(&path);
            list.push(ShellInfo { id: "default".to_string(), args: login_args(&name), name, command: shell });
        }
    }

    // 2) /etc/shells에 등록된 셸 중 실제로 있는 것 (Homebrew로 설치한 셸 포함)
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    for line in listed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let path = PathBuf::from(line);
        let name = file_name(&path);
        // 로그인을 막는 용도이거나 셸이 아닌 항목은 뺀다
        if matches!(name.as_str(), "nologin" | "false" | "git-shell" | "tmux" | "screen") || !path.is_file() {
            continue;
        }
        if !seen.insert(std::fs::canonicalize(&path).unwrap_or(path.clone())) {
            continue;
        }
        // 이름이 같은 셸이 이미 있으면(예: /bin/zsh와 Homebrew zsh) 폴더를 붙여 구분한다
        let label = if list.iter().any(|s| s.name == name) {
            format!("{} ({})", name, path.parent().map(|p| p.display().to_string()).unwrap_or_default())
        } else {
            name.clone()
        };
        list.push(ShellInfo { id: line.to_string(), name: label, command: line.to_string(), args: login_args(&name) });
    }
    ShellList { shells: list, incomplete: false }
}
