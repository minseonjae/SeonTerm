//! MobaXterm의 세션 읽기: 내보낸 .mxtsessions, 하나만 저장한 .moba, 설정 파일 MobaXterm.ini, 설정 내보내기 .mobaconf(암호를 걸지 않은 것).
//!
//! 제작사가 공개한 형식 설명은 없다. 자리는 MobaXterm에 들어 있는 ServersListToMxtSessions.sh, 서로 관계없는 여러 프로그램,
//! 실제 파일들을 견주어 정했다.
//!
//! 이름= <끝날 때 안내>#<아이콘>#<접속>#<터미널>#<여는 방식>#<메모>#<탭 색>   (접속 뒤의 묶음은 없을 수 있다)
//! 접속은 '%'로 나뉘고 0번이 종류다. 아이콘 번호는 사용자가 바꿀 수 있어서 보지 않는다.
//!
//! 비밀번호는 다른 구역([Passwords], [Credentials])에 암호화되어 있고 읽지 않는다. [Credentials]에서는 사용자 이름만 꺼낸다.

use super::found::{clean, jump_text, safe_host, safe_user, Found};
use std::collections::HashMap;

/// 종류 번호 (0부터)
const KINDS: [&str; 15] =
    ["SSH", "Telnet", "Rsh", "XDMCP", "RDP", "VNC", "FTP", "SFTP", "Serial", "File", "Shell", "Browser", "Mosh", "S3", "WSL"];

#[derive(Debug, Default)]
pub struct Parsed {
    pub items: Vec<Found>,
    /// [Bookmarks] 구역이나 세션 줄이 하나라도 있었는가. 없으면 MobaXterm 파일이 아니다
    pub recognized: bool,
    /// 저장된 비밀번호·로그인의 수 (값은 보지 않고 세기만 한다)
    pub secrets: usize,
}

/// 같은 파일의 다른 구역에서 얻은 것
#[derive(Default)]
struct Env {
    /// [SSH]의 DefaultLoginName = 사용자 칸 "<default>"의 뜻
    default_user: String,
    /// [Credentials]의 이름(소문자) → 사용자 이름
    logins: HashMap<String, String>,
}

/// 칸 안에서 구분 글자로 읽히지 않게 바꿔 적은 낱말을 되돌린다. 한 번만 훑는다 (되돌린 글자를 다시 해석하지 않는다)
fn unescape(s: &str) -> String {
    const WORDS: [(&str, char); 6] = [("PERCENT", '%'), ("DIEZE", '#'), ("PTVIRG", ';'), ("DBLQUO", '"'), ("PIPE", '|'), ("EQUAL", '=')];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("__") {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match WORDS.iter().find_map(|(w, c)| rest[2..].strip_prefix(w)?.strip_prefix("__").map(|after| (after, *c))) {
            Some((after, c)) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('_');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// 서버 이름 칸이 비었거나 숫자(켬/끔 값)뿐인가. 게이트웨이가 없어도 포트 22는 적혀 있고, 칸이 하나 밀린 줄에는 -1이 온다
fn blank(h: &str) -> bool {
    h.strip_prefix('-').unwrap_or(h).bytes().all(|b| b.is_ascii_digit())
}

/// [2001:db8::1] → 2001:db8::1
fn bare(h: &str) -> &str {
    h.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(h)
}

/// 주소 칸에 "user@host"를 통째로 적은 세션이 흔하다. 마지막 @에서 나눈다
fn split_at(host: &str) -> (&str, &str) {
    match host.rsplit_once('@') {
        Some((u, h)) if !u.is_empty() && !h.is_empty() => (u, h),
        _ => ("", host),
    }
}

/// 비었거나 0, -1이면 기본 포트. 쓸 수 없는 값이면 기본 포트와 그 값
fn port_of(raw: &str, default: u16) -> (u16, Option<String>) {
    if matches!(raw, "" | "0" | "-1") {
        return (default, None);
    }
    let digits = raw.len() <= 5 && raw.bytes().all(|b| b.is_ascii_digit());
    match raw.parse::<u16>() {
        Ok(n) if digits && n > 0 => (n, None),
        _ => (default, Some(raw.to_string())),
    }
}

/// 저장된 로그인의 이름이 그대로 계정 이름으로 쓸 만한가 (root, ec2-user, CORP\hong)
fn like_account(s: &str) -> bool {
    let word = |v: &str| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let user = match s.split_once('\\') {
        Some((domain, user)) if word(domain) => user,
        Some(_) => return false,
        None => s,
    };
    word(user) && user.len() <= 64 && user.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
}

/// 사용자 칸 → 사용자 이름. "[이름]"은 MobaXterm에 저장된 로그인을 가리키고, 24.2부터는 "svc_[이름]"처럼 섞어 쓸 수도 있다
fn user_of(raw: &str, env: &Env) -> (String, Option<(&'static str, String)>) {
    if raw.eq_ignore_ascii_case("<default>") {
        return (env.default_user.clone(), None);
    }
    let mut out = String::new();
    let mut note = None;
    let mut rest = raw;
    while let Some((before, name, after)) = bracket(rest) {
        let id = name.trim();
        if let Some(user) = env.logins.get(&id.to_lowercase()) {
            out.push_str(before);
            out.push_str(user);
        } else if raw.len() == name.len() + 2 && like_account(id) {
            out = id.to_string();
            note = Some(("login_guess", id.to_string()));
        } else {
            return (String::new(), Some(("login_unknown", raw.to_string())));
        }
        rest = after;
    }
    (out + rest, note)
}

/// 처음 나오는 "[이름]" (안에 괄호가 없는 것)을 앞, 이름, 뒤로 나눈다
fn bracket(s: &str) -> Option<(&str, &str, &str)> {
    let open = s.find('[')?;
    let inner = &s[open + 1..];
    let end = inner.find(['[', ']'])?;
    inner[end..].starts_with(']').then(|| (&s[..open], &inner[..end], &inner[end + 1..]))
}

/// SSH 게이트웨이 → ("user@host:port,…", 알릴 것). 설정이 없으면 빈 글, 옮길 수 없으면 Err(그 값)
fn gateways(f: &[&str], at: [usize; 4], env: &Env) -> Result<(String, Vec<(&'static str, String)>), String> {
    // 여러 단계면 주소·포트·사용자·키가 저마다 __PIPE__로 이어진 목록이다
    let list = |i: usize| -> Vec<String> { f.get(i).unwrap_or(&"").split("__PIPE__").map(|s| unescape(s).trim().to_string()).collect() };
    let [hosts, ports, users, keys] = at.map(list);
    let pick = |v: &[String], i: usize| v.get(i).cloned().unwrap_or_default();
    let mut notes = Vec::new();
    if hosts.iter().all(|h| blank(h)) {
        return Ok((String::new(), notes));
    }
    let mut hops = Vec::new();
    for (i, raw) in hosts.iter().enumerate() {
        let (in_user, host) = split_at(raw);
        let host = bare(host);
        let (set, note) = user_of(&pick(&users, i), env);
        let user = if set.is_empty() { in_user.to_string() } else { set };
        let (port, bad) = port_of(&pick(&ports, i), 22);
        let Some(hop) = jump_text(&user, host, Some(port)) else {
            return Err(if user.is_empty() { raw.clone() } else { format!("{user}@{raw}") });
        };
        notes.extend(bad.map(|v| ("bad_port", v)));
        notes.extend(note);
        if user.is_empty() {
            notes.push(("jump_user", host.to_string()));
        }
        if !pick(&keys, i).is_empty() {
            notes.push(("jump_key", pick(&keys, i)));
        }
        hops.push(hop);
    }
    if hops.len() > 1 {
        notes.push(("jump_multi", hops.len().to_string()));
    }
    Ok((hops.join(","), notes))
}

fn session(name: &str, value: Option<&str>, folder: &[String], line: usize, env: &Env) -> Found {
    let mut it = Found { line, name: clean(&unescape(name)), folder: folder.to_vec(), ..Default::default() };
    // 가져올 수 없는 것: 이름과 주소만 남기고 까닭을 적는다
    let stop = |it: Found, why: &'static str, v: String| Found {
        line: it.line,
        name: if it.name.is_empty() { it.host.clone() } else { it.name },
        kind: it.kind,
        folder: it.folder,
        host: it.host,
        blocked: Some((why, v)),
        ..Default::default()
    };
    let number = |s: &str| s.trim().bytes().all(|b| b.is_ascii_digit()) && !s.trim().is_empty();
    let groups: Vec<&str> = value.unwrap_or_default().split('#').collect();
    let f: Vec<&str> = groups.get(2).unwrap_or(&"").split('%').collect();
    if groups.len() < 3 || !number(groups[1]) || !number(f[0]) {
        return stop(it, "broken", String::new());
    }
    let get = |i: usize| unescape(f.get(i).unwrap_or(&"")).trim().to_string();
    let on = |i: usize| matches!(get(i).as_str(), "-1" | "1");
    let num = f[0].trim();
    it.kind = num.parse::<usize>().ok().and_then(|n| KINDS.get(n)).map_or_else(|| format!("#{num}"), |k| k.to_string());

    // 종류마다 다른 자리. 사용자는 3 (VNC는 12), 게이트웨이는 [주소, 포트, 사용자, 키]
    let (kind, default_port, gateway, proxy): (&'static str, u16, Option<[usize; 4]>, Option<usize>) = match it.kind.as_str() {
        "SSH" => ("SSH", 22, Some([8, 9, 10, 15]), Some(19)),
        "SFTP" => ("SFTP", 22, None, Some(10)),
        "FTP" => ("FTP", 21, None, Some(9)),
        "RDP" => ("RDP", 3389, Some([13, 14, 15, 18]), None),
        "VNC" => ("VNC", 5900, Some([5, 6, 7, 8]), Some(13)),
        "S3" => {
            // MobaXterm의 S3 창에는 Access Key ID 칸 하나뿐이다
            let id = get(1);
            if !(16..=128).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
                return stop(it, "s3_key", String::new());
            }
            if it.name.is_empty() {
                it.name = id.clone();
            }
            return Found { session_type: Some("S3"), host: "s3.amazonaws.com".into(), port: 443, username: id, notes: vec![("s3_secret", String::new())], ..it };
        }
        _ => {
            it.host = clean(&get(1));
            let kind = it.kind.clone();
            return stop(it, "protocol", kind);
        }
    };

    let address = get(1);
    let (in_user, host) = split_at(&address);
    it.host = bare(host).to_string();
    if it.host.is_empty() {
        return stop(it, "no_host", String::new());
    }
    if !safe_host(&it.host) {
        it.host = clean(&it.host);
        let host = it.host.clone();
        return stop(it, "bad_host", host);
    }
    let (user, note) = if kind == "VNC" { (get(12), None) } else { user_of(&get(3), env) };
    it.username = clean(&user);
    if it.username.is_empty() {
        it.username = in_user.to_string();
    }
    it.notes.extend(note);

    let mut default_port = default_port;
    if kind == "FTP" {
        // FTPS(6)와 암묵적(14) 칸의 자리는 MobaXterm 창의 항목 순서로 짐작한 것이다.
        // 그래서 두 칸이 함께 켜졌거나 포트가 990일 때만 암묵적으로 본다
        let security = if get(2) == "990" || (on(6) && on(14)) {
            default_port = 990;
            "implicit"
        } else if on(6) {
            "explicit"
        } else {
            "none"
        };
        it.ftp_security = security.into();
        it.ftp_active = get(4) == "0";
        if security != "none" {
            it.notes.push(("tls", security.into()));
        }
    }
    let (port, bad) = port_of(&get(2), default_port);
    it.port = port;
    it.notes.extend(bad.map(|v| ("bad_port", v)));

    if let Some(at) = gateway {
        match gateways(&f, at, env) {
            // 게이트웨이를 빼고 바로 접속하면 같은 사설 주소의 다른 서버로 갈 수 있다. 그래서 빼고 가져오지 않는다
            Err(v) => return stop(it, if kind == "SSH" { "jump_bad" } else { "gateway" }, v),
            Ok((jump, _)) if kind != "SSH" && !jump.is_empty() => return stop(it, "gateway", jump),
            Ok((jump, notes)) if kind == "SSH" => {
                it.jump_host = jump;
                it.notes.extend(notes);
            }
            Ok(_) => {}
        }
    }
    if kind == "RDP" {
        if !blank(&get(20)) {
            return stop(it, "rd_gateway", get(20));
        }
        if let Some((domain, user)) = it.username.clone().split_once('\\').filter(|(_, u)| !u.is_empty()) {
            it.domain = if domain == "." { String::new() } else { domain.to_string() };
            it.username = user.to_string();
        }
    }
    if kind == "SSH" {
        if !safe_user(&it.username) {
            it.notes.push(("bad_user", it.username.clone()));
        }
        if !get(7).is_empty() {
            it.notes.push(("command", get(7)));
        }
        it.key_path = get(14);
    }
    if kind == "SFTP" {
        it.key_path = get(9);
    }
    if let Some(p) = proxy.filter(|p| !matches!(get(*p).as_str(), "" | "0")) {
        it.notes.push(("proxy", get(p + 1)));
    }
    if it.name.is_empty() {
        it.name = it.host.clone();
    }
    it.session_type = Some(kind);
    it
}

/// 이름과 값을 나눈다: 이름에 "="가 그대로 들어 있어도 되게, 뒤에 "#"이 "="보다 먼저 오는 첫 "="를 찾는다
fn split_line(line: &str) -> Option<(&str, &str)> {
    line.match_indices('=').map(|(i, _)| (&line[..i], &line[i + 1..])).find(|(_, v)| v.find('#').is_some_and(|h| !v[..h].contains('=')))
}

/// "#숫자#숫자%…"가 들어 있는가 (다른 형식의 파일을 MobaXterm으로 잘못 보지 않게)
fn looks_like_session(v: &str) -> bool {
    let p: Vec<&str> = v.split('#').collect();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (2..p.len()).any(|i| {
        let (kind, more) = p[i].split_once('%').map_or((p[i], false), |(k, _)| (k, true));
        digits(p[i - 1]) && digits(kind) && (more || i + 1 == p.len())
    })
}

pub fn parse(text: &str) -> Parsed {
    let mut out = Parsed::default();
    let mut env = Env::default();
    // 구역 이름이 없는 앞부분도 세션으로 본다: .moba 파일은 구역 없이 세션 한 줄뿐이다
    let mut section = String::new();
    let mut blocks: Vec<(String, Vec<(&str, Option<&str>, usize)>)> = vec![Default::default()];
    let is_books = |s: &str| {
        let s = s.to_ascii_lowercase();
        s.is_empty() || s == "bookmarks" || s.strip_prefix("bookmarks_").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (i, line) in lines(text).enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let cut = line.split_once('=');
        // "="가 있으면 구역이 아니라 세션이다 (이름이 [운영]으로 시작하고 줄이 ]로 끝날 수 있다)
        if line.len() > 1 && line.starts_with('[') && line.ends_with(']') && cut.is_none() {
            section = line[1..line.len() - 1].trim().to_string();
            blocks.push(Default::default());
            out.recognized |= is_books(&section);
            continue;
        }
        let key = cut.map_or(line, |(k, _)| k.trim());
        match section.to_ascii_lowercase().as_str() {
            "passwords" => out.secrets += usize::from(!key.is_empty() && cut.is_some()),
            "credentials" => {
                if let Some((_, v)) = cut.filter(|_| !key.is_empty()) {
                    out.secrets += 1;
                    // 이름=사용자:암호화된비밀번호. 사용자 이름만 꺼낸다
                    let user = v.split_once(':').map_or("", |(u, _)| u.trim());
                    if !user.is_empty() {
                        env.logins.entry(unescape(key).to_lowercase()).or_insert_with(|| unescape(user));
                    }
                }
            }
            "ssh" => {
                if let Some((_, v)) = cut.filter(|(_, v)| key.eq_ignore_ascii_case("DefaultLoginName") && !v.trim().is_empty() && !v.trim().starts_with('<')) {
                    env.default_user = v.trim().to_string();
                }
            }
            s if is_books(s) => {
                let block = blocks.last_mut().unwrap();
                match cut {
                    Some((_, v)) if key.eq_ignore_ascii_case("SubRep") => block.0 = v.trim().to_string(),
                    Some(_) if key.eq_ignore_ascii_case("ImgNum") => {}
                    _ => match split_line(line) {
                        Some((name, v)) => {
                            out.recognized |= looks_like_session(v);
                            block.1.push((name, Some(v), i + 1));
                        }
                        None if !s.is_empty() => block.1.push((key, None, i + 1)),
                        None => {}
                    },
                }
            }
            _ => {}
        }
    }
    // 사용자 이름을 알려 주는 구역이 뒤에 올 수 있으므로 다 읽은 뒤에 풀어 낸다
    for (sub, rows) in &blocks {
        let folder: Vec<String> = sub.split('\\').map(|p| clean(&unescape(p))).filter(|p| !p.is_empty()).collect();
        out.items.extend(rows.iter().map(|(n, v, l)| session(n, *v, &folder, *l, &env)));
    }
    out
}

/// \r\n, \n, \r 어느 것으로든 나눈다
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n').flat_map(|l| l.strip_suffix('\r').unwrap_or(l).split('\r'))
}

/// 이 PC의 폴더들. Mac에서는 home만 쓴다
pub struct Places {
    pub home: String,
    pub documents: String,
    pub desktop: String,
    pub appdata: String,
    /// "C:"
    pub drive: String,
}

/// 파일에 적힌 키 경로 → 이 PC의 경로. 앞부분은 _ProfileDir_ 같은 낱말일 수 있다.
/// Mac에서는 "내 폴더의 .ssh"만 ~/.ssh로 옮긴다 (키를 그 자리에 복사하면 바로 된다). 나머지는 Windows 경로 그대로 두고 "이 PC에 없음"으로 알린다
pub fn key_file(raw: &str, here: &Places, windows: bool) -> String {
    let (base, rest) = match raw.strip_prefix('_').and_then(|r| r.split_once('_')) {
        Some((word, rest)) => {
            let base = match word {
                "ProfileDir" => Some(if windows { here.home.as_str() } else { "%USERPROFILE%" }),
                "MyDocuments" => Some(if windows { here.documents.as_str() } else { r"%USERPROFILE%\Documents" }),
                "DesktopDir" => Some(if windows { here.desktop.as_str() } else { r"%USERPROFILE%\Desktop" }),
                "AppDataDir" => Some(if windows { here.appdata.as_str() } else { "%APPDATA%" }),
                "CurrentDrive" => Some(if windows { here.drive.as_str() } else { "C:" }),
                _ => None,
            };
            match base {
                Some(b) => (b, rest.strip_prefix(':').unwrap_or(rest)),
                None => return raw.to_string(),
            }
        }
        None => ("", raw),
    };
    let path = format!("{}{rest}", base.trim_end_matches('\\'));
    if windows {
        return path;
    }
    let lower = path.to_lowercase();
    let in_ssh = |p: &str| p.strip_prefix(r"\.ssh\").is_some_and(|f| !f.is_empty() && !f.contains(['\\', '/']));
    let tail = lower.strip_prefix("%userprofile%").or_else(|| lower.strip_prefix(r"c:\users\").and_then(|p| p.find('\\').map(|i| &p[i..])));
    match tail.filter(|t| in_ssh(t)) {
        Some(t) => format!("~/.ssh/{}", &path[path.len() - (t.len() - r"\.ssh\".len())..]),
        None => path,
    }
}
