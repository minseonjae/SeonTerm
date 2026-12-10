/// 개발 빌드에서만 터미널(표준 오류)에 진단 메시지를 낸다. 배포판에서는 아무것도 하지 않는다
macro_rules! dlog {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!($($arg)*);
        }
    };
}

mod monitor;
mod pty;
mod rdp_client;
mod session;
mod sftp;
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
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // 창은 숨긴 채로 시작하고 화면 코드(App.svelte)가 크기를 맞춘 뒤 보여 준다.
            // 화면 코드가 실패해도 창이 계속 숨어 있지 않도록 3초 뒤에 안 보이면 여기서 띄운다.
            let handle = app.handle().clone();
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
            // Sessions / folders / settings
            session::get_sessions,
            session::save_session,
            session::delete_session,
            session::get_folders,
            session::save_folder,
            session::delete_folder,
            session::get_settings,
            session::save_settings,
            // Logging
            ssh_logger::enable_ssh_log_writing,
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
            system::open_log_directory,
            system::open_notices,
            system::clipboard_read,
            system::clipboard_write,
            system::check_tcp,
            ssh_client::trust_host_key,
            // Session export / import
            transfer::export_sessions,
            transfer::import_sessions,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
