//! 서버의 신원 키가 바뀌어 시스템 ssh가 접속을 멈췄을 때, 사용자가 확인한 키로 known_hosts를 고친다
//!
//! ssh가 찍은 경고는 알아차리는 데만 쓴다. 서버의 배너나 끊는 메시지로 똑같은 글을 흉내 낼 수 있기 때문이다. 그래서
//!  - 경고에 적힌 이름이 이 세션의 서버(대상이나 점프)인지 시스템 ssh에게 묻고(ssh -G),
//!  - 새 키를 시스템 ssh로 직접 받아, 지문이 사용자가 화면에서 확인한 것과 같을 때만 바꾼다
//!
//! 예전 줄을 먼저 지우고 다시 접속하는 방법(ssh-keygen -R)은 쓰지 않는다. 다시 접속하지 못하면 "처음 보는 서버"로 남아
//! 다음에 정말 가로채는 것을 알아차리지 못하고, 사용자가 모르는 키를 묻지 않고 받는 설정이면 그대로 믿게 된다

use crate::known_hosts::{self, SavedKey, State};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

/// 접속 정보와, ssh의 경고에서 꺼낸 것 (src/lib/hostkey.ts)
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct KeyRequest {
    host: String,
    port: u16,
    username: String,
    jump_host: String,
    /// known_hosts에 적힌 이름. 사용자가 확인을 끈 설정(StrictHostKeyChecking=no)이면 경고에 없다
    name: String,
    /// "ED25519", "RSA", "ECDSA"
    algo: String,
    /// "SHA256:…"
    fp: String,
}

#[derive(Debug, Serialize)]
pub struct KeyInfo {
    server: String,
    /// 대상이 아니라 점프 서버의 키다
    jump: bool,
    /// 앞에 다른 서버가 있어 따로 붙어 볼 수 없다 → 탭 안에서 다시 접속하며 확인한다
    in_tab: bool,
    /// 이미 고쳐져 있다 (다른 탭이나 SFTP에서 바꿈)
    fixed: bool,
    old: Vec<SavedKey>,
    /// old 가운데 그대로 두는 줄 수 (와일드카드 줄, 시스템 파일의 줄)
    kept: usize,
}

/// 탭 안에서 확인할 때 쓰는 임시 known_hosts
#[derive(Serialize)]
pub struct KeyTemp {
    id: String,
    /// ssh에 더 줄 인자
    args: Vec<String>,
}

struct Hop {
    user: String,
    host: String,
    port: Option<u16>,
    /// 이 서버에 가기까지 거치는 서버들
    via: String,
    target: bool,
}

/// ssh가 알려 준 설정
struct Config {
    name: String,
    files: Vec<PathBuf>,
    system: Vec<PathBuf>,
    /// 다른 서버나 프록시 명령을 거친다
    proxied: bool,
    jump: String,
}

async fn ssh(args: Vec<String>, secs: u64) -> Option<Output> {
    let mut cmd = tokio::process::Command::new("ssh");
    cmd.args(args).stdin(Stdio::null()).kill_on_drop(true).env("SSH_ASKPASS_REQUIRE", "never");
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    tokio::time::timeout(Duration::from_secs(secs), cmd.output()).await.ok()?.ok()
}

impl Hop {
    fn args(&self) -> Vec<String> {
        let mut args = vec![];
        if let Some(port) = self.port {
            args.extend(["-p".into(), port.to_string()]);
        }
        if !self.user.is_empty() {
            args.extend(["-l".into(), self.user.clone()]);
        }
        if !self.via.is_empty() {
            args.extend(["-J".into(), self.via.clone()]);
        }
        args.extend(["--".into(), self.host.clone()]);
        args
    }
}

/// "a,user@b:22" → 앞에서부터 거치는 서버들
fn jumps(list: &str) -> Vec<Hop> {
    let items: Vec<&str> = list.split(',').map(str::trim).filter(|s| !s.is_empty() && *s != "none").collect();
    let hop = |(i, item): (usize, &&str)| {
        let (user, rest) = item.rsplit_once('@').unwrap_or(("", item));
        let bare_ipv6 = !rest.starts_with('[') && rest.matches(':').count() > 1;
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) if !bare_ipv6 && rest.starts_with('[') == h.ends_with(']') => (h, p.parse().ok()),
            _ => (rest, None),
        };
        Hop { user: user.into(), host: host.trim_matches(['[', ']']).into(), port, via: items[..i].join(","), target: false }
    };
    items.iter().enumerate().map(hop).collect()
}

/// ssh -G는 경로를 따옴표 없이 빈칸으로 이어 찍는다. 경로 안의 빈칸과 가리려고 다음 경로가 시작되는 모양일 때만 나눈다
fn paths(value: &str) -> Vec<PathBuf> {
    let starts = |s: &str| s.starts_with(['/', '~']) || s.as_bytes().get(1) == Some(&b':');
    let mut out: Vec<String> = vec![];
    for word in value.split(' ') {
        match out.last_mut() {
            Some(last) if !starts(word) => {
                last.push(' ');
                last.push_str(word);
            }
            _ => out.push(word.into()),
        }
    }
    let real = |p: &String| !matches!(p.as_str(), "" | "none" | "/dev/null" | "NUL");
    out.iter().filter(|p| real(p)).map(|p| crate::ssh_client::expand_home(p)).collect()
}

async fn config(hop: &Hop) -> Option<Config> {
    let mut args = vec!["-G".to_string()];
    args.extend(hop.args());
    let out = String::from_utf8_lossy(&ssh(args, 5).await?.stdout).into_owned();
    let get = |key: &str| out.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(' ')).unwrap_or("").trim().to_string();
    let (alias, jump) = (get("hostkeyalias"), get("proxyjump"));
    let set = |v: &str| !matches!(v, "" | "none");
    Some(Config {
        name: if alias.is_empty() { known_hosts::host_name(&get("hostname"), get("port").parse().ok()?) } else { alias.to_lowercase() },
        files: paths(&get("userknownhostsfile")),
        system: paths(&get("globalknownhostsfile")),
        proxied: !hop.via.is_empty() || set(&jump) || set(&get("proxycommand")),
        jump,
    })
}

/// 경고에 적힌 이름이 이 세션의 어느 서버인지 찾는다. 없으면 이 세션의 서버가 아니다 (흉내 낸 글 등)
async fn find(r: &KeyRequest) -> Result<(Hop, Config), String> {
    if [&r.host, &r.username, &r.jump_host].iter().any(|v| v.trim().starts_with('-')) {
        return Err("Invalid host".into());
    }
    let mut hops = jumps(&r.jump_host);
    hops.push(Hop {
        user: r.username.clone(),
        host: r.host.trim().trim_matches(['[', ']']).into(),
        port: Some(r.port),
        via: r.jump_host.replace(' ', ""),
        target: true,
    });
    let mut i = 0;
    while i < hops.len() {
        if let Some(c) = config(&hops[i]).await {
            // 이름이 없는 경고는 바로 붙는 서버의 것일 때만 믿는다
            let same = if r.name.is_empty() { hops[i].target && !c.proxied } else { c.name == r.name };
            if same {
                return Ok((hops.swap_remove(i), c));
            }
            if hops[i].target && hops[i].via.is_empty() {
                hops.extend(jumps(&c.jump)); // 점프 서버를 ~/.ssh/config에 적어 두었다
            }
        }
        i += 1;
    }
    Err("HOSTKEY_ELSEWHERE".into())
}

/// 확인창에 보여 줄 것을 모은다. 아무것도 바꾸지 않는다
#[tauri::command]
pub async fn host_key_info(request: KeyRequest) -> Result<KeyInfo, String> {
    let (hop, c) = find(&request).await?;
    let all: Vec<PathBuf> = c.files.iter().chain(&c.system).cloned().collect();
    let state = known_hosts::state(&all, &c.name, |k| known_hosts::fingerprint(k) == request.fp).map_err(|e| format!("known_hosts: {e}"))?;
    let old = match state {
        State::Changed(old) => old,
        State::Revoked => return Err("HOSTKEY_REVOKED".into()),
        State::Known | State::New => vec![],
    };
    if c.files.is_empty() {
        return Err("HOSTKEY_ELSEWHERE".into());
    }
    let kept = old.iter().filter(|o| o.pattern || c.system.contains(&o.file)).count();
    Ok(KeyInfo { server: c.name, jump: !hop.target, in_tab: c.proxied && hop.target, fixed: old.is_empty(), old, kept })
}

/// 저장돼 있는 키 (SFTP의 확인창에 보여 준다)
#[tauri::command]
pub fn host_key_saved(host: String, port: u16) -> Result<Vec<SavedKey>, String> {
    match known_hosts::state(&known_hosts::default_files(), &known_hosts::host_name(&host, port), |_| false) {
        Ok(State::Changed(old)) => Ok(old),
        Ok(_) => Ok(vec![]),
        Err(e) => Err(e.to_string()),
    }
}

fn temp_path(id: &str) -> Option<PathBuf> {
    uuid::Uuid::parse_str(id).ok()?;
    Some(std::env::temp_dir().join(format!("seonterm-hostkey-{id}")))
}

/// 임시 known_hosts 하나만 보게 하는 인자. 종류를 묶어 두지 않으면, RSA만 적혀 있던 서버가 이번에는 ED25519를 내밀어 지문이 달라진다
fn only(temp: &Path, algo: &str) -> Vec<String> {
    let path = temp.to_string_lossy().replace('\\', "/");
    let mut options = vec![format!("UserKnownHostsFile=\"{path}\""), format!("GlobalKnownHostsFile=\"{path}.none\"")];
    let algorithms = match algo {
        "ED25519" => "ssh-ed25519",
        "ECDSA" => "ecdsa-sha2-nistp256,ecdsa-sha2-nistp384,ecdsa-sha2-nistp521",
        "RSA" => "rsa-sha2-512,rsa-sha2-256,ssh-rsa",
        _ => "",
    };
    if !algorithms.is_empty() {
        options.push(format!("HostKeyAlgorithms={algorithms}"));
    }
    options.into_iter().flat_map(|o| ["-o".to_string(), o]).collect()
}

/// 탭 안에서 다시 접속하며 확인할 준비
#[tauri::command]
pub fn host_key_temp(algo: String) -> KeyTemp {
    let id = uuid::Uuid::new_v4().to_string();
    let mut args = only(&temp_path(&id).unwrap_or_default(), &algo);
    args.extend(["-o".into(), "StrictHostKeyChecking=ask".into()]);
    KeyTemp { id, args }
}

/// 로그인하지 않고 붙어, 지금 서버의 키를 임시 파일에 적게 한다. 이름의 모양과 해시 여부는 사용자의 ssh 설정을 따른다
async fn fetch(hop: &Hop, algo: &str, temp: &Path) {
    let mut args = only(temp, algo);
    let quiet = [
        "StrictHostKeyChecking=accept-new",
        "BatchMode=yes",
        "PreferredAuthentications=none",
        "PubkeyAuthentication=no",
        "UpdateHostKeys=no",
        "ControlPath=none",
        "LogLevel=ERROR",
        "ConnectTimeout=10",
    ];
    args.extend(quiet.iter().flat_map(|o| ["-o".to_string(), o.to_string()]));
    args.push("-T".into());
    args.extend(hop.args());
    let _ = ssh(args, 20).await; // 로그인하지 않으므로 늘 실패로 끝난다. 키가 적혔는지만 본다
}

/// 사용자가 확인한 키로 바꾼다. temp: 탭 안에서 확인했으면 그 임시 파일 (없으면 여기서 따로 붙어 받는다). 돌려주는 것: 지운 줄 수
#[tauri::command]
pub async fn host_key_replace(request: KeyRequest, temp: Option<String>) -> Result<usize, String> {
    let (hop, c) = find(&request).await?;
    let id = temp.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let path = temp_path(&id).ok_or("Invalid id")?;
    if temp.is_none() {
        fetch(&hop, &request.algo, &path).await;
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return Err("HOSTKEY_NO_ANSWER".into());
    }
    let fp = known_hosts::fingerprint_of_line(line).unwrap_or_default();
    if fp != request.fp {
        return Err(format!("HOSTKEY_DIFFERENT|{fp}"));
    }
    let file = c.files.first().map(|f| f.display().to_string()).unwrap_or_default();
    known_hosts::replace(&c.files, &c.name, line).map_err(|e| format!("{file}: {e}"))
}
