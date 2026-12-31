//! PuTTY와 KiTTY의 저장된 세션 읽기: 이 PC의 레지스트리(Windows), 내보낸 .reg 파일, 유닉스판의 세션 파일

use super::found::*;
use super::ssh_config::jump_from_command;
use super::text::{decode_name, percent_decode};
use std::collections::BTreeMap;

/// 레지스트리 값. PuTTY가 쓰는 것은 REG_SZ와 REG_DWORD뿐이다
pub enum Value {
    Text(String),
    Number(u32),
}

/// 값 이름은 소문자로 넣는다 (레지스트리는 대소문자를 가리지 않는다)
pub type Values = BTreeMap<String, Value>;

/// 저장된 세션 하나 (이름은 푼 것)
pub struct Saved {
    pub name: String,
    pub values: Values,
}

/// .reg 파일 → 세션 키의 경로와 값. 같은 키가 두 번 나오면 합치고 나중 값이 이긴다. 지우는 표시([-키], "값"=-)도 따른다
pub fn parse_reg(text: &str) -> Vec<(String, Values)> {
    let mut keys: Vec<(String, Values)> = Vec::new();
    let mut at: Option<usize> = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let mut line = line.trim_matches([' ', '\t', '\r', '\u{feff}', '\0']).to_string();
        // 긴 16진수 값은 줄 끝의 \ 뒤로 이어진다
        while line.ends_with('\\') && line.contains("=hex") {
            line.pop();
            line.push_str(lines.next().unwrap_or("").trim());
        }
        if let Some(path) = line.strip_prefix('[') {
            // 세션 이름에 ]가 있을 수 있으므로 마지막 ]까지
            let Some((path, _)) = path.rsplit_once(']') else { at = None; continue };
            if let Some(gone) = path.strip_prefix('-') {
                let (gone, below) = (gone.to_lowercase(), format!("{}\\", gone.to_lowercase()));
                keys.retain(|(k, _)| k.to_lowercase() != gone && !k.to_lowercase().starts_with(&below));
                at = None;
            } else if session_key(path).is_none() {
                at = None; // 레지스트리를 넓게 내보낸 파일에는 다른 키가 수만 개 있다
            } else {
                at = Some(keys.iter().position(|(k, _)| k.eq_ignore_ascii_case(path)).unwrap_or_else(|| {
                    keys.push((path.to_string(), Values::new()));
                    keys.len() - 1
                }));
            }
            continue;
        }
        let (Some(at), Some(rest)) = (at, line.strip_prefix('"')) else { continue };
        let Some((name, rest)) = unescape(rest) else { continue };
        let Some(data) = rest.trim_start().strip_prefix('=') else { continue };
        let data = data.trim_start();
        let values = &mut keys[at].1;
        let name = name.to_lowercase();
        if data.starts_with('-') {
            values.remove(&name);
        } else if let Some(s) = data.strip_prefix('"') {
            // 줄바꿈이 든 문자열은 닫는 따옴표가 다음 줄에 있다
            let mut s = s.to_string();
            while unescape(&s).is_none() && lines.peek().is_some_and(|l| !l.starts_with('[') && !l.starts_with('"')) {
                s.push('\n');
                s.push_str(lines.next().unwrap_or(""));
            }
            if let Some((v, _)) = unescape(&s) {
                values.insert(name, Value::Text(v));
            }
        } else if let Some(n) = data.strip_prefix("dword:") {
            let digits = n.split([' ', '\t', ';']).next().unwrap_or("");
            if let Ok(n) = u32::from_str_radix(digits, 16) {
                values.insert(name, Value::Number(n));
            }
        }
    }
    keys
}

/// 여는 따옴표 뒤부터 닫는 따옴표까지. \\ 와 \" 를 푼다. 닫히지 않으면 None
fn unescape(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
            '\\' => out.push(it.next()?.1),
            _ => out.push(c),
        }
    }
    None
}

/// 키 경로가 PuTTY·KiTTY의 세션이면 (앱 이름, 풀기 전 세션 이름).
/// HKEY_USERS 아래에서 내보낸 것도 받고, 세션 아래의 하위 키(KiTTY의 Commands 등)는 뺀다
fn session_key(path: &str) -> Option<(&'static str, &str)> {
    let mut it = path.rsplitn(4, '\\');
    let (name, sessions, app, vendor) = (it.next()?, it.next()?, it.next()?, it.next()?);
    let vendor = vendor.rsplit('\\').next()?;
    let is = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    if !is(sessions, "Sessions") {
        return None;
    }
    if is(app, "PuTTY") && is(vendor, "SimonTatham") {
        Some(("PuTTY", name))
    } else if is(app, "KiTTY") && is(vendor, "9bis.com") {
        Some(("KiTTY", name))
    } else {
        None
    }
}

/// .reg에 든 세션을 앱마다 모은다
pub fn from_reg(text: &str, korean: bool) -> BTreeMap<&'static str, Vec<Saved>> {
    let mut out: BTreeMap<&'static str, Vec<Saved>> = BTreeMap::new();
    for (path, values) in parse_reg(text) {
        if let Some((app, name)) = session_key(&path) {
            out.entry(app).or_default().push(Saved { name: decode_name(&percent_decode(name), korean), values });
        }
    }
    out
}

/// 이 PC의 레지스트리에 저장된 세션. reg.exe를 부르지 않는다: PuTTY 세션을 내보내는 명령은 백신·보안 관제가 정보 유출로 본다
#[cfg(windows)]
pub fn from_registry(korean: bool) -> BTreeMap<&'static str, Vec<Saved>> {
    let mut out = BTreeMap::new();
    for (app, path) in [("PuTTY", r"Software\SimonTatham\PuTTY\Sessions"), ("KiTTY", r"Software\9bis.com\KiTTY\Sessions")] {
        let Ok(root) = windows_registry::CURRENT_USER.open(path) else { continue };
        let mut all = Vec::new();
        for name in root.keys().into_iter().flatten() {
            let Ok(key) = root.open(&name) else { continue };
            let mut values = Values::new();
            for (k, v) in key.values().into_iter().flatten() {
                let v = match v.ty() {
                    windows_registry::Type::U32 => u32::try_from(v).ok().map(Value::Number),
                    _ => String::try_from(v).ok().map(Value::Text),
                };
                if let Some(v) = v {
                    values.insert(k.to_lowercase(), v);
                }
            }
            all.push(Saved { name: decode_name(&percent_decode(&name), korean), values });
        }
        out.insert(app, all);
    }
    out
}

/// 유닉스판 PuTTY의 세션 파일(~/.config/putty/sessions/, ~/.putty/sessions/): "이름=값" 줄. 파일 이름이 세션 이름
#[cfg_attr(windows, allow(dead_code))]
pub fn from_unix_file(file_name: &str, text: &str, korean: bool) -> Saved {
    let mut values = Values::new();
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        let value = match v.parse::<i64>() {
            Ok(n) if k != "HostName" && k != "UserName" => Value::Number(n as u32),
            _ => Value::Text(v.to_string()),
        };
        values.entry(k.to_lowercase()).or_insert(value);
    }
    Saved { name: decode_name(&percent_decode(file_name), korean), values }
}

impl Saved {
    fn text(&self, key: &str) -> &str {
        match self.values.get(key) {
            Some(Value::Text(s)) => s.trim(),
            _ => "",
        }
    }
    fn number(&self, key: &str) -> Option<u32> {
        match self.values.get(key) {
            Some(Value::Number(n)) => Some(*n),
            _ => None,
        }
    }

    /// 호스트와 사용자. PuTTY가 접속하기 직전에 하는 것과 같다(sessprep.c):
    /// "사용자@호스트"면 그 사용자가 이기고, 뒤에 붙은 ":포트"는 쓰지 않으며(포트는 PortNumber), 공백은 뺀다
    fn target(&self) -> (String, String) {
        let raw = self.text("hostname");
        let (user, host) = raw.rsplit_once('@').unwrap_or((self.text("username"), raw));
        let host = match host.strip_prefix('[').and_then(|h| h.split_once(']')) {
            Some((h, _)) => h,
            None if host.matches(':').count() == 1 => host.split(':').next().unwrap_or(""),
            None => host,
        };
        (user.trim().to_string(), host.replace([' ', '\t'], ""))
    }

    fn port(&self) -> Option<u16> {
        self.number("portnumber").map_or(Some(22), |p| u16::try_from(p).ok().filter(|p| *p > 0))
    }
}

/// 가져올 후보. all은 같은 앱의 세션 전부(점프 호스트 자리에 다른 세션의 이름을 적을 수 있다)
pub fn sessions(all: &[Saved]) -> Vec<Found> {
    all.iter().filter_map(|s| session(s, all)).collect()
}

/// 접속 정보가 없는 항목(기본 설정, 글꼴·색만 저장한 것)은 None
fn session(s: &Saved, all: &[Saved]) -> Option<Found> {
    let (username, host) = s.target();
    let protocol = match s.text("protocol") {
        "" => "ssh",
        p => p,
    };
    if s.name == "Default Settings" || (host.is_empty() && protocol != "serial") {
        return None;
    }
    let mut f = Found { name: s.name.clone(), host, port: s.port().unwrap_or(22), username, ..Default::default() };
    // KiTTY의 폴더. 폴더가 없으면 "Default"가 적힌다
    f.folder = s.text("folder").split(['\\', '/']).map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect();
    if f.folder == ["Default"] {
        f.folder.clear();
    }
    if protocol != "ssh" {
        f.kind = protocol.to_string();
        f.blocked = Some(("protocol", protocol.to_string()));
        return Some(f);
    }
    if s.port().is_none() {
        f.note("bad_port", s.number("portnumber").unwrap_or(0).to_string());
    }
    f.key_path = s.text("publickeyfile").to_string();
    if !f.key_path.is_empty() {
        f.check_key(std::path::Path::new(&f.key_path.clone()), true);
    }
    forwards(s, &mut f);
    proxy(s, all, &mut f);
    if !s.text("remotecommand").is_empty() {
        f.note("lost", "RemoteCommand");
    }
    if s.number("sshprot") == Some(0) {
        f.note("ssh1", "");
    }
    if !s.text("password").is_empty() {
        f.note("password", "");
    }
    f.check();
    Some(f)
}

/// PortForwardings: "L8080=localhost:80,D1080=,4R127.0.0.1:2222=host:22"
fn forwards(s: &Saved, f: &mut Found) {
    let mut skipped = 0;
    for (key, dest) in pairs(s.text("portforwardings")) {
        // 앞의 4·6은 IPv4·IPv6만 쓰라는 표시(앱에는 없는 구분), 그다음 글자가 종류, 나머지가 받는 곳
        let key = key.trim_start_matches(['4', '6']);
        let Some(kind) = key.chars().next() else { continue };
        let listen = split_addr(&key[kind.len_utf8()..]).unwrap_or_default();
        let made = match listen.as_slice() {
            [port] => {
                let all = if kind == 'R' { "remoteportacceptall" } else { "localportacceptall" };
                Forward::new(kind, if s.number(all).unwrap_or(0) != 0 { "*" } else { "" }, port, &dest)
            }
            [bind, port] => Forward::new(kind, bind, port, &dest),
            _ => None,
        };
        match made {
            Some(w) if f.forwards.contains(&w) => {}
            Some(w) => f.forwards.push(w),
            None => skipped += 1,
        }
    }
    if skipped > 0 {
        f.note("fwd_skipped", skipped.to_string());
    }
}

/// "이름=값,이름=값" (쉼표·=·\\ 앞에는 \\가 붙는다)
fn pairs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let (mut key, mut value) = (String::new(), None::<String>);
    let mut it = s.chars();
    while let Some(c) = it.next() {
        let c = match c {
            ',' => {
                out.push((std::mem::take(&mut key), value.take().unwrap_or_default()));
                continue;
            }
            '=' if value.is_none() => {
                value = Some(String::new());
                continue;
            }
            '\\' => it.next().unwrap_or('\\'),
            c => c,
        };
        value.as_mut().unwrap_or(&mut key).push(c);
    }
    out.push((key, value.unwrap_or_default()));
    out.retain(|(k, _)| !k.is_empty());
    out
}

/// 프록시: SSH 서버를 거치는 것만 점프 호스트로 바꾼다
fn proxy(s: &Saved, all: &[Saved], f: &mut Found) {
    let mut hops = Vec::new();
    match jump(s, all, &mut vec![s.name.to_lowercase()], &mut hops) {
        Ok(()) if hops.is_empty() => {}
        Ok(()) => {
            f.jump_host = hops.join(",");
            if hops.len() > 1 {
                f.note("jump_multi", hops.len().to_string());
            }
            if !s.text("proxypassword").is_empty() {
                f.note("jump_password", "");
            }
        }
        Err(what) => f.note("proxy", what),
    }
}

/// 거칠 서버를 앞에서부터 out에 넣는다. 바꿀 수 없으면 까닭
fn jump(s: &Saved, all: &[Saved], seen: &mut Vec<String>, out: &mut Vec<String>) -> Result<(), String> {
    // ProxyMethod가 없으면 옛 버전의 ProxyType (번호가 다르다: 1 HTTP, 2 SOCKS, 3 Telnet, 4 명령)
    let method = s.number("proxymethod").unwrap_or_else(|| match s.number("proxytype") {
        Some(1) => 3,
        Some(2) => 2,
        Some(3) => 4,
        Some(4) => 5,
        _ => 0,
    });
    let host = s.text("proxyhost");
    let port = s.number("proxyport").and_then(|p| u16::try_from(p).ok()).unwrap_or(80);
    let user = s.text("proxyusername");
    match method {
        0 => Ok(()),
        6 => {
            // 저장된 세션의 이름이면 그 세션의 주소와 포트를 쓴다 (ProxyPort는 보지 않는다)
            let name = host.to_lowercase();
            let hop = match all.iter().find(|x| x.name.to_lowercase() == name) {
                Some(via) => {
                    if seen.contains(&name) {
                        return Err(host.to_string());
                    }
                    seen.push(name);
                    jump(via, all, seen, out)?;
                    let (u, h) = via.target();
                    jump_text(if user.is_empty() { &u } else { user }, &h, via.port())
                }
                None => jump_text(user, host, Some(port)),
            };
            out.push(hop.ok_or(host)?);
            Ok(())
        }
        5 => {
            let cmd = s.text("proxytelnetcommand").replace("%proxyhost", host).replace("%proxyport", &port.to_string()).replace("%user", user);
            let (hop, _) = jump_from_command(cmd.trim_end_matches("\\n")).ok_or_else(|| cmd.clone())?;
            out.push(hop);
            Ok(())
        }
        n => Err(format!("{} {host}:{port}", match n { 1 => "SOCKS4", 2 => "SOCKS5", 3 => "HTTP", 4 => "Telnet", _ => "SSH" })),
    }
}
