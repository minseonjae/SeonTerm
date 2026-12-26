use portable_pty::{ChildKiller, CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::Mutex;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager};

struct PtyEntry {
    /// 입력을 PTY 전용 쓰기 스레드로 넘기는 통로. 항목이 지워지면 통로가 닫히고 스레드도 끝난다.
    input: std::sync::mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

pub struct PtyManager {
    ptys: Mutex<HashMap<String, PtyEntry>>,
}

impl PtyManager {
    pub fn new() -> Self {
        Self {
            ptys: Mutex::new(HashMap::new()),
        }
    }
}

/// 로컬 셸 또는 시스템 ssh 명령을 PTY로 실행한다.
/// 출력은 `output` 채널로 원본 바이트 그대로 보낸다 (JSON 숫자 배열로 바꾸지 않아 큰 출력도 가볍다).
#[tauri::command]
pub async fn spawn_pty(
    app: AppHandle,
    output: Channel<InvokeResponseBody>,
    session_id: String,
    command: String,
    args: Vec<String>,
    rows: u16,
    cols: u16,
    // 로그 파일 이름용 메타데이터 (host가 없으면 로컬 셸 → 로그 안 남김)
    host: Option<String>,
    username: Option<String>,
    port: Option<u16>,
    // AI 세션의 프로젝트 폴더. 없으면 홈 폴더에서 시작한다
    cwd: Option<String>,
) -> Result<(), String> {
    dlog!("Spawning PTY for session {}: {} {:?}", session_id, command, args);

    let project = cwd.as_deref().map(crate::ai::project_dir).transpose()?;

    let pair = NativePtySystem::default()
        .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())?;

    let mut cmd = CommandBuilder::new(&command);
    cmd.args(&args);
    cmd.env("TERM", "xterm-256color");
    // Finder·Dock에서 실행한 macOS 앱에는 LANG이 없어서 한글 등이 깨지므로, 없을 때만 UTF-8 로케일을 넣는다.
    // LC_ALL은 넣지 않는다: macOS ssh는 LANG·LC_*를 서버로 보내므로(SendEnv) 서버의 로케일 설정을 덮어쓰고,
    // 그 로케일이 없는 서버에서는 setlocale 경고가 난다.
    #[cfg(not(target_os = "windows"))]
    if std::env::var("LANG").map(|v| v.is_empty()).unwrap_or(true) {
        cmd.env("LANG", "en_US.UTF-8");
    }
    if let Some(dir) = project {
        cmd.cwd(dir);
        // 터미널은 1677만 색을 모두 그린다. 알려 주지 않으면 AI 도구가 256색으로 줄여 쓴다
        cmd.env("COLORTERM", "truecolor");
        for key in crate::ai::OUTER_SESSION {
            cmd.env_remove(key);
        }
    } else if let Some(home) = dirs::home_dir() {
        cmd.cwd(home);
    }

    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("Failed to start '{}': {}", command, e))?;
    // slave를 놓아야 자식 프로세스 종료 시 EOF가 전달된다
    drop(pair.slave);

    // 여기서 실패하면 방금 띄운 프로세스가 주인 없이 남으므로 종료시킨다
    let io = pair.master.try_clone_reader().and_then(|reader| Ok((reader, pair.master.take_writer()?)));
    let (mut reader, mut writer) = match io {
        Ok(io) => io,
        Err(e) => {
            let _ = child.kill();
            return Err(e.to_string());
        }
    };
    let killer = child.clone_killer();

    // 입력 쓰기 전용 스레드. 원격이 입력을 안 읽어 PTY 버퍼가 차면 쓰기가 막히는데,
    // 그때 막히는 것이 이 스레드뿐이라 다른 탭의 입력·크기 조절·종료는 계속 동작한다.
    let (input, input_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for data in input_rx {
            if writer.write_all(&data).is_err() {
                break;
            }
            let _ = writer.flush();
        }
    });

    let state = app.state::<crate::AppState>();
    {
        state.pty_manager.ptys.lock().unwrap().insert(
            session_id.clone(),
            PtyEntry { input, master: pair.master, killer },
        );
    }

    // 원격 세션이고 로그 설정이 켜져 있으면 로그 시작
    let settings = state.session_store.lock().await.get_settings();
    let mut logging = false;
    if settings.enable_ssh_log {
        if let Some(log_host) = host {
            let log_user = username.unwrap_or_else(|| "unknown".to_string());
            let log_sess = crate::session::Session {
                id: session_id.clone(),
                name: log_host.clone(),
                session_type: crate::session::SessionType::SSH,
                host: log_host,
                port: port.unwrap_or(22),
                username: log_user,
                ..Default::default()
            };
            let mut manager = state.ssh_log_manager.lock().await;
            match manager.start_log(&session_id, &log_sess, &settings) {
                Ok(_) => logging = true,
                Err(e) => manager.report_error(&e),
            }
        }
    }

    // 로그 쓰기: 출력 조각을 한 작업이 받은 순서대로 쓴다
    // (예전에는 조각마다 작업을 따로 띄워 줄 순서가 섞일 수 있었고, 조각 경계에서 잘린 한글이 깨졌음)
    let log_tx = if logging {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let log_app = app.clone();
        let log_sid = session_id.clone();
        tauri::async_runtime::spawn(async move {
            let mut pending: Vec<u8> = Vec::new();
            while let Some(chunk) = rx.recv().await {
                pending.extend_from_slice(&chunk);
                let text = take_utf8(&mut pending);
                if text.is_empty() {
                    continue;
                }
                let state = log_app.state::<crate::AppState>();
                let mut manager = state.ssh_log_manager.lock().await;
                if !manager.is_logging(&log_sid) {
                    break;
                }
                manager.write_log(&log_sid, &text);
            }
        });
        Some(tx)
    } else {
        None
    };

    // 출력 읽기 스레드
    {
        let sid = session_id.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        let chunk = buf[..n].to_vec();
                        // 로그를 켠 세션만 로그 작업으로 넘긴다
                        if let Some(tx) = &log_tx {
                            let _ = tx.send(chunk.clone());
                        }
                        if output.send(InvokeResponseBody::Raw(chunk)).is_err() {
                            // 화면 쪽 채널이 닫힘 (탭 닫힘)
                            break;
                        }
                    }
                    Ok(_) => break,
                    Err(e) => {
                        dlog!("PTY read ended for {}: {}", sid, e);
                        break;
                    }
                }
            }
        });
    }

    // 프로세스 종료 감시 스레드 (Windows ConPTY는 종료돼도 read가 안 끝날 수 있어 따로 기다림)
    {
        let app = app.clone();
        let sid = session_id.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            dlog!("PTY process for {} exited", sid);
            // 읽기 스레드·로그 작업에 남은 마지막 출력("logout" 등)이 로그에 쓰일 시간을 준다
            std::thread::sleep(std::time::Duration::from_millis(300));
            let app2 = app.clone();
            let sid2 = sid.clone();
            tauri::async_runtime::block_on(async move {
                let state = app2.state::<crate::AppState>();
                // master를 놓으면 읽기 스레드도 정리된다.
                // 항목은 잠금을 놓은 뒤에 버린다 (PTY 닫기가 오래 걸려도 다른 탭의 입력·크기 조절이 막히지 않게)
                let entry = state.pty_manager.ptys.lock().unwrap().remove(&sid2);
                drop(entry);
                state.ssh_log_manager.lock().await.stop_log(&sid2);
            });
            let _ = app.emit(&format!("pty-exit-{}", sid), ());
        });
    }

    Ok(())
}

/// async로 두지 않는다: 비동기 명령은 여러 개가 동시에 실행되어, 빠르게 친 글자의 순서가 바뀔 수 있다
#[tauri::command]
pub fn write_pty(app: AppHandle, session_id: String, data: Vec<u8>) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    let ptys = state.pty_manager.ptys.lock().unwrap();
    let entry = ptys.get(&session_id).ok_or("PTY not found")?;
    // 쓰기 스레드로 넘기기만 한다 (막히지 않음)
    entry.input.send(data).map_err(|_| "PTY input closed".to_string())
}

/// 앞에서부터 완성된 UTF-8 글자까지 꺼내고, 끝에서 잘린 글자의 바이트는 다음 조각을 위해 남긴다.
/// 잘못된 바이트는 �로 바꾼다.
fn take_utf8(buf: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(buf) {
            Ok(s) => {
                out.push_str(s);
                buf.clear();
                return out;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.push_str(std::str::from_utf8(&buf[..valid]).unwrap_or_default());
                match e.error_len() {
                    // 끝에서 잘린 글자: 남겨 두고 다음 조각을 기다린다
                    None => {
                        buf.drain(..valid);
                        return out;
                    }
                    // 잘못된 바이트: 대체 문자로 바꾸고 계속
                    Some(n) => {
                        out.push('\u{FFFD}');
                        buf.drain(..valid + n);
                    }
                }
            }
        }
    }
}

#[tauri::command]
pub async fn resize_pty(app: AppHandle, session_id: String, rows: u16, cols: u16) -> Result<(), String> {
    if rows == 0 || cols == 0 {
        return Ok(());
    }
    let state = app.state::<crate::AppState>();
    let ptys = state.pty_manager.ptys.lock().unwrap();
    let entry = ptys.get(&session_id).ok_or("PTY not found")?;
    entry
        .master
        .resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| format!("Failed to resize PTY: {}", e))
}

/// 탭을 닫을 때: 자식 프로세스(ssh/셸)를 실제로 종료시킨다
#[tauri::command]
pub async fn close_pty(app: AppHandle, session_id: String) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    let entry = state.pty_manager.ptys.lock().unwrap().remove(&session_id);
    if let Some(mut entry) = entry {
        let _ = entry.killer.kill();
        dlog!("Closed PTY for {}", session_id);
    }
    Ok(())
}
