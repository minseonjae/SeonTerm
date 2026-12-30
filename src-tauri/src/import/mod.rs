//! 다른 앱의 세션 가져오기: OpenSSH 설정, PuTTY·KiTTY, MobaXterm
//!
//! 비밀번호는 읽지 않고, 파일에 적힌 명령은 실행하지 않는다. 찾은 것을 화면에 먼저 보여 주고(import_find, import_read) 고른 것만 넣는다(import_add)

mod found;
mod moba;
mod putty;
mod ssh_config;
mod text;

use crate::session::{Folder, PortForward, Session, SessionStore, SessionType};
use crate::transfer::{key_of, ImportResult};
use crate::AppState;
use found::Found;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub struct Source {
    /// "ssh" | "putty" | "kitty" | "moba"
    app: &'static str,
    /// 읽은 파일. 레지스트리면 빈 글
    place: String,
    items: Vec<Item>,
    /// 찾지 못한 Include 파일
    missing: Vec<String>,
    bad_lines: usize,
    /// 가져오지 않은 저장된 비밀번호 수
    secrets: usize,
}

#[derive(Serialize)]
struct Item {
    session: Session,
    folder: Vec<String>,
    kind: String,
    aliases: Vec<String>,
    notes: Vec<(&'static str, String)>,
    blocked: Option<(&'static str, String)>,
    /// 이름까지 같은 세션이 이미 있다
    have: bool,
    /// 이름만 다르고 주소가 같은 세션이 있으면 그 이름
    same: String,
    checked: bool,
}

/// 화면이 고른 것
#[derive(Deserialize)]
pub struct Picked {
    session: Session,
    folder: Vec<String>,
}

const MAX_SIZE: u64 = 16 << 20;

fn env(korean: bool) -> ssh_config::Env {
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    ssh_config::Env { home: dirs::home_dir().unwrap_or_default(), user, var: |name| std::env::var(name).ok(), korean }
}

fn default_config() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".ssh").join("config")
}

fn source(app: &'static str, place: String, found: Vec<Found>) -> Source {
    let item = |f: Found| {
        let blocked = f.blocked.is_some();
        let session_type = match f.session_type {
            Some("SFTP") => SessionType::SFTP,
            Some("FTP") => SessionType::FTP,
            Some("RDP") => SessionType::RDP,
            Some("VNC") => SessionType::VNC,
            Some("S3") => SessionType::S3,
            _ => SessionType::SSH,
        };
        let kind = match (&f.blocked, f.kind.is_empty()) {
            (Some(("protocol", name)), _) => name.clone(),
            (_, true) => "SSH".into(),
            _ => f.kind.clone(),
        };
        let forwards = f.forwards.iter().map(|w| PortForward {
            kind: w.kind.to_string(),
            bind: w.bind.clone(),
            port: w.port,
            dest_host: w.dest_host.clone(),
            dest_port: w.dest_port,
        });
        let mut session = Session {
            name: f.name,
            session_type,
            host: f.host,
            port: f.port,
            username: f.username,
            key_path: f.key_path,
            jump_host: f.jump_host,
            forwards: forwards.collect(),
            ftp_security: f.ftp_security,
            ftp_active: f.ftp_active,
            ..Default::default()
        };
        session.rdp.domain = f.domain;
        // SSH 설정의 GitHub 같은 항목은 터미널로 쓸 일이 없어 골라 두지 않는다
        let checked = !blocked && session.username != "git";
        Item { session, folder: f.folder, kind, aliases: f.aliases, notes: f.notes, blocked: f.blocked, have: false, same: String::new(), checked }
    };
    Source { app, place, items: found.into_iter().map(item).collect(), missing: vec![], bad_lines: 0, secrets: 0 }
}

fn from_ssh(path: &Path, korean: bool) -> std::io::Result<Source> {
    let same = |a: &Path, b: &Path| std::fs::canonicalize(a).ok().is_some_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b));
    let config = ssh_config::Config::read(path, same(path, &default_config()), env(korean))?;
    let mut s = source("ssh", path.display().to_string(), config.sessions());
    s.bad_lines = config.bad_lines;
    s.missing = config.missing;
    Ok(s)
}

fn from_putty(place: &str, saved: BTreeMap<&'static str, Vec<putty::Saved>>) -> Vec<Source> {
    let app = |name: &str| if name == "KiTTY" { "kitty" } else { "putty" };
    saved.iter().map(|(name, all)| source(app(name), place.to_string(), putty::sessions(all))).collect()
}

/// 이 PC의 특별한 폴더 (MobaXterm은 키 경로를 _MyDocuments_ 같은 낱말로 적는다)
fn places() -> moba::Places {
    let text = |p: Option<PathBuf>| p.unwrap_or_default().display().to_string();
    moba::Places {
        home: text(dirs::home_dir()),
        documents: text(dirs::document_dir()),
        desktop: text(dirs::desktop_dir()),
        appdata: text(dirs::config_dir()),
        drive: std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()),
    }
}

/// MobaXterm 파일이 아니면 None
fn from_moba(path: &Path, bytes: &[u8], korean: bool) -> Option<Source> {
    let page = text::default_page(&[if korean { "ko" } else { "en" }]);
    let parsed = moba::parse(&text::decode(bytes, None, page).text);
    if !parsed.recognized {
        return None;
    }
    let here = places();
    let mut found = parsed.items;
    for f in found.iter_mut().filter(|f| !f.key_path.is_empty() && f.blocked.is_none()) {
        f.key_path = moba::key_file(&f.key_path, &here, cfg!(windows));
        let file = crate::ssh_client::expand_home(&f.key_path);
        f.check_key(&file, false);
    }
    let mut s = source("moba", path.display().to_string(), found);
    s.secrets = parsed.secrets;
    Some(s)
}

/// 이미 있는 세션을 표시한다
fn mark(sources: &mut [Source], store: &SessionStore) {
    let all = store.get_all();
    let have: HashSet<_> = all.iter().map(key_of).collect();
    let address = |s: &Session| (format!("{:?}", s.session_type), s.host.to_lowercase(), s.port, s.username.clone());
    for item in sources.iter_mut().flat_map(|s| &mut s.items) {
        item.have = have.contains(&key_of(&item.session));
        let same = all.iter().find(|s| !item.have && item.blocked.is_none() && address(s) == address(&item.session));
        item.same = same.map(|s| s.name.clone()).unwrap_or_default();
        item.checked &= !item.have && item.same.is_empty();
    }
}

async fn finish(state: &AppState, read: impl FnOnce(bool) -> Result<Vec<Source>, String> + Send + 'static) -> Result<Vec<Source>, String> {
    let korean = state.session_store.lock().await.settings.language != "en";
    let mut sources = tauri::async_runtime::spawn_blocking(move || read(korean)).await.map_err(|e| e.to_string())??;
    mark(&mut sources, &*state.session_store.lock().await);
    Ok(sources)
}

/// 이 PC에서 찾을 수 있는 것: ~/.ssh/config, Windows는 설치된 PuTTY·KiTTY·MobaXterm, 그 밖에는 PuTTY 유닉스판
#[tauri::command]
pub async fn import_find(state: tauri::State<'_, AppState>) -> Result<Vec<Source>, String> {
    finish(&state, |korean| {
        let mut out: Vec<Source> = from_ssh(&default_config(), korean).into_iter().collect();
        #[cfg(windows)]
        {
            out.extend(from_putty("", putty::from_registry(korean)));
            let ini = |dir: Option<PathBuf>| dir.map(|d| d.join("MobaXterm").join("MobaXterm.ini"));
            for path in [ini(dirs::config_dir()), ini(dirs::document_dir())].into_iter().flatten() {
                if let Some(s) = read_file(&path).ok().and_then(|bytes| from_moba(&path, &bytes, korean)) {
                    out.push(s);
                    break;
                }
            }
        }
        #[cfg(not(windows))]
        {
            let home = dirs::home_dir().unwrap_or_default();
            let dir = [".config/putty/sessions", ".putty/sessions"].iter().map(|d| home.join(d)).find(|d| d.is_dir());
            if let Some(dir) = dir {
                let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
                files.sort();
                let read = |p: &PathBuf| Some(putty::from_unix_file(&p.file_name()?.to_string_lossy(), &text::decode_file(&read_file(p).ok()?, korean), korean));
                out.extend(from_putty(&dir.display().to_string(), BTreeMap::from([("PuTTY", files.iter().filter_map(read).collect())])));
            }
        }
        out.retain(|s| !s.items.is_empty());
        Ok(out)
    })
    .await
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_SIZE {
        return Err("IMPORT_UNKNOWN".into());
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// 고른 파일을 읽는다. 어느 앱의 것인지는 확장자가 아니라 내용으로 안다
#[tauri::command]
pub async fn import_read(state: tauri::State<'_, AppState>, path: String) -> Result<Vec<Source>, String> {
    finish(&state, move |korean| {
        let path = PathBuf::from(path);
        let bytes = read_file(&path)?;
        let text = text::decode_file(&bytes, korean);
        let head = text.trim_start_matches('\u{feff}').trim_start();
        let out = if head.starts_with("Windows Registry Editor") || head.starts_with("REGEDIT") {
            from_putty(&path.display().to_string(), putty::from_reg(&text, korean))
        } else if let Some(s) = from_moba(&path, &bytes, korean) {
            vec![s]
        } else {
            from_ssh(&path, korean).into_iter().collect()
        };
        if out.iter().all(|s| s.items.is_empty()) {
            return Err("IMPORT_UNKNOWN".into());
        }
        Ok(out)
    })
    .await
}

/// 고른 세션을 넣는다. into: 넣을 폴더 id (비면 맨 위), new_folder: 그 자리에 새로 만들 폴더 이름 (비면 만들지 않음)
#[tauri::command]
pub async fn import_add(state: tauri::State<'_, AppState>, items: Vec<Picked>, into: String, new_folder: String) -> Result<ImportResult, String> {
    let mut store = state.session_store.lock().await;
    let mut result = ImportResult { added: 0, skipped: 0, invalid: 0, folders_added: 0 };
    let before: (HashSet<String>, HashSet<String>) = (store.get_all().into_iter().map(|s| s.id).collect(), store.get_folders().into_iter().map(|f| f.id).collect());
    let into = if before.1.contains(&into) { into } else { String::new() }; // 그사이 지운 폴더
    let mut have: HashSet<_> = store.get_all().iter().map(key_of).collect();
    for Picked { mut session, folder } in items {
        // 화면이 보여 준 뒤에 다른 곳에서 같은 것을 넣었을 수 있다
        if !have.insert(key_of(&session)) {
            result.skipped += 1;
            continue;
        }
        let mut at = into.clone();
        for name in std::iter::once(&new_folder).chain(&folder).map(|n| n.trim()).filter(|n| !n.is_empty()) {
            at = store.find_folder(name, &at).unwrap_or_else(|| {
                result.folders_added += 1;
                store.insert_folder(Folder { id: String::new(), name: name.to_string(), parent: at.clone(), order: 0 }).id
            });
        }
        session.id = String::new();
        session.order = 0;
        session.folder = at;
        store.insert_session(session);
        result.added += 1;
    }
    if let Err(e) = store.save() {
        // 저장하지 못했으면 넣기 전으로 되돌린다 (남겨 두면 다음에 다른 것을 저장할 때 함께 들어간다)
        store.keep_only(&before.0, &before.1);
        return Err(e);
    }
    Ok(result)
}

/// 점프 호스트 칸에 적힌 것 → 실제로 거치는 서버들. ~/.ssh/config의 이름이면 그 설정의 주소·사용자·포트·키를 쓴다.
/// 시스템 ssh는 스스로 풀지만 파일 전송과 모니터링(russh)은 모른다. 풀 수 없으면 None
pub fn jump_hops(spec: &str) -> Option<Vec<ssh_config::Hop>> {
    let config = ssh_config::Config::read(&default_config(), true, env(true)).ok();
    config.and_then(|c| c.hops(spec, "")).or_else(|| spec.split(',').map(ssh_config::parse_hop).collect())
}
