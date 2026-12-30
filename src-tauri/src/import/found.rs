//! 어느 앱에서 읽었든 같은 모양으로 화면에 넘기는 후보 하나

#[derive(Debug, Clone, PartialEq)]
pub struct Forward {
    pub kind: char, // L, R, D
    pub bind: String,
    pub port: u16,
    pub dest_host: String,
    pub dest_port: u16,
}

impl Forward {
    /// dest는 "host:port" (D는 쓰지 않는다). 앱이 다루지 못하는 것(포트 0, 대상 없는 R = 원격 SOCKS, 유닉스 소켓, 모르는 서비스 이름)은 None
    pub fn new(kind: char, bind: &str, port: &str, dest: &str) -> Option<Forward> {
        let port = port_number(port)?;
        if !(bind.is_empty() || bind == "*" || safe_host(bind)) {
            return None;
        }
        let (dest_host, dest_port) = match kind {
            'D' => (String::new(), 0),
            'L' | 'R' => match split_addr(dest)?.as_slice() {
                [h, p] if safe_host(h) => (h.clone(), port_number(p)?),
                _ => return None,
            },
            _ => return None,
        };
        Some(Forward { kind, bind: bind.to_string(), port, dest_host, dest_port })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Found {
    /// 파일의 몇 번째 줄인가 (MobaXterm)
    pub line: usize,
    /// 화면에 보이는 종류. 앱에 없는 종류도 적는다 ("Telnet")
    pub kind: String,
    /// 앱의 세션 종류 (session.rs의 SessionType). 비어 있으면 SSH
    pub session_type: Option<&'static str>,
    pub domain: String,
    pub ftp_security: String,
    pub ftp_active: bool,
    pub name: String,
    /// 같은 서버를 가리키는 다른 이름 (Host 줄 하나에 여러 이름을 적은 경우)
    pub aliases: Vec<String>,
    pub folder: Vec<String>,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub key_path: String,
    pub jump_host: String,
    pub forwards: Vec<Forward>,
    /// 화면이 문장으로 바꿀 주의 사항: (종류, 덧붙일 값)
    pub notes: Vec<(&'static str, String)>,
    /// 가져올 수 없는 까닭 (있으면 고를 수 없다)
    pub blocked: Option<(&'static str, String)>,
    /// 처음에 골라 둘지
    pub checked: bool,
}

impl Found {
    pub fn note(&mut self, kind: &'static str, value: impl Into<String>) {
        self.notes.push((kind, value.into()));
    }

    /// 정한 키 파일을 살핀다. file은 실제 위치, putty는 PuTTY에서 온 값인지(확장자가 무엇이든 PuTTY 형식이다)
    pub fn check_key(&mut self, file: &std::path::Path, putty: bool) {
        let path = self.key_path.clone();
        let lower = path.to_lowercase();
        if !file.is_file() {
            self.note("key_missing", path.clone());
        }
        if is_ppk(file) || (!file.is_file() && (putty || lower.ends_with(".ppk"))) {
            self.note("key_ppk", path);
        } else if lower.ends_with(".pub") {
            self.note("key_pub", path);
        }
    }

    /// 이름을 다듬고, 터미널이 거부하는 값인지 본다 (src/lib/forward.ts의 isSafeHost·isSafeUser와 같은 규칙)
    pub fn check(&mut self) {
        self.name = self.name.replace(|c: char| c.is_control(), " ").trim().to_string();
        if self.name.is_empty() {
            self.name = self.host.clone();
        }
        if !safe_host(&self.host) {
            self.blocked = Some(("bad_host", self.host.clone()));
        } else if !self.username.is_empty() && !safe_user(&self.username) {
            self.note("bad_user", self.username.clone());
        }
        // GitHub 같은 git 전용 계정은 터미널로 쓸 일이 없다
        self.checked = self.blocked.is_none() && self.username != "git";
    }

    pub fn same_server(&self, o: &Found) -> bool {
        (&self.host, self.port, &self.username, &self.key_path, &self.jump_host, &self.forwards) == (&o.host, o.port, &o.username, &o.key_path, &o.jump_host, &o.forwards)
    }
}

pub fn is_ipv6(v: &str) -> bool {
    let (addr, zone) = v.split_once('%').unwrap_or((v, "x"));
    addr.matches(':').count() >= 2 && addr.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') && is_word(zone)
}

fn is_word(v: &str) -> bool {
    !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub fn safe_host(v: &str) -> bool {
    !v.starts_with('-') && (is_ipv6(v) || is_word(v))
}

pub fn safe_user(v: &str) -> bool {
    !v.starts_with('-') && !v.ends_with('\\') && !v.chars().any(|c| "'\"`$;&|<>(){}%".contains(c) || c.is_whitespace() || c.is_control())
}

/// "[user@]host[:port]" (IPv6는 [ ]로 감싼다). 터미널이 거부하는 값이면 None (TerminalPane의 jumpItem과 같은 규칙)
pub fn jump_text(user: &str, host: &str, port: Option<u16>) -> Option<String> {
    if !safe_host(host) || !(user.is_empty() || (is_word(user) && !user.starts_with('-'))) {
        return None;
    }
    let user = if user.is_empty() { String::new() } else { format!("{user}@") };
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    Some(format!("{user}{host}{}", port.filter(|p| *p != 22).map_or(String::new(), |p| format!(":{p}"))))
}

/// "a:b"를 ':'로 나눈다. [ ] 안의 ':'은 나누지 않고 괄호는 뗀다. '/'가 있으면 소켓 경로이므로 None
pub fn split_addr(s: &str) -> Option<Vec<String>> {
    let mut out = vec![String::new()];
    let mut inside = false;
    for c in s.chars() {
        match c {
            '/' => return None,
            '[' => inside = true,
            ']' => inside = false,
            ':' if !inside => out.push(String::new()),
            c => out.last_mut()?.push(c),
        }
    }
    Some(out)
}

/// 숫자 또는 잘 알려진 서비스 이름 → 포트 (OpenSSH와 PuTTY 모두 이름을 받는다). 0과 모르는 이름은 None
pub fn port_number(s: &str) -> Option<u16> {
    const NAMES: &[(&str, u16)] = &[
        ("ftp", 21), ("ssh", 22), ("telnet", 23), ("smtp", 25), ("domain", 53), ("http", 80), ("pop3", 110), ("imap", 143), ("ldap", 389), ("https", 443),
        ("ldaps", 636), ("imaps", 993), ("pop3s", 995), ("socks", 1080), ("ms-sql-s", 1433), ("mysql", 3306), ("ms-wbt-server", 3389), ("postgresql", 5432),
    ];
    match s.trim().parse::<u16>() {
        Ok(n) => Some(n).filter(|n| *n > 0),
        Err(_) => NAMES.iter().find(|(n, _)| *n == s.trim()).map(|(_, p)| *p),
    }
}

/// PuTTY 형식의 개인 키인가. 확장자가 아니라 내용으로 본다
pub fn is_ppk(path: &std::path::Path) -> bool {
    use std::io::Read;
    let mut head = [0; 20];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"PuTTY-User-Key-File-"
}

/// 이름에 쓸 글: 제어 문자와 글 방향을 뒤집는 표시를 빈칸으로 바꾸고 앞뒤를 자른다 (types.ts의 cleanTabName과 같은 규칙).
/// 한글을 합치는 것(NFC)은 화면이 한다: Windows가 저장한 이름은 이미 합쳐져 있다
pub fn clean(s: &str) -> String {
    let bad = |c: char| c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let mut out = String::new();
    let mut in_bad = false;
    for c in s.chars() {
        match bad(c) {
            false => out.push(c),
            true if !in_bad => out.push(' '), // 이어진 것은 빈칸 하나로
            true => {}
        }
        in_bad = bad(c);
    }
    out.trim().to_string()
}
