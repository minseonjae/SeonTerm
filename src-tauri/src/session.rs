use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use tauri::Manager;
use uuid::Uuid;

use crate::AppState;

/// 파일을 쓴다. macOS·Linux에서는 본인만 읽을 수 있게(0600) 만든다 (비밀번호가 들어 있을 수 있음)
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        // mode()는 새로 만들 때만 적용되므로, 이미 있던 파일(예: 0644)도 0600으로 바꾼다
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(data)?;
        f.sync_all()
    }
    #[cfg(not(unix))]
    {
        use std::io::Write;
        let mut f = fs::File::create(path)?;
        f.write_all(data)?;
        f.sync_all()
    }
}

/// 임시 파일에 다 쓴 뒤 이름을 바꿔 교체한다 (쓰는 도중 앱이 꺼져도 원래 파일은 그대로 남음)
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    write_private(&tmp, data)?;
    fs::rename(&tmp, path)
}

/// 앱 설정 폴더 (<OS 설정 폴더>/seonterm).
/// 예전 이름(sunjterm) 폴더만 있으면 그 안의 파일을 새 폴더로 한 번 복사해 온다.
pub fn app_config_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("seonterm");
    let legacy = base.join("sunjterm");
    if !dir.exists() && legacy.is_dir() {
        if fs::create_dir_all(&dir).is_ok() {
            if let Ok(entries) = fs::read_dir(&legacy) {
                for e in entries.flatten() {
                    if e.path().is_file() {
                        let _ = fs::copy(e.path(), dir.join(e.file_name()));
                    }
                }
            }
        }
    }
    fs::create_dir_all(&dir).ok();
    dir
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub session_type: SessionType,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub order: u32,
    /// RDP 세션 전용 설정 (다른 종류에서는 무시)
    #[serde(default)]
    pub rdp: RdpOptions,
    /// SSH: 접속하면 서버의 tmux 세션에 붙기 (끊겨도 서버에서 작업 유지)
    #[serde(default)]
    pub tmux: bool,
    /// tmux 세션 이름 (비우면 "seonterm")
    #[serde(default)]
    pub tmux_session: String,
    /// 개인 키 파일 경로 (비우면 비밀번호 인증)
    #[serde(default)]
    pub key_path: String,
    /// 점프 호스트 "user@host:port" (비우면 직접 접속)
    #[serde(default)]
    pub jump_host: String,
    /// 점프 호스트 비밀번호 (SFTP·모니터링용, 비우면 세션 비밀번호 사용)
    #[serde(default)]
    pub jump_password: String,
    /// 사이드바 즐겨찾기
    #[serde(default)]
    pub favorite: bool,
    /// FTP 암호화: "" 또는 "none"(암호화 안 함), "explicit"(AUTH TLS), "implicit"(암묵적 TLS)
    #[serde(default)]
    pub ftp_security: String,
    /// FTP 액티브 모드 (기본은 패시브)
    #[serde(default)]
    pub ftp_active: bool,
    /// SSH 포트 포워딩 목록 (접속할 때 -L / -R / -D 로 적용)
    #[serde(default)]
    pub forwards: Vec<PortForward>,
    /// S3 리전 (비우면 us-east-1). Access Key ID는 username, Secret Access Key는 password에 저장한다
    #[serde(default)]
    pub s3_region: String,
    /// S3 엔드포인트 URL (비우면 AWS, 예: "https://minio.example.com:9000")
    #[serde(default)]
    pub s3_endpoint: String,
    /// S3 경로 방식 주소(https://host/bucket/key)를 강제로 쓸지
    #[serde(default)]
    pub s3_path_style: bool,
    /// S3 접속하면 바로 열 버킷 (비우면 버킷 목록)
    #[serde(default)]
    pub s3_bucket: String,
    /// AI 세션에서 켤 도구 ("claude", "codex"). 프로젝트 폴더는 host에 적는다 (검색·불러오기 등이 host를 본다).
    /// 이 버전이 모르는 도구도 버리지 않는다 (도구를 더한 새 버전의 파일을 읽을 수 있게)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool: String,
    /// AI 세션을 켤 때: ""(새 대화) | "pick"(지난 대화에서 고르기)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ai_start: String,
    /// AI 세션을 켤 때 원격 제어도 함께 켜기
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ai_remote: bool,
}

/// SSH 포트 포워딩 하나. 예전 세션 파일에는 없으므로 모든 필드에 기본값이 있다.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PortForward {
    /// "L"(로컬), "R"(원격), "D"(동적 SOCKS)
    pub kind: String,
    /// 묶을 주소 ("" = 기본값, 보통 localhost)
    pub bind: String,
    /// 듣는 포트
    pub port: u16,
    /// 목적지 호스트 (D는 "")
    pub dest_host: String,
    /// 목적지 포트 (D는 0)
    pub dest_port: u16,
}

/// RDP 접속 옵션. 예전 세션 파일에는 없으므로 모든 필드에 기본값이 있다.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RdpOptions {
    /// "fit"(창 크기에 맞춤) 또는 "1280x720" 같은 고정 해상도, "custom"
    pub resolution: String,
    pub width: u16,
    pub height: u16,
    /// Windows 도메인 (AD 계정)
    pub domain: String,
    pub wallpaper: bool,
    pub themes: bool,
    pub animations: bool,
    pub font_smoothing: bool,
    /// 느린 회선용: 손실 압축 허용 (화질 조금 낮추고 전송량 줄임)
    pub low_bandwidth: bool,
    /// 화면을 보내는 최대 횟수(초당). 30 / 40 / 60
    pub fps: u8,
    /// RemoteFX 코덱으로 받기 (서버가 지원하면 전송량·서버 부하가 줄어듦)
    pub remotefx: bool,
    /// 마우스 커서를 내 PC에서 그리기 (원격 화면에 그려 받지 않음 → 커서가 바로 따라옴)
    pub local_cursor: bool,
}

impl Default for RdpOptions {
    fn default() -> Self {
        Self {
            resolution: "fit".into(),
            width: 1600,
            height: 900,
            domain: String::new(),
            wallpaper: false,
            themes: true,
            animations: false,
            font_smoothing: true,
            low_bandwidth: false,
            fps: 30,
            remotefx: false,
            local_cursor: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    /// 상위 폴더 id (비어 있으면 최상위)
    #[serde(default)]
    pub parent: String,
    /// 같은 상위 폴더 안에서의 표시 순서 (0이면 이름순으로 뒤에)
    #[serde(default)]
    pub order: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub font_family: String,
    pub font_size: u8,
    #[serde(default)]
    pub enable_ssh_log: bool,
    #[serde(default)]
    pub ssh_log_directory: String,
    #[serde(default)]
    pub enable_sftp_log: bool,
    #[serde(default)]
    pub sftp_log_directory: String,
    #[serde(default)]
    pub ssh_log_filename_format: String,
    #[serde(default)]
    pub sftp_log_filename_format: String,
    #[serde(default = "default_language")]
    pub language: String,
    /// 터미널 출력의 ERROR/WARN/OK 등 키워드 색 강조
    #[serde(default)]
    pub highlight_keywords: bool,
    /// 다음 실행 때 열려 있던 탭 다시 열기 (기본 꺼짐: 켜 두면 다시 켤 때 탭이 모두 다시 접속함)
    #[serde(default)]
    pub restore_tabs: bool,
    /// "dark" | "light" | "system"
    #[serde(default = "default_theme")]
    pub theme: String,
    /// 탭 위치: "top" | "left" | "right" (모르는 값은 화면에서 위쪽으로 본다)
    #[serde(default = "default_tab_position")]
    pub tab_position: String,
    /// 사용자 지정 단축키 (동작 이름 → "Ctrl+Shift+N" 형식). 없으면 기본값
    #[serde(default)]
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// 터미널 출력 최대 줄 수 (화면에 남겨 두는 양)
    #[serde(default = "default_scrollback")]
    pub scrollback: u32,
    /// macOS: Option 키를 Meta로 (Option+B/F 단어 이동 등)
    #[serde(default)]
    pub mac_option_meta: bool,
    /// SFTP 탭에서 왼쪽에 내 PC 파일 함께 보기
    #[serde(default = "default_true")]
    pub sftp_local_pane: bool,
    /// 로컬 터미널 기본 셸 id (shells::list_shells의 id). 비어 있으면 OS 기본 셸
    #[serde(default)]
    pub default_shell: String,
    /// 창의 닫기 단추나 메뉴로 끌 때 물어보기 (키로 끌 때는 늘 묻는다. quit.rs)
    #[serde(default = "default_true")]
    pub confirm_close: bool,
}

fn default_scrollback() -> u32 {
    10000
}

fn default_language() -> String {
    "ko".to_string()
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "dark".to_string()
}

fn default_tab_position() -> String {
    "top".to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            font_family: "'JetBrains Mono', monospace".to_string(),
            font_size: 14,
            enable_ssh_log: false,
            ssh_log_directory: "".to_string(),
            enable_sftp_log: false,
            sftp_log_directory: "".to_string(),
            ssh_log_filename_format: "{T}_{A}_{U}_{Y}-{M}-{D}_{H}-{m}-{s}".to_string(),
            sftp_log_filename_format: "{T}_{A}_{U}_{Y}-{M}-{D}_{H}-{m}-{s}".to_string(),
            language: "ko".to_string(),
            highlight_keywords: false,
            restore_tabs: false,
            theme: default_theme(),
            tab_position: default_tab_position(),
            shortcuts: Default::default(),
            scrollback: default_scrollback(),
            mac_option_meta: false,
            sftp_local_pane: true,
            default_shell: String::new(),
            confirm_close: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub enum SessionType {
    #[default]
    SSH,
    SFTP,
    VNC,
    RDP,
    FTP,
    S3,
    AI,
}

#[derive(Debug)]
pub struct SessionStore {
    sessions: HashMap<String, Session>,
    folders: HashMap<String, Folder>,
    pub settings: AppSettings,
    file_path: PathBuf,
    /// AI 세션은 따로 저장한다. 0.2.1까지는 모르는 종류를 목록에서 빼고 저장해서,
    /// 같은 파일에 두면 예전 버전을 한 번 켜기만 해도(글자 크기만 바꿔도) 모두 지워진다
    ai_path: PathBuf,
    /// 마지막으로 읽거나 쓴 AI 세션. 바뀌지 않았으면 다시 쓰지 않는다
    /// (앱을 두 개 켰을 때, 글자 크기만 바꿔도 다른 앱에서 만든 AI 세션이 지워지지 않게)
    ai_saved: String,
    /// 시작할 때 파일을 다 읽지 못했으면 그 안내 (화면이 한 번 가져가서 알림)
    load_warning: Option<String>,
    /// 읽지도 백업하지도 못한 파일들 → 이번 실행에서는 저장하지 않는다 (빈 목록으로 원본을 덮어쓰지 않게)
    blocked: HashSet<PathBuf>,
}

/// sessions.json에 쓰는 모양
#[derive(Serialize)]
struct MainFile<'a> {
    sessions: HashMap<&'a String, &'a Session>,
    folders: &'a HashMap<String, Folder>,
    settings: &'a AppSettings,
}

/// 항목을 하나씩 읽는다. 하나가 깨졌다고 전체를 버리지 않는다
/// (예전에는 세션 하나만 잘못돼도 목록 전체가 빈 것으로 읽힌 뒤 그대로 저장돼 모두 사라졌음)
fn read_map<T: serde::de::DeserializeOwned>(v: Option<&serde_json::Value>, broken: &mut bool) -> HashMap<String, T> {
    let mut out = HashMap::new();
    if let Some(obj) = v.and_then(|v| v.as_object()) {
        for (k, item) in obj {
            match serde_json::from_value::<T>(item.clone()) {
                Ok(x) => {
                    out.insert(k.clone(), x);
                }
                Err(_) => *broken = true,
            }
        }
    }
    out
}

impl SessionStore {
    pub fn new() -> Self {
        let file_path = Self::get_config_path();
        let mut store = SessionStore {
            sessions: HashMap::new(),
            folders: HashMap::new(),
            settings: AppSettings::default(),
            ai_path: file_path.with_file_name("ai_sessions.json"),
            ai_saved: String::new(),
            file_path,
            load_warning: None,
            blocked: HashSet::new(),
        };
        store.load();
        store.load_ai();
        store
    }

    fn get_config_path() -> PathBuf {
        app_config_dir().join("sessions.json")
    }

    /// 파일을 읽는다. 없으면 None. JSON이 깨졌거나(저장 도중 꺼짐 등) 최상위가 객체가 아니면(null, [] 등) 원본을 백업해 두고 None.
    /// 백업이 있으므로 다음 저장이 원본을 덮어써도 데이터가 사라지지 않는다
    fn read_store(&mut self, path: &std::path::Path) -> Option<serde_json::Value> {
        if !path.exists() {
            return None;
        }
        let store = fs::read_to_string(path).ok().and_then(|data| serde_json::from_str::<serde_json::Value>(&data).ok()).filter(|v| v.is_object());
        if store.is_none() {
            self.backup_broken_file(path, true);
        }
        store
    }

    fn load(&mut self) {
        let path = self.file_path.clone();
        let Some(store) = self.read_store(&path) else {
            return;
        };
        let mut broken = false;
        if store.get("sessions").is_some_and(|s| s.is_object()) {
            self.sessions = read_map(store.get("sessions"), &mut broken);
        } else {
            // 폴더·설정이 없던 옛 형식: 최상위가 바로 세션 목록
            self.sessions = read_map(Some(&store), &mut broken);
        }
        self.folders = read_map(store.get("folders"), &mut broken);
        if let Some(settings) = store.get("settings") {
            match serde_json::from_value(settings.clone()) {
                Ok(x) => self.settings = x,
                Err(_) => broken = true,
            }
        }
        if broken {
            self.backup_broken_file(&path, false);
        }
    }

    /// AI 세션을 읽어 같은 목록에 넣는다 (화면과 폴더·즐겨찾기·내보내기는 한 목록으로 다룬다)
    fn load_ai(&mut self) {
        let path = self.ai_path.clone();
        let mut broken = false;
        if let Some(store) = self.read_store(&path) {
            self.sessions.extend(read_map(store.get("sessions"), &mut broken));
            if broken {
                self.backup_broken_file(&path, false);
            }
        } else {
            broken = path.exists();
        }
        self.ai_saved = self.ai_content();
        // 깨진 것을 백업해 두었으면 다음 저장 때 고쳐 쓴다 (그대로 두면 켤 때마다 같은 안내가 나온다)
        if broken && !self.blocked.contains(&path) {
            self.ai_saved = "broken".into();
        }
    }

    /// 읽지 못한 내용이 있는 파일을 "<이름>.broken-<시각>"으로 복사해 두고 안내를 남긴다.
    /// 내용이 같은 백업이 이미 있으면 새로 만들지 않는다 (실행할 때마다 백업이 늘어나지 않게)
    fn backup_broken_file(&mut self, path: &std::path::Path, whole: bool) {
        let file = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let prefix = format!("{file}.broken-");
        // 원본을 읽지 못했으면(다른 프로그램이 잠금 등) 내용을 비교할 수 없으므로 기존 백업을 찾지 않는다
        let original = fs::read(path).ok();
        let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let existing = original.as_ref().and_then(|original| {
            fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| {
                p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)) && fs::read(p).is_ok_and(|d| &d == original)
            })
        });
        let (backup, backed_up) = match existing {
            Some(p) => (p, true),
            None => {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = path.with_file_name(format!("{prefix}{secs}"));
                let ok = fs::copy(path, &backup).is_ok();
                (backup, ok)
            }
        };
        let what = if whole { "could not be read" } else { "had entries that could not be read" };
        let warning = if backed_up {
            format!("{file} {what}. The original was kept as {}", backup.display())
        } else if whole {
            // 백업도 못 했는데 빈 목록을 저장하면 세션이 모두 사라진다 → 이번 실행에서는 저장을 막는다
            self.blocked.insert(path.to_path_buf());
            format!("{file} {what} and could not be backed up. Nothing will be saved to it until SeonTerm is restarted, so the file is left untouched")
        } else {
            format!("{file} {what}, and the backup copy could not be made. Saving will drop those entries")
        };
        self.load_warning = Some(match self.load_warning.take() {
            Some(before) => format!("{before}\n{warning}"),
            None => warning,
        });
    }

    /// 시작할 때 남긴 안내를 꺼낸다 (한 번만)
    pub fn take_load_warning(&mut self) -> Option<String> {
        self.load_warning.take()
    }

    /// AI 세션 파일에 쓰는 글. AI 세션이 없으면 빈 글
    fn ai_content(&self) -> String {
        let ai: BTreeMap<_, _> = self.sessions.iter().filter(|(_, s)| s.session_type == SessionType::AI).collect();
        if ai.is_empty() {
            return String::new();
        }
        serde_json::to_string_pretty(&serde_json::json!({ "sessions": ai })).unwrap_or_default()
    }

    /// 지금 내용을 파일에 저장
    pub fn save(&mut self) -> Result<(), String> {
        let main = MainFile {
            sessions: self.sessions.iter().filter(|(_, s)| s.session_type != SessionType::AI).collect(),
            folders: &self.folders,
            settings: &self.settings,
        };
        let main = serde_json::to_string_pretty(&main).map_err(|e| e.to_string())?;
        self.write_store(&self.file_path, &main)?;
        let ai = self.ai_content();
        if ai != self.ai_saved {
            self.write_store(&self.ai_path, if ai.is_empty() { "{}" } else { &ai })?;
            self.ai_saved = ai;
        }
        Ok(())
    }

    fn write_store(&self, path: &std::path::Path, content: &str) -> Result<(), String> {
        if self.blocked.contains(path) {
            let file = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            return Err(format!("Not saved: {file} could not be read when SeonTerm started. Restart SeonTerm and try again"));
        }
        write_atomic(path, content.as_bytes()).map_err(|e| format!("Failed to save sessions: {}", e))
    }

    pub fn get_all(&self) -> Vec<Session> {
        let mut sessions: Vec<Session> = self.sessions.values().cloned().collect();
        sessions.sort_by_key(|s| s.order);
        sessions
    }

    pub fn add(&mut self, session: Session) -> Result<Session, String> {
        let before = self.sessions.get(&session.id).cloned();
        let session = self.insert_session(session);
        if let Err(e) = self.save() {
            // 저장하지 못한 것을 목록에 남기면, 다시 눌렀을 때 같은 세션이 둘이 되고 다른 저장까지 실패로 보인다
            match before {
                Some(old) => self.sessions.insert(session.id.clone(), old),
                None => self.sessions.remove(&session.id),
            };
            return Err(e);
        }
        Ok(session)
    }

    /// 저장하지 않고 넣기만 한다 (여러 개를 넣은 뒤 save로 한 번에 저장)
    pub fn insert_session(&mut self, mut session: Session) -> Session {
        if session.id.is_empty() {
            session.id = Uuid::new_v4().to_string();
        }
        // order가 0이면 다음 순서 번호 자동 할당
        if session.order == 0 {
            let max_order = self.sessions.values().map(|s| s.order).max().unwrap_or(0);
            session.order = max_order.saturating_add(1);
        }
        self.sessions.insert(session.id.clone(), session.clone());
        session
    }

    pub fn remove(&mut self, id: &str) -> Result<bool, String> {
        let removed = self.sessions.remove(id).is_some();
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    // Folders
    pub fn get_folders(&self) -> Vec<Folder> {
        self.folders.values().cloned().collect()
    }

    pub fn save_folder(&mut self, folder: Folder) -> Result<Folder, String> {
        let folder = self.insert_folder(folder);
        self.save()?;
        Ok(folder)
    }

    /// 저장하지 않고 넣기만 한다
    pub fn insert_folder(&mut self, mut folder: Folder) -> Folder {
        if folder.id.is_empty() {
            folder.id = Uuid::new_v4().to_string();
        }
        self.folders.insert(folder.id.clone(), folder.clone());
        folder
    }

    /// 같은 상위 폴더 안에서 이름이 같은 폴더의 id
    pub fn find_folder(&self, name: &str, parent: &str) -> Option<String> {
        self.folders.values().find(|f| f.name == name && f.parent == parent).map(|f| f.id.clone())
    }

    /// 폴더와 그 하위 폴더, 그 안의 세션을 모두 지운다
    /// 이 id들만 남긴다 (여러 개를 넣다가 저장하지 못했을 때 되돌리기)
    pub fn keep_only(&mut self, sessions: &HashSet<String>, folders: &HashSet<String>) {
        self.sessions.retain(|id, _| sessions.contains(id));
        self.folders.retain(|id, _| folders.contains(id));
    }

    pub fn delete_folder(&mut self, id: &str) -> Result<bool, String> {
        if !self.folders.contains_key(id) {
            return Ok(false);
        }
        let mut ids: HashSet<String> = HashSet::from([id.to_string()]);
        loop {
            let before = ids.len();
            for f in self.folders.values() {
                if ids.contains(&f.parent) {
                    ids.insert(f.id.clone());
                }
            }
            if ids.len() == before {
                break;
            }
        }
        self.folders.retain(|k, _| !ids.contains(k));
        self.sessions.retain(|_, s| !ids.contains(&s.folder));
        self.save()?;
        Ok(true)
    }

    // Settings
    pub fn get_settings(&self) -> AppSettings {
        self.settings.clone()
    }

    pub fn save_settings(&mut self, settings: AppSettings) -> Result<(), String> {
        self.settings = settings;
        self.save()
    }
}

#[tauri::command]
pub async fn get_settings(app: tauri::AppHandle) -> Result<AppSettings, String> {
    let state = app.state::<crate::AppState>();
    let store = state.session_store.lock().await;
    Ok(store.get_settings())
}

#[tauri::command]
pub async fn save_settings(app: tauri::AppHandle, settings: AppSettings) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    let mut store = state.session_store.lock().await;
    store.save_settings(settings)
}

#[tauri::command]
pub async fn get_sessions(state: tauri::State<'_, AppState>) -> Result<Vec<Session>, String> {
    let store = state.session_store.lock().await;
    Ok(store.get_all())
}

#[tauri::command]
pub async fn save_session(
    state: tauri::State<'_, AppState>,
    session: Session,
) -> Result<Session, String> {
    let mut store = state.session_store.lock().await;
    store.add(session)
}

/// 여러 세션을 넣고 파일은 한 번만 저장한다 (순서 바꾸기·일괄 생성·여러 개 이동)
#[tauri::command]
pub async fn save_sessions(state: tauri::State<'_, AppState>, sessions: Vec<Session>) -> Result<(), String> {
    let mut store = state.session_store.lock().await;
    for s in sessions {
        store.insert_session(s);
    }
    store.save()
}

/// 여러 세션을 지우고 파일은 한 번만 저장한다
#[tauri::command]
pub async fn delete_sessions(state: tauri::State<'_, AppState>, ids: Vec<String>) -> Result<(), String> {
    let mut store = state.session_store.lock().await;
    for id in &ids {
        store.sessions.remove(id);
    }
    store.save()
}

/// sessions.json을 다 읽지 못했을 때의 안내 (없으면 null)
#[tauri::command]
pub async fn take_load_warning(state: tauri::State<'_, AppState>) -> Result<Option<String>, String> {
    Ok(state.session_store.lock().await.take_load_warning())
}

#[tauri::command]
pub async fn delete_session(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let mut store = state.session_store.lock().await;
    store.remove(&id)
}

#[tauri::command]
pub async fn get_folders(state: tauri::State<'_, AppState>) -> Result<Vec<Folder>, String> {
    let store = state.session_store.lock().await;
    Ok(store.get_folders())
}

#[tauri::command]
pub async fn save_folder(
    state: tauri::State<'_, AppState>,
    folder: Folder,
) -> Result<Folder, String> {
    let mut store = state.session_store.lock().await;
    store.save_folder(folder)
}

#[tauri::command]
pub async fn delete_folder(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let mut store = state.session_store.lock().await;
    store.delete_folder(&id)
}
