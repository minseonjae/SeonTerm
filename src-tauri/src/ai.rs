//! AI 코딩 도구(Claude Code, Codex)를 프로젝트 폴더에서 켜는 명령을 만든다.
//!
//! 도구를 바로 실행하지 않고 로그인 셸로 감싼다:
//!  - Finder·Dock에서 켠 macOS 앱의 PATH에는 ~/.local/bin이나 Homebrew가 없다 (도구가 띄우는 npx 등도 찾지 못한다)
//!  - 도구가 끝나도 그 폴더의 셸이 남는다. 탭이 바로 닫히면 도구가 왜 끝났는지 읽을 틈이 없다

use crate::system::ShellInfo;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize)]
pub struct AiOptions {
    /// 도구 (화면의 AI_TOOLS와 같은 이름)
    tool: String,
    /// 프로젝트 폴더
    dir: String,
    /// "pick"이면 지난 대화를 골라 이어 하고, 그 밖에는 새 대화
    #[serde(default)]
    start: String,
    /// 원격 제어도 함께 켠다 (휴대폰 등에서 이어 쓰기)
    #[serde(default)]
    remote: bool,
    /// 원격 제어 목록에 보일 이름
    #[serde(default)]
    name: String,
    /// 도구가 설치돼 있지 않을 때 보여 줄 말
    #[serde(default)]
    missing: String,
}

/// 도구마다 실행 파일과 인자가 다르다. 도구를 더할 때는 여기에 한 갈래를 더한다
fn tool_args(o: &AiOptions) -> Option<(&'static str, Vec<String>)> {
    let mut args = Vec::new();
    match o.tool.as_str() {
        "claude" => {
            if o.start == "pick" {
                args.push("--resume".to_string());
            }
            if o.remote {
                // 이름이 '-'로 시작해도 다른 옵션으로 읽히지 않게 '='로 붙인다
                let name = o.name.trim();
                args.push(if name.is_empty() { "--remote-control".to_string() } else { format!("--remote-control={name}") });
            }
            Some(("claude", args))
        }
        // 지난 대화는 이 폴더의 것이 먼저 보인다. 원격 제어는 켤 때 고르는 것이 아니라 Codex 안에서 /rc로 켠다
        "codex" => {
            if o.start == "pick" {
                args.push("resume".to_string());
            }
            Some(("codex", args))
        }
        _ => None,
    }
}

/// AI 도구를 켜는 명령. spawn_pty에 프로젝트 폴더와 함께 넘긴다
#[tauri::command]
pub async fn ai_command(options: AiOptions) -> Result<ShellInfo, String> {
    let (program, args) = tool_args(&options).ok_or("AI_UNKNOWN_TOOL|")?;
    let dir = check_dir(options.dir).await?.to_string_lossy().to_string();
    Ok(wrap(program, args, dir, options.missing))
}

/// Claude Code와 Codex가 자기 안에서 실행한 프로그램에 넘기는 값들. 앱을 그 안에서 켰으면(개발할 때) AI 탭에도 넘어가서,
/// Claude Code는 그 안에서 켠 것으로 알고 대화를 목록에 남기지 않고, Codex는 설치한 방법을 잘못 알아 엉뚱한 업데이트 명령을 권한다.
/// 사용자가 정하는 설정(CLAUDE_CONFIG_DIR, CODEX_HOME 등)은 여기에 넣지 않는다
pub const OUTER_SESSION: [&str; 22] = [
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CODEX_THREAD_ID",
    "CODEX_SESSION_ID",
    "CODEX_TOOL_CALL_ID",
    "CODEX_CI",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "CODEX_MANAGED_PACKAGE_ROOT",
    "CODEX_MANAGED_BY_NPM",
    "CODEX_MANAGED_BY_BUN",
    "CODEX_MANAGED_BY_PNPM",
    "CODEX_MANAGED_BY_VITE_PLUS",
];

/// 프로젝트 폴더의 전체 경로. 없는 폴더를 그대로 넘기면 portable-pty가 말없이 홈 폴더에서 켜므로 먼저 확인한다
fn project_dir(path: &str) -> Result<PathBuf, String> {
    // Windows 탐색기의 [경로로 복사]는 큰따옴표로 감싸서 준다
    let path = path.trim().trim_matches('"').trim();
    let dir = crate::ssh_client::expand_home(path);
    if dir.is_absolute() && dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("AI_NO_FOLDER|{path}"))
    }
}

/// project_dir를 작업 스레드에서. 끊긴 네트워크 폴더는 답이 늦어서 그대로 기다리면 다른 탭까지 멈칫한다
pub async fn check_dir(path: String) -> Result<PathBuf, String> {
    tauri::async_runtime::spawn_blocking(move || project_dir(&path)).await.map_err(|e| e.to_string())?
}

/// 프로젝트 폴더가 있는지 확인한다 (세션을 저장할 때)
#[tauri::command]
pub async fn check_project_dir(path: String) -> Result<(), String> {
    check_dir(path).await.map(|_| ())
}

/// zsh와 bash가 똑같이 읽는 글만 쓴다. 폴더와 인자는 글에 끼워 넣지 않고 따로 넘겨서 특수 문자가 들어 있어도 그대로 전달된다.
///  - cd: 셸 시작 파일이 다른 폴더로 옮겨 놓았을 수 있다
///  - ask: 원래 셸이 fish·tcsh 등이면 그 셸의 환경 변수(PATH, API 키 등)를 받아 온다. 켜는 것은 zsh·bash라서 그 셸의 설정을 읽지 않는다.
///    인사말이 섞여도 되게 NUL로 나누고, 끝 표시까지만 읽는다 (설정이 띄운 뒤쪽 일이 출력을 쥐고 있어도 기다리지 않는다).
///    아래의 변수와 이름이 같은 환경 변수가 있을 수 있어 맨 먼저 한다
///  - PATH: 그래도 없으면 흔한 설치 위치를 더 찾아본다. 사용자가 정한 순서가 바뀌지 않게 뒤에 붙인다
///  - 7501: 화면(TerminalPane.svelte)에 도구를 켠다는 것과 도구가 끝났다는 것을 알린다. 도구가 갑자기 끝나도 탭에 "일하는 중"이 남지 않는다
///  - eval: 별칭으로만 있는 예전 설치판도 켜지게. 실행 파일 이름은 tool_args에서 정한 것뿐이다
///  - RESUME: Ctrl+Z를 누르면 도구가 스스로 멈추는데, 되살릴 셸이 없으므로 바로 되살린다. 도구를 `if` 안에서 실행하면 `if`째로 멈춰서 되살릴 수 없다
///  - 끝의 printf: 도구가 갑자기 죽으면 켜 둔 터미널 모드(마우스 추적, 대체 화면, 커서 숨김 등)가 남아 셸을 쓸 수 없다
#[cfg(not(windows))]
const SCRIPT: &str = r#"shell=$4
case ${shell##*/} in zsh | bash) ;; *)
  ask() { "$shell" "$@" -c "printf '\\0'; env -0; printf 'SEONTERM-END=\\0'" 2>/dev/null </dev/null; }
  while IFS= read -r -d '' kv; do
    case $kv in SEONTERM-END=) break ;; PWD=* | OLDPWD=* | SHLVL=* | _=*) ;; [A-Za-z_]*=*) export "$kv" ;; esac
  done < <(ask -l || ask)
esac
tool=$1; dir=$2; missing=$3; shell=$4; login=$5; shift 5
builtin cd -- "$dir"
command -v "$tool" >/dev/null 2>&1 || PATH="$PATH:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin"
command -v "$tool" >/dev/null 2>&1 || { tool=:; printf '\033[33m%s\033[0m\n' "$missing"; }
printf '\033]7501;state=idle:app=seonterm\033\\'
eval "$tool \"\$@\""
RESUME
printf '\033[?1;9;1000;1002;1003;1004;1005;1006;1015;1016;2004l\033>\033\067\033[?1049l\033[?25h\033]7501;state=clear:app=seonterm\033\\'
exec "$shell" ${login:+"$login"}"#;

/// 멈춘 도구를 되살리는 두 줄. 반복문으로 쓰면 다시 멈출 때 zsh가 반복문째로 멈추므로 글로 이어 붙인다.
/// 번호 없이 fg만 쓰면 시작 파일이 띄워 둔 뒤쪽 일을 앞으로 끌어올 때가 있다
#[cfg(not(windows))]
const RESUME: &str = r#"s=$(jobs -s); s=${s#\[}; s=${s%%\]*}
[ -n "$s" ] && fg "%$s" >/dev/null 2>&1
"#;
#[cfg(not(windows))]
const RESUME_TIMES: usize = 30;

#[cfg(not(windows))]
fn wrap(program: &str, args: Vec<String>, dir: String, missing: String) -> ShellInfo {
    let user = crate::system::default_shell();
    // 다른 셸(fish, tcsh 등)을 쓰면 켤 때만 OS의 zsh·bash를 쓰고, 끝난 뒤에는 원래 셸을 남긴다
    let runner = match user.name.as_str() {
        "zsh" | "bash" => user.command.clone(),
        _ if cfg!(target_os = "macos") => "/bin/zsh".to_string(),
        _ => "/bin/bash".to_string(),
    };
    let login = user.args.first().cloned().unwrap_or_default();
    let script = SCRIPT.replace("RESUME\n", &RESUME.repeat(RESUME_TIMES));
    let mut all: Vec<String> = ["-l", "-i", "-c", &script, "seonterm", program].map(String::from).to_vec();
    all.extend([dir, missing, user.command, login]);
    all.extend(args);
    ShellInfo { command: runner, args: all, name: user.name }
}

/// Windows는 PowerShell로 감싼다. npm으로 설치한 claude.ps1·codex.ps1은 실행 정책에 막힐 수 있어 실행 파일(.exe, .cmd)을 찾아 쓴다.
/// PATH: 앱을 켜 둔 채 설치하면 바뀐 PATH를 앱이 모르므로 두 도구의 기본 설치 위치를 뒤에 붙인다.
/// WindowsApps의 것은 뺀다: Claude 데스크톱 앱의 예전 판이 같은 이름의 별칭을 두어, Claude Code 대신 그 앱이 켜진다
#[cfg(windows)]
fn wrap(program: &str, args: Vec<String>, dir: String, missing: String) -> ShellInfo {
    // 작은따옴표로 묶은 글은 안의 작은따옴표만 겹쳐 쓰면 그대로 전달된다 (PowerShell은 둥근 따옴표도 작은따옴표로 읽는다)
    let quote = |s: &str| {
        let mut q = String::from("'");
        for c in s.chars() {
            if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
                q.push(c);
            }
            q.push(c);
        }
        q.push('\'');
        q
    };
    // 큰따옴표는 Windows PowerShell 5.1이 인자를 잘못 나누게 하고, 나머지는 npm 설치판(claude.cmd, codex.cmd)을 거칠 때 cmd.exe가 명령 기호로 읽는다
    let plain = |a: &String| a.chars().map(|c| if "\"&|<>^%!".contains(c) { ' ' } else { c }).collect::<String>();
    let list = args.iter().map(|a| quote(&plain(a))).collect::<Vec<_>>().join(" ");
    let script = format!(
        "Set-Location -LiteralPath {dir}; \
         $env:Path += ';' + $env:USERPROFILE + '\\.local\\bin;' + $env:LOCALAPPDATA + '\\Programs\\OpenAI\\Codex\\bin'; \
         $c = Get-Command {program} -All -CommandType Application -ErrorAction SilentlyContinue | Where-Object {{ $_.Source -notlike '*\\WindowsApps\\*' }} | Select-Object -First 1; \
         [Console]::Write('' + [char]27 + ']7501;state=idle:app=seonterm' + [char]7); \
         if ($c) {{ & $c.Source {list} }} else {{ Write-Host {missing} -ForegroundColor Yellow }}; \
         [Console]::Write('' + [char]27 + ']7501;state=clear:app=seonterm' + [char]7)",
        dir = quote(&dir),
        missing = quote(&missing),
    );
    let user = crate::system::default_shell();
    ShellInfo { command: user.command, args: ["-NoLogo", "-NoExit", "-Command", &script].map(String::from).to_vec(), name: user.name }
}
