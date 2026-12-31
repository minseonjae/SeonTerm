//! 세션 목록 내보내기 / 불러오기
//!
//! 내보내기 형식:
//! { "app": "SeonTerm", "format": 1, "exported_at": <unix초>,
//!   "include_passwords": bool, "folders": [Folder], "sessions": [Session] }
//!
//! 불러오기는 위 형식뿐 아니라 앱 데이터 파일(sessions.json: id → 객체 맵)도 받는다.
//! 기존 목록을 덮어쓰지 않고 합치며, 같은 세션은 건너뛴다.

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use crate::session::{Folder, Session, SessionStore};
use crate::AppState;

#[derive(Serialize)]
pub struct ImportResult {
    pub added: usize,
    pub skipped: usize,
    pub invalid: usize,
    pub folders_added: usize,
}

#[tauri::command]
pub async fn export_sessions(
    state: tauri::State<'_, AppState>,
    path: String,
    include_passwords: bool,
) -> Result<usize, String> {
    let store = state.session_store.lock().await;
    let mut folders = store.get_folders();
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    let sessions: Vec<Session> = store
        .get_all()
        .into_iter()
        .map(|mut s| {
            if !include_passwords {
                s.password.clear();
                s.jump_password.clear();
            }
            s
        })
        .collect();
    let count = sessions.len();

    let exported_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let doc = json!({
        "app": "SeonTerm",
        "format": 1,
        "exported_at": exported_at,
        "include_passwords": include_passwords,
        "folders": folders,
        "sessions": sessions,
    });
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    crate::session::write_private(std::path::Path::new(&path), text.as_bytes()).map_err(|e| format!("Failed to write {}: {}", path, e))?;
    Ok(count)
}

/// 배열이든 id→객체 맵이든 항목 목록으로 꺼낸다
fn items(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(m)) => m.values().cloned().collect(),
        _ => Vec::new(),
    }
}

/// 종류(AI는 도구까지)·이름·호스트·포트·사용자가 모두 같으면 같은 세션으로 보고 건너뛴다
pub fn key_of(s: &Session) -> (String, String, String, u16, String) {
    (format!("{:?}{}", s.session_type, s.tool), s.name.clone(), s.host.clone(), s.port, s.username.clone())
}

#[tauri::command]
pub async fn import_sessions(state: tauri::State<'_, AppState>, path: String) -> Result<ImportResult, String> {
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Failed to read {}: {}", path, e))?;
    let doc: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("Not a valid session file (JSON): {}", e))?;

    // 형식 판별: {sessions, folders} 또는 옛 형식(파일 전체가 id→세션 맵)
    let (raw_sessions, raw_folders) = if doc.get("sessions").is_some() {
        (items(doc.get("sessions")), items(doc.get("folders")))
    } else if doc.is_object() || doc.is_array() {
        (items(Some(&doc)), Vec::new())
    } else {
        return Err("Not a valid session file".into());
    };

    // 다 넣은 뒤 한 번만 저장한다
    state.session_store.lock().await.change(|store| merge(store, raw_sessions, raw_folders))
}

/// 파일에서 읽은 항목들을 목록에 합친다
fn merge(store: &mut SessionStore, raw_sessions: Vec<Value>, raw_folders: Vec<Value>) -> ImportResult {
    let mut result = ImportResult { added: 0, skipped: 0, invalid: 0, folders_added: 0 };

    // 폴더: 상위 폴더부터 차례로 처리. 같은 위치에 같은 이름이 있으면 재사용, 없으면 새로 만든다 (옛 id → 새 id)
    let mut pending: Vec<Folder> = raw_folders
        .into_iter()
        .filter_map(|raw| serde_json::from_value::<Folder>(raw).ok())
        // id가 빈 폴더는 건너뛴다: 넣으면 폴더가 없는(folder가 빈) 세션이 모두 그 폴더로 들어간다
        .filter(|f| !f.id.is_empty() && !f.name.trim().is_empty())
        .collect();
    let file_ids: HashSet<String> = pending.iter().map(|f| f.id.clone()).collect();
    let mut folder_map: HashMap<String, String> = HashMap::new();
    while !pending.is_empty() {
        let before = pending.len();
        let mut rest = Vec::new();
        for f in pending {
            // 상위 폴더가 파일 안에 있는데 아직 처리 전이면 다음 차례로
            if !f.parent.is_empty() && file_ids.contains(&f.parent) && !folder_map.contains_key(&f.parent) {
                rest.push(f);
                continue;
            }
            let parent = folder_map.get(&f.parent).cloned().unwrap_or_default();
            let name = f.name.trim().to_string();
            let new_id = match store.find_folder(&name, &parent) {
                Some(id) => id,
                None => {
                    result.folders_added += 1;
                    store.insert_folder(Folder { id: String::new(), name, parent, order: f.order }).id
                }
            };
            folder_map.insert(f.id, new_id);
        }
        // 순환 참조 등으로 더 진행이 안 되면 남은 폴더는 최상위로
        if rest.len() == before {
            for f in &mut rest {
                f.parent.clear();
            }
        }
        pending = rest;
    }

    let mut existing: HashSet<(String, String, String, u16, String)> = store.get_all().iter().map(key_of).collect();

    for raw in raw_sessions {
        let Ok(mut s) = serde_json::from_value::<Session>(raw) else {
            result.invalid += 1;
            continue;
        };
        if s.host.trim().is_empty() {
            result.invalid += 1;
            continue;
        }
        let key = key_of(&s);
        if existing.contains(&key) {
            result.skipped += 1;
            continue;
        }
        s.id = String::new(); // 새 id 발급 (기존 세션과 충돌 방지)
        s.order = 0; // 맨 뒤에 붙임
        s.folder = folder_map.get(&s.folder).cloned().unwrap_or_default();
        store.insert_session(s);
        existing.insert(key);
        result.added += 1;
    }
    result
}
