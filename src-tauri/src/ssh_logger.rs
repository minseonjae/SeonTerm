use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use crate::AppState;

pub struct SshLogEntry {
    pub file: File,
    pub path: PathBuf,
    pub active: bool, // Set to true once the shell is ready
    pub line_buffer: Vec<char>,
    pub cursor: usize,
}

pub struct SshLogManager {
    pub logs: HashMap<String, SshLogEntry>,
    pub log_directory: PathBuf,
}

impl SshLogManager {
    pub fn new() -> Self {
        let default_dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("seonterm-logs");
        
        // Try to load saved directory from config
        let config_path = Self::get_config_path();
        let log_directory = if config_path.exists() {
            fs::read_to_string(&config_path)
                .ok()
                .and_then(|s| {
                    let trimmed = s.trim().to_string();
                    if trimmed.is_empty() { None } else { Some(PathBuf::from(trimmed)) }
                })
                .unwrap_or(default_dir)
        } else {
            default_dir
        };

        SshLogManager {
            logs: HashMap::new(),
            log_directory,
        }
    }

    fn get_config_path() -> PathBuf {
        crate::session::app_config_dir().join("log_directory.txt")
    }

    pub fn start_log(
        &mut self,
        session_id: &str,
        session: &crate::session::Session,
        settings: &crate::session::AppSettings,
    ) -> Result<String, String> {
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

        let (y, m, d, h, min, s) = Self::format_datetime();
        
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

        let path_str = filepath.to_string_lossy().to_string();

        self.logs.insert(
            session_id.to_string(),
            SshLogEntry {
                file,
                path: filepath,
                active: false,
                line_buffer: Vec::new(),
                cursor: 0,
            },
        );

        Ok(path_str)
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

    pub fn stop_log(&mut self, session_id: &str) -> Option<String> {
        if let Some(mut entry) = self.logs.remove(session_id) {
            if !entry.line_buffer.is_empty() && entry.active {
                let line: String = entry.line_buffer.iter().collect();
                let trimmed = line.trim_end();
                entry.file.write_all(trimmed.as_bytes()).ok();
                entry.file.write_all(b"\n").ok();
                entry.file.flush().ok();
            }
            drop(entry.file);
            Some(entry.path.to_string_lossy().to_string())
        } else {
            None
        }
    }

    pub fn is_logging(&self, session_id: &str) -> bool {
        self.logs.contains_key(session_id)
    }

    /// "YYYY-MM-DD HH:MM:SS" (한국 시간)
    pub fn timestamp() -> String {
        let (y, m, d, h, min, s) = Self::format_datetime();
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, h, min, s)
    }

    pub fn get_directory(&self) -> String {
        self.log_directory.to_string_lossy().to_string()
    }

    fn format_datetime() -> (u32, u32, u32, u32, u32, u32) {
        use std::time::{SystemTime, UNIX_EPOCH};
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        
        let local_secs = secs + (9 * 3600); // Hacky KST mapping

        let days = local_secs / 86400;
        let y = 1970 + (days * 4 + 2) / 1461;
        let doy = days - (365 * (y - 1970) + (y - 1969) / 4);
        let month_lengths = if y % 4 == 0 {
            [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        } else {
            [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        };
        let mut m = 1u32;
        let mut d = doy;
        for (i, &ml) in month_lengths.iter().enumerate() {
            if d < ml {
                m = i as u32 + 1;
                break;
            }
            d -= ml;
        }
        let h = (local_secs % 86400) / 3600;
        let min = (local_secs % 3600) / 60;
        let sec = local_secs % 60;
        (y as u32, m, (d + 1) as u32, h as u32, min as u32, sec as u32)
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
                let line: String = entry.line_buffer.iter().collect();
                let trimmed = line.trim_end();
                entry.file.write_all(trimmed.as_bytes()).ok();
                entry.file.write_all(b"\n").ok();
                entry.file.flush().ok();
                entry.line_buffer.clear();
                entry.cursor = 0;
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
