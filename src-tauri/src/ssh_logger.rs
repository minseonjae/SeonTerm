use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use std::sync::atomic::{AtomicI32, Ordering};

use tauri::Emitter;

use crate::AppState;

pub struct SshLogEntry {
    pub file: File,
    pub active: bool, // Set to true once the shell is ready
    pub line_buffer: Vec<char>,
    pub cursor: usize,
    /// 조각 끝에서 잘린 이스케이프 시퀀스 (다음 조각 앞에 붙여서 마저 해석)
    esc: Vec<char>,
    /// 쓰기 실패를 이미 알렸는지 (한 번만 알림)
    failed: bool,
    /// 쓰고 있는 파일 (다른 탭이 같은 파일에 섞어 쓰지 않게 확인하는 데 쓴다)
    path: PathBuf,
}

pub struct SshLogManager {
    pub logs: HashMap<String, SshLogEntry>,
    pub log_directory: PathBuf,
    /// 로그 실패를 화면에 알리는 데 쓴다 (앱 시작 때 넣음)
    app: Option<tauri::AppHandle>,
}

impl SshLogManager {
    /// 설정에서 로그 폴더를 비워 두면 홈 폴더의 seonterm-logs에 쓴다
    pub fn new() -> Self {
        SshLogManager {
            logs: HashMap::new(),
            log_directory: dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join("seonterm-logs"),
            app: None,
        }
    }

    pub fn set_app(&mut self, app: tauri::AppHandle) {
        self.app = Some(app);
    }

    /// 로그를 만들거나 쓰지 못했음을 화면에 알린다 (토스트)
    pub fn report_error(&self, message: &str) {
        dlog!("[log] {}", message);
        if let Some(app) = &self.app {
            let _ = app.emit("log-error", message.to_string());
        }
    }

    pub fn start_log(
        &mut self,
        session_id: &str,
        session: &crate::session::Session,
        settings: &crate::session::AppSettings,
    ) -> Result<(), String> {
        // 파일 전송(SFTP·FTP·S3) 로그는 SFTP 로그 설정을 쓴다
        let file_log = matches!(
            session.session_type,
            crate::session::SessionType::SFTP | crate::session::SessionType::FTP | crate::session::SessionType::S3
        );
        let dir = if file_log {
            if settings.sftp_log_directory.trim().is_empty() {
                self.log_directory.clone()
            } else {
                PathBuf::from(settings.sftp_log_directory.trim())
            }
        } else {
            if settings.ssh_log_directory.trim().is_empty() {
                self.log_directory.clone()
            } else {
                PathBuf::from(settings.ssh_log_directory.trim())
            }
        };

        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create log directory: {}", e))?;

        let (y, m, d, h, min, s) = local_now();

        let type_str = format!("{:?}", session.session_type);
        let mut filename_tmpl = if file_log {
            settings.sftp_log_filename_format.clone()
        } else {
            settings.ssh_log_filename_format.clone()
        };
        
        if filename_tmpl.trim().is_empty() {
            filename_tmpl = "{T}_{A}_{U}_{Y}-{M}-{D}_{H}-{m}-{s}".to_string();
        }

        let mut filename = filename_tmpl
            .replace("{T}", &type_str)
            .replace("{A}", &session.host)
            .replace("{U}", &session.username)
            .replace("{Y}", &format!("{:04}", y))
            .replace("{M}", &format!("{:02}", m))
            .replace("{D}", &format!("{:02}", d))
            .replace("{H}", &format!("{:02}", h))
            .replace("{m}", &format!("{:02}", min))
            .replace("{s}", &format!("{:02}", s));
        
        // Ensure ends with .log
        if !filename.to_lowercase().ends_with(".log") {
            filename.push_str(".log");
        }
        
        // Windows·macOS·Linux 모두에서 파일 이름에 쓸 수 없는 문자 제거 (예: IPv6 주소의 ':')
        filename = filename
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
                c if c.is_control() => '_',
                c => c,
            })
            .collect();

        // 같은 서버·계정 탭을 같은 초에 열면(여러 개 골라 열기, 탭 복원) 이름이 겹친다.
        // 다른 탭이 쓰고 있는 파일이면 " (2)", " (3)"…을 붙여 한 파일에 섞이지 않게 한다 (같은 탭의 다시 연결은 이어 쓴다)
        let in_use = |p: &PathBuf| self.logs.iter().any(|(id, e)| id != session_id && &e.path == p);
        let mut filepath = dir.join(&filename);
        let stem = filename[..filename.len() - 4].to_string();
        let mut n = 2;
        while in_use(&filepath) {
            filepath = dir.join(format!("{stem} ({n}).log"));
            n += 1;
        }

        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&filepath)
            .map_err(|e| format!("Failed to create log file: {}", e))?;

        self.logs.insert(
            session_id.to_string(),
            SshLogEntry {
                file,
                active: false,
                line_buffer: Vec::new(),
                cursor: 0,
                esc: Vec::new(),
                failed: false,
                path: filepath,
            },
        );

        Ok(())
    }

    pub fn write_log(&mut self, session_id: &str, data: &str) {
        let Some(entry) = self.logs.get_mut(session_id) else { return };
        if !entry.active {
            return;
        }
        Self::process_data(entry, data);
        self.check_failed(session_id);
    }

    /// 쓰기에 실패한 로그가 있으면 한 번만 알린다
    fn check_failed(&mut self, session_id: &str) {
        let Some(entry) = self.logs.get_mut(session_id) else { return };
        if entry.failed {
            entry.failed = false;
            entry.active = false; // 같은 오류를 계속 내지 않게 이 로그는 멈춘다
            self.report_error("Failed to write the log file (disk full or no permission)");
        }
    }

    pub fn enable_writing(&mut self, session_id: &str) {
        if let Some(entry) = self.logs.get_mut(session_id) {
            entry.active = true;
        }
    }

    /// 로그를 끝낸다. 줄바꿈 없이 남은 마지막 줄도 기록한다
    pub fn stop_log(&mut self, session_id: &str) {
        if let Some(mut entry) = self.logs.remove(session_id) {
            if !entry.line_buffer.is_empty() && entry.active {
                Self::flush_line(&mut entry);
            }
        }
    }

    /// 지금 줄을 파일에 쓰고 비운다
    fn flush_line(entry: &mut SshLogEntry) {
        let line: String = entry.line_buffer.iter().collect();
        if entry.file.write_all(format!("{}\n", line.trim_end()).as_bytes()).and_then(|_| entry.file.flush()).is_err() {
            entry.failed = true;
        }
        entry.line_buffer.clear();
        entry.cursor = 0;
    }

    pub fn is_logging(&self, session_id: &str) -> bool {
        self.logs.contains_key(session_id)
    }

    /// "YYYY-MM-DD HH:MM:SS" (이 PC의 시간대)
    pub fn timestamp() -> String {
        let (y, m, d, h, min, s) = local_now();
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, h, min, s)
    }

    pub fn get_directory(&self) -> String {
        self.log_directory.to_string_lossy().to_string()
    }

    fn process_data(entry: &mut SshLogEntry, input: &str) {
        // 앞 조각 끝에서 잘린 이스케이프 시퀀스를 이어 붙인다
        let mut chars: Vec<char> = std::mem::take(&mut entry.esc);
        chars.extend(input.chars());
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\x1b' {
                match Self::escape(entry, &chars[i..]) {
                    Some(len) => i += len,
                    None => {
                        // 시퀀스가 이 조각에서 끝나지 않음 → 다음 조각을 기다린다 (끝나지 않는 시퀀스는 버림)
                        if chars.len() - i < 4096 {
                            entry.esc = chars[i..].to_vec();
                        }
                        return;
                    }
                }
                continue;
            }
            i += 1;
            if c == '\x08' || c == '\x7f' {
                // Backspace
                if entry.cursor > 0 {
                    entry.cursor -= 1;
                }
            } else if c == '\r' {
                entry.cursor = 0;
            } else if c == '\n' {
                Self::flush_line(entry);
            } else if c != '\x07' {
                // Normal character
                if entry.cursor < entry.line_buffer.len() {
                    entry.line_buffer[entry.cursor] = c;
                } else {
                    entry.line_buffer.push(c);
                }
                entry.cursor += 1;
            }
        }
    }

    /// ESC로 시작하는 시퀀스 하나를 처리하고 길이를 돌려준다. 끝까지 오지 않았으면 None
    fn escape(entry: &mut SshLogEntry, s: &[char]) -> Option<usize> {
        let next = *s.get(1)?;
        match next {
            '[' => {
                // CSI: 숫자·';'·'?' 등 매개변수 뒤에 끝 글자(@~ 범위) 하나
                let mut params = String::new();
                for (k, &ch) in s.iter().enumerate().skip(2) {
                    if ('@'..='~').contains(&ch) {
                        Self::csi(entry, &params, ch);
                        return Some(k + 1);
                    }
                    params.push(ch);
                }
                None
            }
            ']' => {
                // OSC(창 제목 등): BEL 또는 ESC \ 로 끝남
                for k in 2..s.len() {
                    if s[k] == '\x07' {
                        return Some(k + 1);
                    }
                    if s[k] == '\x1b' {
                        s.get(k + 1)?;
                        return Some(k + 2);
                    }
                }
                None
            }
            // 문자 집합 선택: ESC ( B 처럼 글자 하나가 더 붙음
            '(' | ')' => {
                s.get(2)?;
                Some(3)
            }
            _ => Some(2),
        }
    }

    /// 줄 지우기·커서 좌우 이동만 반영한다 (색 등 나머지는 버림)
    fn csi(entry: &mut SshLogEntry, params: &str, ch: char) {
        match ch {
            'K' => match params {
                "" | "0" => entry.line_buffer.truncate(entry.cursor),
                "1" => {
                    let end = entry.cursor.min(entry.line_buffer.len());
                    entry.line_buffer[..end].iter_mut().for_each(|c| *c = ' ');
                }
                "2" => {
                    entry.line_buffer.clear();
                    entry.cursor = 0;
                }
                _ => {}
            },
            'C' => {
                let n: usize = params.parse().unwrap_or(1);
                entry.cursor = std::cmp::min(entry.cursor + n, entry.line_buffer.len());
            }
            'D' => {
                let n: usize = params.parse().unwrap_or(1);
                entry.cursor = entry.cursor.saturating_sub(n);
            }
            _ => {}
        }
    }
}

/// 이 PC의 UTC 기준 시차(분). 화면 코드가 시작할 때 알려 준다 (그 전에는 한국 시간)
static UTC_OFFSET_MIN: AtomicI32 = AtomicI32::new(9 * 60);

/// 화면 코드가 알려 주는 PC 시간대 (분 단위, 한국은 540)
#[tauri::command]
pub fn set_utc_offset(minutes: i32) {
    UTC_OFFSET_MIN.store(minutes.clamp(-14 * 60, 14 * 60), Ordering::Relaxed);
}

/// 유닉스 시간(초) → 이 PC 시간대의 (년, 월, 일, 시, 분, 초). 날짜 계산은 Howard Hinnant의 civil-from-days
pub fn local_parts(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let local = secs + i64::from(UTC_OFFSET_MIN.load(Ordering::Relaxed)) * 60;
    let days = local.div_euclid(86400);
    let rem = local.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m as u32, d as u32, (rem / 3600) as u32, ((rem % 3600) / 60) as u32, (rem % 60) as u32)
}

/// 이 PC의 UTC 기준 시차(초)
pub fn utc_offset_secs() -> i64 {
    i64::from(UTC_OFFSET_MIN.load(Ordering::Relaxed)) * 60
}

/// 지금 시각 (이 PC 시간대)
fn local_now() -> (i64, u32, u32, u32, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    local_parts(secs)
}

// =============================================
// Tauri Commands
// =============================================

#[tauri::command]
pub async fn enable_ssh_log_writing(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    let mut manager = state.ssh_log_manager.lock().await;
    manager.enable_writing(&session_id);
    Ok(())
}
