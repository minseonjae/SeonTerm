//! ~/.ssh/known_hosts 읽기와 고치기. 시스템 ssh(OpenSSH)와 같은 규칙으로 판단한다
//!
//! - 이름은 소문자로 견주고 `*`·`?`·`!`와 해시한 이름(`|1|…`)을 안다
//! - 같은 이름의 줄 가운데 하나라도 키가 같으면 아는 서버다. 종류가 다른 키만 적혀 있어도 "바뀜"이다
//! - `@revoked`로 적힌 키를 내미는 서버에는 접속하지 않는다. `@revoked`·`@cert-authority` 줄은 고치지 않는다

use hmac::{Hmac, KeyInit, Mac};
use russh::keys::ssh_key::known_hosts::HostPatterns;
use russh::keys::{parse_public_key_base64, Algorithm, HashAlg, PublicKey};
use serde::Serialize;
use sha1::Sha1;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 예전 키가 적힌 줄 (확인창에 보여 준다)
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SavedKey {
    pub file: PathBuf,
    /// 1부터. 주석과 빈 줄까지 센다
    pub line: usize,
    /// "ED25519", "RSA", "ECDSA"
    pub algo: String,
    pub fp: String,
    /// 와일드카드로 맞은 줄. 다른 서버도 쓰므로 고치지 않는다
    pub pattern: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Known,
    New,
    Changed(Vec<SavedKey>),
    Revoked,
}

/// 시스템 ssh가 기본으로 읽는 파일. 새 키는 앞의 파일에 적는다
pub fn default_files() -> Vec<PathBuf> {
    let ssh = dirs::home_dir().unwrap_or_default().join(".ssh");
    vec![ssh.join("known_hosts"), ssh.join("known_hosts2")]
}

/// known_hosts에 적는 이름: 22번 포트면 "host", 아니면 "[host]:port"
pub fn host_name(host: &str, port: u16) -> String {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']').to_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

/// "SHA256:…"
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// ssh가 화면에 적는 것과 같은 짧은 종류 이름
pub fn algo_label(key: &PublicKey) -> String {
    match key.algorithm() {
        Algorithm::Ed25519 => "ED25519".into(),
        Algorithm::Ecdsa { .. } => "ECDSA".into(),
        Algorithm::Rsa { .. } => "RSA".into(),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Marker {
    None,
    Ca,
    Revoked,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    No,
    Exact,
    Pattern,
}

struct Entry {
    marker: Marker,
    hosts: String,
    key: Option<PublicKey>,
}

/// 한 줄을 나눈다. 주석, 빈 줄, 모르는 표시(@…)는 None
fn parse(raw: &[u8]) -> Option<Entry> {
    const BLANK: [char; 2] = [' ', '\t'];
    let text = String::from_utf8_lossy(raw);
    let mut rest = text.trim_start_matches('\u{feff}').trim_matches([' ', '\t', '\r']);
    if rest.is_empty() || rest.starts_with('#') {
        return None;
    }
    let mut marker = Marker::None;
    if rest.starts_with('@') {
        let (name, after) = rest.split_once(BLANK)?;
        marker = match name {
            "@cert-authority" => Marker::Ca,
            "@revoked" => Marker::Revoked,
            _ => return None,
        };
        rest = after.trim_start_matches(BLANK);
        if rest.starts_with('@') {
            return None;
        }
    }
    let mut fields = rest.split(BLANK).filter(|f| !f.is_empty());
    let hosts = fields.next()?.to_string();
    // 적힌 종류와 키의 내용이 다르면 ssh처럼 못 쓰는 줄로 본다
    let algo = fields.next().unwrap_or("");
    let key = fields.next().and_then(|k| parse_public_key_base64(k).ok());
    let key = key.filter(|k| k.algorithm().as_str() == algo || (algo == "ssh-rsa" && k.algorithm().is_rsa()));
    Some(Entry { marker, hosts, key })
}

/// `*`와 `?`가 든 이름 견주기
fn glob(name: &[u8], pattern: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => glob(name, &pattern[1..]) || (!name.is_empty() && glob(&name[1..], pattern)),
        (Some(b'?'), Some(_)) => glob(&name[1..], &pattern[1..]),
        (Some(a), Some(b)) if a == b => glob(&name[1..], &pattern[1..]),
        _ => false,
    }
}

fn hit(hosts: &str, name: &str) -> Hit {
    if hosts.starts_with('|') {
        let Ok(HostPatterns::HashedName { salt, hash }) = hosts.parse() else { return Hit::No };
        let same = Hmac::<Sha1>::new_from_slice(&salt).is_ok_and(|mac| mac.chain_update(name).verify_slice(&hash).is_ok());
        return if same { Hit::Exact } else { Hit::No };
    }
    let mut found = Hit::No;
    for p in hosts.split(',') {
        let p = p.to_lowercase();
        if let Some(not) = p.strip_prefix('!') {
            if glob(name.as_bytes(), not.as_bytes()) {
                return Hit::No;
            }
        } else if p == name {
            found = Hit::Exact;
        } else if found == Hit::No && glob(name.as_bytes(), p.as_bytes()) {
            found = Hit::Pattern;
        }
    }
    found
}

/// 없는 파일은 빈 것으로 본다. 읽지 못하면 오류 (빈 것으로 넘기면 아는 서버가 "처음 보는 서버"로 보인다)
fn read(path: &Path) -> io::Result<Vec<u8>> {
    match std::fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        r => r,
    }
}

/// name으로 적힌 줄들을 서버가 내민 키와 견준다. offered: 그 키인가
pub fn state(files: &[PathBuf], name: &str, offered: impl Fn(&PublicKey) -> bool) -> io::Result<State> {
    let (mut old, mut known) = (vec![], false);
    for file in files {
        for (i, raw) in read(file)?.split(|b| *b == b'\n').enumerate() {
            let Some(entry) = parse(raw) else { continue };
            let Some(key) = entry.key else { continue };
            let hit = hit(&entry.hosts, name);
            if hit == Hit::No {
                continue;
            }
            match entry.marker {
                Marker::Revoked if offered(&key) => return Ok(State::Revoked),
                Marker::None if offered(&key) => known = true,
                Marker::None => old.push(SavedKey {
                    file: file.clone(),
                    line: i + 1,
                    algo: algo_label(&key),
                    fp: fingerprint(&key),
                    pattern: hit == Hit::Pattern,
                }),
                _ => {}
            }
        }
    }
    Ok(match (known, old.is_empty()) {
        (true, _) => State::Known,
        (_, true) => State::New,
        _ => State::Changed(old),
    })
}

/// 한 줄에 든 키의 지문
pub fn fingerprint_of_line(line: &str) -> Option<String> {
    parse(line.as_bytes())?.key.as_ref().map(fingerprint)
}

/// 읽고 고쳐 쓰는 동안 잡는다 (터미널과 SFTP에서 함께 바꿀 때 한쪽이 다른 쪽을 덮어쓰지 않게)
static LOCK: Mutex<()> = Mutex::new(());

/// name의 예전 줄을 지우고 new_line을 첫 파일에 넣는다. 돌려주는 것: 지우거나 고친 줄 수.
/// 이름을 여럿 적은 줄에서는 이 서버의 이름만 뺀다. 와일드카드가 든 줄은 다른 서버도 쓰므로 그대로 둔다
pub fn replace(files: &[PathBuf], name: &str, new_line: &str) -> io::Result<usize> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad known_hosts line");
    let new = parse(new_line.as_bytes()).filter(|e| e.marker == Marker::None).ok_or_else(bad)?;
    let key = new.key.ok_or_else(bad)?;
    // ssh 설정에 따라 새 줄에 "host,ip"로 적히기도 한다. 그러면 그 IP로 적힌 예전 키도 지운다
    let mut names = vec![name.to_string()];
    if !new.hosts.starts_with('|') {
        names.extend(new.hosts.split(',').map(str::to_lowercase));
    }
    let (mut removed, mut have) = (0, false);
    let mut out: Vec<(PathBuf, Vec<u8>, bool)> = vec![];
    for file in files {
        // 심볼릭 링크면 가리키는 실제 파일을 고친다 (링크 자리에 일반 파일을 바꿔 넣지 않게)
        let path = std::fs::canonicalize(file).unwrap_or_else(|_| file.clone());
        let data = read(&path)?;
        let (mut kept, before) = (Vec::with_capacity(data.len() + 256), removed);
        for raw in data.split_inclusive(|b| *b == b'\n') {
            let line = raw.strip_suffix(b"\n").unwrap_or(raw);
            let entry = parse(line).filter(|e| e.marker == Marker::None);
            let Some((hosts, saved)) = entry.and_then(|e| Some((e.hosts, e.key?))) else {
                kept.extend_from_slice(raw);
                continue;
            };
            if saved == key {
                have |= hit(&hosts, name) != Hit::No;
                kept.extend_from_slice(raw);
                continue;
            }
            if hosts.starts_with('|') {
                if names.iter().any(|n| hit(&hosts, n) == Hit::Exact) {
                    removed += 1;
                } else {
                    kept.extend_from_slice(raw);
                }
                continue;
            }
            let left: Vec<&str> = hosts.split(',').filter(|h| !names.contains(&h.to_lowercase())).collect();
            if hosts.contains(['*', '?', '!']) || left.len() == hosts.split(',').count() {
                kept.extend_from_slice(raw);
                continue;
            }
            removed += 1;
            if !left.is_empty() {
                let at = line.windows(hosts.len()).position(|w| w == hosts.as_bytes()).ok_or_else(bad)?;
                kept.extend_from_slice(&line[..at]);
                kept.extend_from_slice(left.join(",").as_bytes());
                kept.extend_from_slice(&raw[at + hosts.len()..]);
            }
        }
        out.push((path, kept, removed > before));
    }
    if !have {
        let (_, data, changed) = out.first_mut().ok_or_else(bad)?;
        if !data.is_empty() && !data.ends_with(b"\n") {
            data.push(b'\n');
        }
        data.extend_from_slice(new_line.trim().as_bytes());
        data.push(b'\n');
        *changed = true;
    }
    // 새 키가 들어가는 첫 파일부터 쓴다: 도중에 실패해도 새 키 없이 예전 줄만 지워지는 일이 없다
    for (path, data, _) in out.into_iter().filter(|(_, _, changed)| *changed) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if path.exists() {
            // ssh와 ssh-keygen -R처럼 고치기 전의 것을 known_hosts.old로 남긴다
            let mut old = path.clone().into_os_string();
            old.push(".old");
            let _ = std::fs::copy(&path, old);
        }
        crate::session::write_atomic(&path, &data)?;
    }
    Ok(removed)
}
