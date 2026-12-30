/// 개발 빌드에서만 터미널(표준 오류)에 진단 메시지를 낸다. 배포판에서는 아무것도 하지 않는다
macro_rules! dlog {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!($($arg)*);
        }
    };
}

mod ai;
mod cert_pin;
mod ftp;
mod host_key;
mod import;
mod known_hosts;
mod local_fs;
mod monitor;
mod pty;
mod quit;
mod rdp_client;
mod rdp_clipfile;
mod s3;
mod session;
mod sftp;
mod shells;
mod ssh_client;
mod ssh_logger;
mod system;
mod transfer;
mod vnc;
mod ws_auth;

use monitor::MonitorManager;
use session::SessionStore;
use sftp::SftpManager;
use ssh_logger::SshLogManager;
use tokio::sync::Mutex;
use vnc::VncManager;

pub struct AppState {
    pub sftp_manager: Mutex<SftpManager>,
    pub session_store: Mutex<SessionStore>,
    pub ssh_log_manager: Mutex<SshLogManager>,
    pub monitor_manager: Mutex<MonitorManager>,
    pub vnc_manager: Mutex<VncManager>,
    pub pty_manager: pty::PtyManager,
    /// FTP 연결 (SFTP 명령이 세션 id로 찾아 FTP로 처리)
    pub ftp_manager: ftp::FtpManager,
    /// S3 연결 (SFTP 명령이 세션 id로 찾아 S3로 처리)
    pub s3_manager: s3::S3Manager,
}

/// macOS 메뉴: 앱(정보·숨기기·종료), 편집(복사·붙여넣기 — 입력칸에 필요), 윈도우(최소화·확대·전체 화면)
#[cfg(target_os = "macos")]
fn mac_menu(h: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, PredefinedMenuItem as P, Submenu};
    let app_menu = Submenu::with_items(
        h,
        "SeonTerm",
        true,
        &[
            &P::about(h, None, None)?,
            &P::separator(h)?,
            &P::services(h, None)?,
            &P::separator(h)?,
            &P::hide(h, None)?,
            &P::hide_others(h, None)?,
            &P::show_all(h, None)?,
            &P::separator(h)?,
            &P::quit(h, None)?,
        ],
    )?;
    let edit = Submenu::with_items(
        h,
        "Edit",
        true,
        &[
            &P::undo(h, None)?,
            &P::redo(h, None)?,
            &P::separator(h)?,
            &P::cut(h, None)?,
            &P::copy(h, None)?,
            &P::paste(h, None)?,
            &P::select_all(h, None)?,
        ],
    )?;
    let window = Submenu::with_items(
        h,
        "Window",
        true,
        &[&P::minimize(h, None)?, &P::maximize(h, None)?, &P::separator(h)?, &P::fullscreen(h, None)?],
    )?;
    Menu::with_items(h, &[&app_menu, &edit, &window])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(quit::on_window_event)
        .setup(|app| {
            // 창은 숨긴 채로 시작하고 화면 코드(App.svelte)가 크기를 맞춘 뒤 보여 준다.
            // 화면 코드가 실패해도 창이 계속 숨어 있지 않도록 3초 뒤에 안 보이면 여기서 띄운다.
            let handle = app.handle().clone();
            // macOS: 기본 메뉴에서 "창 닫기(⌘W)"를 뺀 메뉴를 쓴다.
            // 기본 메뉴에 있으면 ⌘W 한 번에 창 전체가 닫혀 열린 세션이 모두 끝난다.
            #[cfg(target_os = "macos")]
            {
                app.set_menu(mac_menu(app.handle())?)?;
                quit::mac::install(app.handle());
            }
            // 로그 실패를 화면에 알릴 수 있게 앱 핸들을 넘긴다
            tauri::async_runtime::block_on(async {
                tauri::Manager::state::<AppState>(app.handle()).ssh_log_manager.lock().await.set_app(handle.clone());
            });
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                if let Some(win) = tauri::Manager::get_webview_window(&handle, "main") {
                    if !win.is_visible().unwrap_or(true) {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                }
            });
            Ok(())
        })
        .manage(AppState {
            sftp_manager: Mutex::new(SftpManager::new()),
            session_store: Mutex::new(SessionStore::new()),
            ssh_log_manager: Mutex::new(SshLogManager::new()),
            monitor_manager: Mutex::new(MonitorManager::new()),
            vnc_manager: Mutex::new(VncManager::new()),
            pty_manager: pty::PtyManager::new(),
            ftp_manager: ftp::FtpManager::new(),
            s3_manager: s3::S3Manager::new(),
        })
        .invoke_handler(tauri::generate_handler![
            // Terminal (SSH는 시스템 ssh를 PTY로 실행)
            pty::spawn_pty,
            pty::write_pty,
            pty::resize_pty,
            pty::close_pty,
            // SFTP
            sftp::connect_sftp,
            sftp::sftp_list_dir,
            sftp::sftp_download,
            sftp::sftp_upload,
            sftp::sftp_cancel,
            sftp::sftp_chmod,
            sftp::sftp_delete,
            sftp::sftp_mkdir,
            sftp::sftp_rename,
            sftp::disconnect_sftp,
            // FTP (목록·전송 등은 위 SFTP 명령을 같이 씀)
            ftp::connect_ftp,
            ftp::trust_ftp_cert,
            // S3 (목록·전송 등은 위 SFTP 명령을 같이 씀)
            s3::connect_s3,
            // SFTP 탭의 내 PC 칸
            local_fs::local_home,
            local_fs::local_list_dir,
            local_fs::local_parent,
            local_fs::local_roots,
            local_fs::local_mkdir,
            local_fs::local_rename,
            // Sessions / folders / settings
            session::get_sessions,
            session::save_session,
            session::delete_session,
            session::save_sessions,
            session::delete_sessions,
            session::take_load_warning,
            session::get_folders,
            session::save_folder,
            session::delete_folder,
            session::get_settings,
            session::save_settings,
            // Logging
            ssh_logger::enable_ssh_log_writing,
            ssh_logger::set_utc_offset,
            // Server monitor
            monitor::start_monitor,
            monitor::stop_monitor,
            // VNC / RDP
            vnc::start_vnc_proxy,
            vnc::stop_vnc_proxy,
            rdp_client::start_rdp_session,
            rdp_client::trust_rdp_cert,
            // OS helpers
            system::default_shell,
            shells::list_shells,
            shells::resolve_shell,
            ai::ai_command,
            ai::check_project_dir,
            system::open_log_directory,
            system::open_notices,
            system::clipboard_read,
            system::clipboard_write,
            system::clipboard_files,
            system::open_rdp_clip_folder,
            system::check_tcp,
            system::open_url,
            ssh_client::trust_host_key,
            // 바뀐 서버 키
            host_key::host_key_info,
            host_key::host_key_saved,
            host_key::host_key_temp,
            host_key::host_key_replace,
            // 종료 확인
            quit::quit_guard,
            quit::quit_seen,
            quit::quit_app,
            // Session export / import
            transfer::export_sessions,
            transfer::import_sessions,
            // 다른 앱에서 가져오기
            import::import_find,
            import::import_read,
            import::import_add,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| {
            // 앱을 끌 때 열려 있는 로그를 모두 마무리한다 (줄바꿈 없이 남은 마지막 줄 기록).
            // 다른 작업이 잠금을 오래 잡고 있어도 종료가 멈추지 않게 1초만 기다린다
            if let tauri::RunEvent::Exit = event {
                let state = tauri::Manager::state::<AppState>(app);
                tauri::async_runtime::block_on(async {
                    let lock = tokio::time::timeout(std::time::Duration::from_secs(1), state.ssh_log_manager.lock());
                    if let Ok(mut manager) = lock.await {
                        manager.stop_all();
                    }
                });
                rdp_clipfile::discard_all();
            }
        });
}
