use portable_pty::{ChildKiller, CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::Mutex;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use crate::session::SessionType;

struct PtyEntry {
    /// 입력을 PTY 전용 쓰기 스레드로 넘기는 통로. 항목이 지워지면 통로가 닫히고 스레드도 끝난다.
    input: std::sync::mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

#[derive(Default)]
pub struct PtyManager {
    ptys: Mutex<HashMap<String, PtyEntry>>,
}

/// 입력을 쓰는 통로. take_writer가 주는 것은 닫힐 때 줄바꿈과 Ctrl+D를 써 보내므로 유닉스에서는 쓰지 않는다:
/// 탭에서 screen·tmux를 켠 채 닫으면 그 안에 치다 만 명령이 실행되고 셸이 끝나 버린다
#[cfg(unix)]
fn pty_writer(master: &dyn MasterPty) -> anyhow::Result<Box<dyn Write + Send>> {
    let fd = master.as_raw_fd().ok_or_else(|| anyhow::anyhow!("PTY has no file descriptor"))?;
    // SAFETY: fd는 master가 들고 있어서 복제하는 동안 열려 있다
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;
    Ok(Box::new(std::fs::File::from(fd)))
}

#[cfg(not(unix))]
fn pty_writer(master: &dyn MasterPty) -> anyhow::Result<Box<dyn Write + Send>> {
    master.take_writer()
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
    // AI 세션의 프로젝트 폴더. 없으면 홈 폴더에서 시작한다
    cwd: Option<String>,
) -> Result<(), String> {
    dlog!("Spawning PTY for session {}: {} {:?}", session_id, command, args);

    let project = match cwd {
        Some(dir) => Some(crate::ai::check_dir(dir).await?),
        None => None,
    };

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
    let io = pair.master.try_clone_reader().and_then(|reader| Ok((reader, pty_writer(&*pair.master)?)));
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
    state.pty_manager.ptys.lock().unwrap().insert(session_id.clone(), PtyEntry { input, master: pair.master, killer });

    // 원격 세션이고 로그 설정이 켜져 있으면 로그 시작
    let settings = state.session_store.lock().await.get_settings();
    let mut log_tx = None;
    if let Some(host) = host.filter(|_| settings.enable_ssh_log) {
        let mut manager = state.ssh_log_manager.lock().await;
        match manager.start_log(&session_id, SessionType::SSH, &host, username.as_deref().unwrap_or("unknown"), &settings) {
            Ok(()) => log_tx = Some(log_writer(app.clone(), session_id.clone())),
            Err(e) => manager.report_error(&e),
        }
    }

    // 출력 읽기 스레드. 읽은 것은 바로 넘기고, 화면으로 보내는 것은 아래 스레드가 모아서 한다
    let (read_tx, read_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let sid = session_id.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(n) if n > 0 && read_tx.send(buf[..n].to_vec()).is_ok() => {}
                end => {
                    dlog!("PTY read ended for {}: {:?}", sid, end);
                    break;
                }
            }
        }
    });

    // 출력 보내기 스레드
    std::thread::spawn(move || {
        while let Some(chunk) = gather(&read_rx) {
            // 로그를 켠 세션만 로그 작업으로 넘긴다
            if let Some(tx) = &log_tx {
                let _ = tx.send(chunk.clone());
            }
            if output.send(InvokeResponseBody::Raw(chunk)).is_err() {
                break; // 화면에 넘길 수 없음 (앱이 끝나는 중 등). 탭을 닫으면 프로세스가 끝나 위의 gather가 None이 된다
            }
        }
    });

    // 프로세스 종료 감시 스레드 (Windows ConPTY는 종료돼도 read가 안 끝날 수 있어 따로 기다림)
    std::thread::spawn(move || {
        let _ = child.wait();
        dlog!("PTY process for {} exited", session_id);
        // 읽기 스레드·로그 작업에 남은 마지막 출력("logout" 등)이 로그에 쓰일 시간을 준다
        std::thread::sleep(std::time::Duration::from_millis(300));
        let state = app.state::<crate::AppState>();
        // master를 놓으면 읽기 스레드도 정리된다.
        // 항목은 잠금을 놓은 뒤에 버린다 (PTY 닫기가 오래 걸려도 다른 탭의 입력·크기 조절이 막히지 않게)
        let entry = state.pty_manager.ptys.lock().unwrap().remove(&session_id);
        drop(entry);
        state.ssh_log_manager.blocking_lock().stop_log(&session_id);
        let _ = app.emit(&format!("pty-exit-{}", session_id), ());
    });

    Ok(())
}

/// 로그 쓰기: 출력 조각을 한 작업이 받은 순서대로 쓴다
/// (예전에는 조각마다 작업을 따로 띄워 줄 순서가 섞일 수 있었고, 조각 경계에서 잘린 한글이 깨졌음)
fn log_writer(app: AppHandle, session_id: String) -> UnboundedSender<Vec<u8>> {
    let (tx, mut rx) = unbounded_channel::<Vec<u8>>();
    tauri::async_runtime::spawn(async move {
        let mut pending: Vec<u8> = Vec::new();
        while let Some(chunk) = rx.recv().await {
            pending.extend_from_slice(&chunk);
            let text = take_utf8(&mut pending);
            let state = app.state::<crate::AppState>();
            let mut manager = state.ssh_log_manager.lock().await;
            if !manager.is_logging(&session_id) {
                break;
            }
            manager.write_log(&session_id, &text);
        }
    });
    tx
}

/// async로 두지 않는다: 비동기 명령은 여러 개가 동시에 실행되어, 빠르게 친 글자의 순서가 바뀔 수 있다
#[tauri::command]
pub fn write_pty(app: AppHandle, session_id: String, data: String) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    let ptys = state.pty_manager.ptys.lock().unwrap();
    let entry = ptys.get(&session_id).ok_or("PTY not found")?;
    // 쓰기 스레드로 넘기기만 한다 (막히지 않음)
    entry.input.send(data.into_bytes()).map_err(|_| "PTY input closed".to_string())
}

/// 이만큼 모이면 더 모으지 않고 화면으로 보낸다
const OUTPUT_MAX: usize = 64 * 1024;

/// 읽은 출력을 모아서 꺼낸다 (읽기가 끝났으면 None). 조각마다 보내면 큰 출력에서 화면이 수만 번 불려 느리다.
/// 이미 와 있는 것만 붙이고 기다리지 않는다: 친 글자가 늦게 보이면 안 된다.
/// 다만 macOS는 한 번에 1,024바이트까지만 읽히므로, 꽉 찬 조각이면 이어질 것을 1ms까지 기다린다
fn gather(rx: &std::sync::mpsc::Receiver<Vec<u8>>) -> Option<Vec<u8>> {
    let mut out = rx.recv().ok()?;
    let mut last = out.len();
    while out.len() < OUTPUT_MAX {
        let wait = std::time::Duration::from_millis(u64::from(last == 1024));
        let Ok(more) = rx.recv_timeout(wait) else { break };
        last = more.len();
        out.extend_from_slice(&more);
    }
    Some(out)
}

/// 앞에서부터 완성된 UTF-8 글자까지 꺼내고, 끝에서 잘린 글자의 바이트는 다음 조각을 위해 남긴다.
/// 잘못된 바이트는 �로 바꾼다.
fn take_utf8(buf: &mut Vec<u8>) -> String {
    // 잘린 글자는 길어야 3바이트다
    let cut = (1..=buf.len().min(3)).find(|n| std::str::from_utf8(&buf[buf.len() - n..]).is_err_and(|e| e.error_len().is_none()));
    let end = buf.len() - cut.unwrap_or(0);
    let text = String::from_utf8_lossy(&buf[..end]).into_owned();
    buf.drain(..end);
    text
}

/// async로 두지 않는다(write_pty와 같음): 창을 끌 때 잇달아 오는 크기가 뒤바뀌면, 셸이 아는 크기가 화면과 다른 채로 남는다
#[tauri::command]
pub fn resize_pty(app: AppHandle, session_id: String, rows: u16, cols: u16) -> Result<(), String> {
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
