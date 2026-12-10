use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use crate::AppState;

pub struct SshLogEntry {
    pub file: File,
    pub active: bool, // Set to true once the shell is ready
    pub line_buffer: Vec<char>,
    pub cursor: usize,
}

pub struct SshLogManager {
    pub logs: HashMap<String, SshLogEntry>,
    pub log_directory: PathBuf,
}

impl SshLogManager {
    /// 설정에서 로그 폴더를 비워 두면 홈 폴더의 seonterm-logs에 쓴다
    pub fn new() -> Self {
        SshLogManager {
            logs: HashMap::new(),
            log_directory: dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join("seonterm-logs"),
        }
    }

    pub fn start_log(
        &mut self,
        session_id: &str,
        session: &crate::session::Session,
        settings: &crate::session::AppSettings,
    ) -> Result<(), String> {
        let dir = if session.session_type == crate::session::SessionType::SFTP {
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

        let (y, m, d, h, min, s) = kst_now();

        let type_str = format!("{:?}", session.session_type);
        let mut filename_tmpl = if session.session_type == crate::session::SessionType::SFTP {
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

        let filepath = dir.join(&filename);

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
            },
        );

        Ok(())
    }

    pub fn write_log(&mut self, session_id: &str, data: &str) {
        if let Some(entry) = self.logs.get_mut(session_id) {
            if entry.active {
                Self::process_data(entry, data);
            }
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
        entry.file.write_all(format!("{}\n", line.trim_end()).as_bytes()).ok();
        entry.file.flush().ok();
        entry.line_buffer.clear();
        entry.cursor = 0;
    }

    pub fn is_logging(&self, session_id: &str) -> bool {
        self.logs.contains_key(session_id)
    }

    /// "YYYY-MM-DD HH:MM:SS" (한국 시간)
    pub fn timestamp() -> String {
        let (y, m, d, h, min, s) = kst_now();
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, h, min, s)
    }

    pub fn get_directory(&self) -> String {
        self.log_directory.to_string_lossy().to_string()
    }

    fn process_data(entry: &mut SshLogEntry, input: &str) {
        let mut chars = input.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if let Some(&next) = chars.peek() {
                    match next {
                        '[' => {
                            chars.next(); // consume '['
                            let mut params = String::new();
                            while let Some(&ch) = chars.peek() {
                                chars.next();
                                if ch.is_ascii_digit() || ch == ';' {
                                    params.push(ch);
                                } else if ch.is_ascii_alphabetic() || ch == '~' {
                                    // Handle clear line/screen ANSI codes visually
                                    if ch == 'K' {
                                        if params.is_empty() || params == "0" {
                                            // clear to end of line
                                            entry.line_buffer.truncate(entry.cursor);
                                        } else if params == "1" {
                                            // clear to beginning of line
                                            for i in 0..entry.cursor {
                                                if i < entry.line_buffer.len() {
                                                    entry.line_buffer[i] = ' ';
                                                }
                                            }
                                        } else if params == "2" {
                                            // clear entire line
                                            entry.line_buffer.clear();
                                            entry.cursor = 0;
                                        }
                                    } else if ch == 'C' {
                                        // Cursor right
                                        let n: usize = params.parse().unwrap_or(1);
                                        entry.cursor = std::cmp::min(entry.cursor + n, entry.line_buffer.len());
                                    } else if ch == 'D' {
                                        // Cursor left
                                        let n: usize = params.parse().unwrap_or(1);
                                        entry.cursor = entry.cursor.saturating_sub(n);
                                    }
                                    break;
                                }
                            }
                        }
                        ']' => {
                            chars.next(); // consume ']'
                            while let Some(&ch) = chars.peek() {
                                chars.next();
                                if ch == '\x07' || ch == '\x1b' {
                                    if ch == '\x1b' { chars.next(); } // maybe consume '\\'
                                    break;
                                }
                            }
                        }
                        '(' | ')' => {
                            chars.next(); // select character set
                            chars.next(); // the set
                        }
                        _ => { chars.next(); } // unknown ESC
                    }
                }
            } else if c == '\x08' || c == '\x7f' {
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
}

/// 유닉스 시간(초) → 한국 시간 (년, 월, 일, 시, 분, 초). 날짜 계산은 Howard Hinnant의 civil-from-days
pub fn kst_parts(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let local = secs + 9 * 3600;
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

/// 지금 시각 (한국 시간)
fn kst_now() -> (i64, u32, u32, u32, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    kst_parts(secs)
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
