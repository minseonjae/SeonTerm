use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};

use tauri::Emitter;

use crate::session::{AppSettings, SessionType};
use crate::AppState;

/// 줄바꿈 없이 이어지는 출력을 한 줄로 모아 두는 최대 글자 수. 넘으면 거기서 끊어 기록한다 (버퍼가 끝없이 자라지 않게)
const MAX_LINE_CHARS: usize = 64 * 1024;
/// 커서를 오른쪽으로 옮기거나 빈칸을 끼울 때 한 번에 늘리는 최대 칸 수 (터미널 너비를 재려고 999칸씩 옮기는 프로그램이 있다)
const MAX_GAP: usize = 1000;
/// 두 칸짜리 글자의 둘째 칸. 커서는 글자가 아니라 칸으로 움직이므로 자리만 맞추고, 파일에는 쓰지 않는다
const SECOND: char = char::MAX;
/// 끝 표시 없이 이어지는 문자열 시퀀스(OSC·DCS)를 버리는 최대 글자 수. 넘으면 다시 글자로 기록한다 (로그가 계속 비지 않게)
const MAX_STRING_SEQ_CHARS: usize = 256 * 1024;
/// 로그 파일 이름의 기본 모양 (화면의 types.ts DEFAULT_LOG_FORMAT과 같게)
pub const DEFAULT_LOG_NAME: &str = "{T}_{A}_{U}_{Y}-{M}-{D}_{H}-{m}-{s}";

pub struct SshLogEntry {
    file: BufWriter<File>,
    /// 로그인이 끝나 기록을 시작했는지
    active: bool,
    line_buffer: Vec<char>,
    cursor: usize,
    /// 조각 끝에서 잘린 이스케이프 시퀀스 (다음 조각 앞에 붙여서 마저 해석)
    esc: Vec<char>,
    /// 문자열 시퀀스(OSC·DCS) 안이면 지금까지 버린 글자 수. 끝 표시(BEL 또는 ESC \)가 올 때까지 버린다
    string_seq: Option<usize>,
    /// 쓰고 있는 파일 (다른 탭이 같은 파일에 섞어 쓰지 않게 확인하는 데 쓴다)
    path: PathBuf,
}

#[derive(Default)]
pub struct SshLogManager {
    logs: HashMap<String, SshLogEntry>,
    /// 로그 실패를 화면에 알리는 데 쓴다 (앱 시작 때 넣음)
    app: Option<tauri::AppHandle>,
}

/// 로그를 쓸 폴더. 설정에서 비워 두면 홈 폴더의 seonterm-logs
pub fn log_dir(configured: &str) -> PathBuf {
    match configured.trim() {
        "" => dirs::home_dir().unwrap_or_else(|| ".".into()).join("seonterm-logs"),
        dir => crate::ssh_client::expand_home(dir),
    }
}

impl SshLogManager {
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

    pub fn start_log(&mut self, session_id: &str, kind: SessionType, host: &str, user: &str, settings: &AppSettings) -> Result<(), String> {
        // 파일 전송(SFTP·FTP·S3) 로그는 SFTP 로그 설정을 쓴다
        let (dir, format) = match kind {
            SessionType::SFTP | SessionType::FTP | SessionType::S3 => (&settings.sftp_log_directory, &settings.sftp_log_filename_format),
            _ => (&settings.ssh_log_directory, &settings.ssh_log_filename_format),
        };
        let dir = log_dir(dir);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create log directory: {}", e))?;

        let (y, m, d, h, min, s) = local_now();

        let format = if format.trim().is_empty() { DEFAULT_LOG_NAME } else { format.as_str() };
        let mut filename = format
            .replace("{T}", &format!("{:?}", kind))
            .replace("{A}", host)
            .replace("{U}", user)
            .replace("{Y}", &format!("{:04}", y))
            .replace("{M}", &format!("{:02}", m))
            .replace("{D}", &format!("{:02}", d))
            .replace("{H}", &format!("{:02}", h))
            .replace("{m}", &format!("{:02}", min))
            .replace("{s}", &format!("{:02}", s));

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
                file: BufWriter::new(file),
                active: false,
                line_buffer: Vec::new(),
                cursor: 0,
                esc: Vec::new(),
                string_seq: None,
                path: filepath,
            },
        );

        Ok(())
    }

    pub fn write_log(&mut self, session_id: &str, data: &str) {
        let Some(entry) = self.logs.get_mut(session_id).filter(|e| e.active) else { return };
        if Self::process_data(entry, data).and_then(|_| entry.file.flush()).is_err() {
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
                let _ = Self::flush_line(&mut entry); // 버퍼에 남은 것은 entry를 버릴 때 파일에 쓰인다
            }
        }
    }

    /// 열려 있는 모든 로그를 끝낸다 (앱 종료 때). 줄바꿈 없이 남은 마지막 줄도 기록한다
    pub fn stop_all(&mut self) {
        let ids: Vec<String> = self.logs.keys().cloned().collect();
        for id in ids {
            self.stop_log(&id);
        }
    }

    /// 지금 줄을 쓰고 비운다
    fn flush_line(entry: &mut SshLogEntry) -> io::Result<()> {
        let line: String = entry.line_buffer.iter().filter(|c| **c != SECOND).collect();
        entry.line_buffer.clear();
        entry.cursor = 0;
        writeln!(entry.file, "{}", line.trim_end())
    }

    pub fn is_logging(&self, session_id: &str) -> bool {
        self.logs.contains_key(session_id)
    }

    /// 파일 전송 작업 한 줄 (로그가 꺼져 있으면 아무것도 안 함)
    pub fn write_line(&mut self, session_id: &str, msg: &str) {
        if self.is_logging(session_id) {
            self.write_log(session_id, &format!("[{}] {}\n", Self::timestamp(), msg));
        }
    }

    /// "YYYY-MM-DD HH:MM:SS" (이 PC의 시간대)
    fn timestamp() -> String {
        let (y, m, d, h, min, s) = local_now();
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, h, min, s)
    }

    fn process_data(entry: &mut SshLogEntry, input: &str) -> io::Result<()> {
        // 앞 조각 끝에서 잘린 이스케이프 시퀀스를 이어 붙인다
        let mut chars: Vec<char> = std::mem::take(&mut entry.esc);
        chars.extend(input.chars());
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if let Some(skipped) = entry.string_seq {
                // 문자열 시퀀스(OSC·DCS) 안: 끝 표시까지 버린다. 여러 조각에 걸쳐 있어도 이어서 버린다
                if c == '\x07' {
                    entry.string_seq = None;
                    i += 1;
                } else if c == '\x1b' {
                    match chars.get(i + 1) {
                        // ESC가 조각 끝에 걸림 → 다음 조각에서 ESC \ 인지 본다
                        None => {
                            entry.esc = vec![c];
                            return Ok(());
                        }
                        Some('\\') => {
                            entry.string_seq = None;
                            i += 2;
                        }
                        // 다른 ESC 시퀀스가 시작되면 문자열은 거기서 끝난 것으로 보고, 그 시퀀스를 새로 해석한다
                        Some(_) => entry.string_seq = None,
                    }
                } else if skipped >= MAX_STRING_SEQ_CHARS {
                    // 끝 표시가 끝내 오지 않음 → 그만 버리고 이 글자부터 다시 기록한다
                    entry.string_seq = None;
                } else {
                    entry.string_seq = Some(skipped + 1);
                    i += 1;
                }
                continue;
            }
            if c == '\x1b' {
                match Self::escape(entry, &chars[i..]) {
                    Some(len) => i += len,
                    None => {
                        // 시퀀스가 이 조각에서 끝나지 않음 → 다음 조각을 기다린다 (끝나지 않는 시퀀스는 버림)
                        if chars.len() - i < 4096 {
                            entry.esc = chars[i..].to_vec();
                        }
                        return Ok(());
                    }
                }
                continue;
            }
            i += 1;
            if c == '\x08' || c == '\x7f' {
                entry.cursor = entry.cursor.saturating_sub(1);
            } else if c == '\r' {
                entry.cursor = 0;
            } else if c == '\n' {
                Self::flush_line(entry)?;
            } else if c != '\x07' {
                for cell in [c, SECOND].into_iter().take(1 + usize::from(is_wide(c))) {
                    match entry.line_buffer.get_mut(entry.cursor) {
                        Some(old) => *old = cell,
                        None => entry.line_buffer.push(cell),
                    }
                    entry.cursor += 1;
                }
                // 줄바꿈 없이 너무 길어지면 여기서 끊어 기록한다
                if entry.line_buffer.len() >= MAX_LINE_CHARS {
                    Self::flush_line(entry)?;
                }
            }
        }
        Ok(())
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
            // OSC(창 제목 등)·DCS: BEL 또는 ESC \ 로 끝나는 문자열. 길이 제한 없이 여러 조각에 걸칠 수 있으므로
            // 여기서는 시작만 알리고, 내용은 process_data가 끝 표시까지 버린다
            ']' | 'P' => {
                entry.string_seq = Some(0);
                Some(2)
            }
            // 문자 집합 선택: ESC ( B 처럼 글자 하나가 더 붙음
            '(' | ')' => {
                s.get(2)?;
                Some(3)
            }
            _ => Some(2),
        }
    }

    /// 줄 안에서 지우고 끼우는 것과 커서 좌우 이동만 반영한다 (색 등 나머지는 버림)
    fn csi(entry: &mut SshLogEntry, params: &str, ch: char) {
        let line = &mut entry.line_buffer;
        let n = params.parse::<usize>().unwrap_or(1).max(1);
        let gap = n.min(MAX_GAP);
        match ch {
            'K' => match params {
                "" | "0" => line.truncate(entry.cursor),
                "1" => line[..entry.cursor].fill(' '),
                "2" => {
                    line.clear();
                    entry.cursor = 0;
                }
                _ => {}
            },
            'C' => entry.cursor += gap,
            'D' => entry.cursor = entry.cursor.saturating_sub(n),
            'G' => entry.cursor = gap - 1,
            // 셸이 줄 가운데를 고칠 때 쓴다: 커서 자리의 칸을 지우고 당기기, 빈칸을 끼우고 밀기
            'P' => drop(line.drain(entry.cursor..entry.cursor.saturating_add(n).min(line.len()))),
            '@' => drop(line.splice(entry.cursor..entry.cursor, std::iter::repeat_n(' ', gap))),
            _ => {}
        }
        // 커서가 줄 끝을 넘어갔으면 그 사이는 빈칸이다 (오른쪽 프롬프트 등)
        line.resize(line.len().max(entry.cursor).min(MAX_LINE_CHARS), ' ');
        entry.cursor = entry.cursor.min(line.len());
    }
}

/// 화면에서 두 칸을 차지하는 글자 (한글, 한자, 가나, 전각 문자, 그림 문자)
fn is_wide(c: char) -> bool {
    c >= '\u{1100}' && matches!(c, '\u{1100}'..='\u{115F}' | '\u{2E80}'..='\u{303E}' | '\u{3041}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE6F}' | '\u{FF01}'..='\u{FF60}' | '\u{FFE0}'..='\u{FFE6}' | '\u{1F300}'..='\u{1F64F}' | '\u{1F680}'..='\u{1F6FF}'
        | '\u{1F900}'..='\u{1F9FF}' | '\u{20000}'..='\u{3FFFD}')
}

/// 이 PC의 UTC 기준 시차(분). 화면 코드가 시작할 때 알려 준다 (그 전에는 한국 시간)
static UTC_OFFSET_MIN: AtomicI32 = AtomicI32::new(9 * 60);

/// 화면 코드가 알려 주는 PC 시간대 (분 단위, 한국은 540)
#[tauri::command]
pub fn set_utc_offset(minutes: i32) {
    UTC_OFFSET_MIN.store(minutes.clamp(-14 * 60, 14 * 60), Ordering::Relaxed);
}

/// 유닉스 시간(초) → 이 PC 시간대의 (년, 월, 일, 시, 분, 초)
pub fn local_parts(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    crate::s3::sigv4::utc_parts(secs + utc_offset_secs())
}

/// 이 PC의 UTC 기준 시차(초)
pub fn utc_offset_secs() -> i64 {
    i64::from(UTC_OFFSET_MIN.load(Ordering::Relaxed)) * 60
}

/// 지금 시각 (유닉스 초)
pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

/// 지금 시각 (이 PC 시간대)
fn local_now() -> (i64, u32, u32, u32, u32, u32) {
    local_parts(now_secs())
}

#[tauri::command]
pub async fn enable_ssh_log_writing(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    let mut manager = state.ssh_log_manager.lock().await;
    manager.enable_writing(&session_id);
    Ok(())
}
