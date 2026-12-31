//! OpenSSH 클라이언트 설정(~/.ssh/config) 읽기. 적힌 명령은 하나도 실행하지 않는다.
//!
//! `ssh -G 이름`에 물어보지 않는 까닭: `Match exec`의 명령을 그 자리에서 실행하고, 어떤 이름이 있는지 알려 주지 않으며,
//! 모르는 설정이 하나만 있어도 통째로 실패한다. 규칙은 OpenSSH의 readconf.c를 따른다.

use super::found::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub struct Env {
    pub home: PathBuf,
    pub user: String,
    pub var: fn(&str) -> Option<String>,
    pub korean: bool,
}

enum Item {
    /// key는 소문자. raw는 키워드 뒤의 글 그대로(ProxyCommand 등), args는 따옴표를 푼 낱말. line은 Host 줄을 구별하는 번호
    Line { key: String, raw: String, args: Vec<String>, line: usize },
    Include(Vec<Vec<Item>>),
}

pub struct Config {
    items: Vec<Item>,
    env: Env,
    /// Host 줄에 적힌 이름 (와일드카드 제외, 적힌 순서)
    names: Vec<String>,
    /// 찾지 못한 Include
    pub missing: Vec<String>,
    /// 읽지 못한 줄 수 (따옴표가 닫히지 않음 등)
    pub bad_lines: usize,
    /// 이 PC의 기본 위치에서 읽었는가. 그러면 접속할 때 시스템 ssh도 같은 설정을 읽는다
    is_default: bool,
}

/// 읽는 동안만 쓰는 것
struct Reader<'a> {
    env: &'a Env,
    base: PathBuf,
    stack: Vec<PathBuf>,
    files: usize,
    line: usize,
    missing: Vec<String>,
    bad_lines: usize,
}

const MAX_DEPTH: usize = 16; // readconf.c의 READCONF_MAX_DEPTH
const MAX_FILES: usize = 500;
const MAX_SIZE: u64 = 4 << 20;

impl Config {
    /// 상대 경로와 "~/.ssh/"로 시작하는 Include는 path가 있는 폴더에서 찾는다.
    /// 기본 위치면 시스템 ssh와 같은 뜻이고, 다른 PC의 .ssh 폴더를 통째로 가져온 경우에도 맞는다
    pub fn read(path: &Path, is_default: bool, env: Env) -> std::io::Result<Config> {
        let text = super::text::decode_file(&std::fs::read(path)?, env.korean);
        let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut r = Reader { env: &env, base, stack: vec![std::fs::canonicalize(path)?], files: 1, line: 0, missing: Vec::new(), bad_lines: 0 };
        let items = r.parse(&text);
        let (missing, bad_lines) = (r.missing, r.bad_lines);
        let mut names = Vec::new();
        collect_names(&items, &mut names);
        Ok(Config { items, names, missing, bad_lines, is_default, env })
    }
}

impl Reader<'_> {
    fn parse(&mut self, text: &str) -> Vec<Item> {
        let mut out = Vec::new();
        for line in text.lines() {
            self.line += 1;
            let Some((key, raw)) = split_key(line) else { continue };
            match split_args(raw) {
                Some(args) if args.is_empty() => self.bad_lines += 1,
                Some(args) if key == "include" => out.push(Item::Include(args.iter().flat_map(|a| self.include(a)).collect())),
                Some(args) => out.push(Item::Line { key, raw: raw.to_string(), args, line: self.line }),
                None => self.bad_lines += 1,
            }
        }
        out
    }

    fn include(&mut self, arg: &str) -> Vec<Vec<Item>> {
        let Some(path) = expand(arg, self.env, &|_| None) else {
            self.missing.push(arg.to_string());
            return Vec::new();
        };
        let path = path.replace('\\', "/"); // Windows에서 적은 경로. Windows도 /를 받는다
        let path = match (under(&path, "~/.ssh/"), under(&path, "~/")) {
            (Some(rest), _) => self.base.join(rest),
            (_, Some(rest)) => self.env.home.join(rest),
            _ => self.base.join(&path), // 절대 경로면 join이 그대로 둔다
        };
        let found = glob(&path);
        // 와일드카드에 맞는 파일이 없는 것은 흔하고 ssh도 넘어간다. 이름을 그대로 적은 파일이 없을 때만 알린다
        if found.is_empty() && !has_glob(&path.to_string_lossy()) {
            self.missing.push(arg.to_string());
        }
        let mut out = Vec::new();
        for file in found {
            let Ok(real) = std::fs::canonicalize(&file) else { continue };
            // 자기 자신을 다시 부르는 Include("Include *" 등)와 너무 깊거나 많은 것은 끊는다
            if self.stack.contains(&real) || self.stack.len() > MAX_DEPTH || self.files >= MAX_FILES {
                continue;
            }
            if !std::fs::metadata(&real).is_ok_and(|m| m.is_file() && m.len() <= MAX_SIZE) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&real) else {
                self.missing.push(file.to_string_lossy().to_string());
                continue;
            };
            self.files += 1;
            self.stack.push(real);
            out.push(self.parse(&super::text::decode_file(&bytes, self.env.korean)));
            self.stack.pop();
        }
        out
    }
}

/// "~/.ssh/" 같은 앞부분을 뗀 나머지 (Windows에서는 \로도 적는다)
fn under<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix).or_else(|| path.strip_prefix(&prefix.replace('/', "\\")))
}

const WS: &[char] = &[' ', '\t', '\r', '\n', '\x0c'];

/// 한 줄 → (소문자 키워드, 나머지 글). 키워드 뒤에는 공백이나 '=' 하나가 온다. 빈 줄과 주석은 None
fn split_key(line: &str) -> Option<(String, &str)> {
    let line = line.trim_matches(WS);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (key, rest) = line.split_at(line.find(|c: char| WS.contains(&c) || c == '=' || c == '"').unwrap_or(line.len()));
    let rest = rest.trim_start_matches(WS);
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start_matches(WS);
    Some((key.to_ascii_lowercase(), rest))
}

/// OpenSSH의 argv_split: 따옴표(" ')와 역슬래시를 푼다. '#'로 시작하는 낱말부터는 주석. 따옴표가 닫히지 않으면 None.
/// 역슬래시는 따옴표·역슬래시·(따옴표 밖의) 공백 앞에서만 특별하다 → C:\Users\me 는 그대로 남는다
fn split_args(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut it = s.chars().peekable();
    loop {
        while it.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
        if matches!(it.peek(), None | Some('#')) {
            return Some(out);
        }
        let mut word = String::new();
        let mut quote = None;
        while let Some(c) = it.next() {
            match (c, quote) {
                ('\\', _) => match it.next_if(|n| "'\"\\".contains(*n) || (*n == ' ' && quote.is_none())) {
                    Some(n) => word.push(n),
                    None => word.push('\\'),
                },
                (' ' | '\t', None) => break,
                ('"' | '\'', None) => quote = Some(c),
                (c, Some(q)) if c == q => quote = None,
                _ => word.push(c),
            }
        }
        if quote.is_some() {
            return None;
        }
        out.push(word);
    }
}

fn collect_names(items: &[Item], out: &mut Vec<String>) {
    for it in items {
        match it {
            Item::Include(files) => files.iter().for_each(|f| collect_names(f, out)),
            Item::Line { key, args, .. } if key == "host" => {
                for a in args {
                    if !a.is_empty() && !a.contains(['*', '?', '!']) && !out.contains(a) {
                        out.push(a.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

/// 이름 하나에 적용되는 값들
#[derive(Default, Clone)]
pub struct Values {
    /// 한 번 정해지면 바뀌지 않는다 (먼저 적은 것이 이김)
    pub one: BTreeMap<String, String>,
    /// 쌓이는 것
    pub keys: Vec<String>,
    pub forwards: Vec<(char, Vec<String>)>,
    /// 이 이름을 와일드카드 없이 적었고 실제로 적용된 첫 Host 줄
    named: Option<usize>,
    /// 판단하지 않고 넘긴 Match가 있었다 (명령을 실행해야 아는 것 등)
    skipped_match: bool,
    want_final: bool,
}

impl Values {
    /// "none"은 적지 않은 것과 같다
    fn get(&self, key: &str) -> Option<&str> {
        self.one.get(key).map(String::as_str).filter(|v| !v.eq_ignore_ascii_case("none"))
    }
}

struct Target<'a> {
    /// Host 줄과 비교할 이름. 두 번째로 읽을 때(Match final)는 실제 주소가 된다
    host: &'a str,
    /// 사용자가 적은 이름
    name: &'a str,
    last: bool,
}

impl Config {
    /// `ssh name`에 적용될 값
    pub fn lookup(&self, name: &str) -> Values {
        let mut v = Values::default();
        self.walk(&self.items, &mut true, false, &Target { host: name, name, last: false }, &mut v);
        if v.want_final {
            // Match final이 있으면 ssh는 설정을 한 번 더 읽는다. 이미 정해진 값은 그대로다
            let host = self.host_of(&v, name).to_lowercase();
            v.one.insert("hostname".into(), host.replace('%', "%%"));
            self.walk(&self.items, &mut true, false, &Target { host: &host, name, last: true }, &mut v);
        }
        v
    }

    fn walk(&self, items: &[Item], active: &mut bool, never: bool, t: &Target, v: &mut Values) {
        for it in items {
            let (key, raw, args, line) = match it {
                Item::Include(files) => {
                    // 조건이 맞지 않는 Host 안의 Include는 그 안에 Host가 있어도 적용되지 않는다
                    let outer = *active;
                    for f in files {
                        *active = outer;
                        self.walk(f, active, never || !outer, t, v);
                    }
                    *active = outer;
                    continue;
                }
                Item::Line { key, raw, args, line } => (key.as_str(), raw, args, *line),
            };
            match key {
                "host" => {
                    *active = !never && matches_any(t.host, args.iter().map(String::as_str));
                    if *active && !t.last && args.iter().any(|a| a == t.name) {
                        v.named = v.named.or(Some(line));
                    }
                }
                "match" => *active = self.matches(args, t, v) && !never,
                _ if !*active => {}
                "identityfile" => {
                    if !v.keys.contains(&args[0]) && !args[0].eq_ignore_ascii_case("none") {
                        v.keys.push(args[0].clone());
                    }
                }
                "localforward" | "remoteforward" | "dynamicforward" => {
                    let f = (key.as_bytes()[0].to_ascii_uppercase() as char, args.clone());
                    if !v.forwards.contains(&f) {
                        v.forwards.push(f);
                    }
                }
                // 둘은 서로 겨룬다: 먼저 적은 쪽만 쓰이고, "none"도 나머지를 막는다
                "proxyjump" | "proxycommand" if v.one.contains_key("proxyjump") || v.one.contains_key("proxycommand") => {}
                "proxyjump" => {
                    let jump = raw.split('#').next().unwrap_or("").trim().trim_matches('"');
                    v.one.insert(key.into(), jump.to_string());
                }
                "proxycommand" | "remotecommand" | "localcommand" => {
                    v.one.entry(key.into()).or_insert_with(|| raw.clone());
                }
                _ => {
                    v.one.entry(key.into()).or_insert_with(|| args.join(" "));
                }
            }
        }
    }

    /// Match 줄. 판단하지 않는 조건(exec 등)은 맞지 않은 것으로 본다
    fn matches(&self, args: &[String], t: &Target, v: &mut Values) -> bool {
        let mut result = true;
        let mut it = args.iter();
        while let Some(word) = it.next() {
            let (negate, word) = word.strip_prefix('!').map_or((false, word.as_str()), |w| (true, w));
            let (name, inline) = word.split_once('=').map_or((word, None), |(n, a)| (n, Some(a)));
            let name = name.to_ascii_lowercase();
            let hit = match name.as_str() {
                "all" => return result && !negate,
                "canonical" | "final" => {
                    v.want_final |= name == "final";
                    t.last
                }
                _ => {
                    let Some(arg) = inline.or_else(|| it.next().map(String::as_str)) else { return false };
                    let list = |s: &str, arg: &str| if s.is_empty() { arg.is_empty() } else { matches_any(s, arg.split(',')) };
                    match name.as_str() {
                        "host" => list(&self.host_of(v, t.name).to_lowercase(), &arg.to_lowercase()),
                        "originalhost" => list(&t.name.to_lowercase(), &arg.to_lowercase()),
                        "user" => list(v.one.get("user").unwrap_or(&self.env.user), arg),
                        "localuser" => list(&self.env.user, arg),
                        "tagged" => list(v.one.get("tag").map_or("", String::as_str), arg),
                        "command" => arg.is_empty(), // 터미널은 원격 명령 없이 연다
                        "sessiontype" => list("shell", arg),
                        // exec·localnetwork·version과 모르는 조건. 앞 조건이 이미 어긋났으면 결과에 상관이 없다
                        _ => {
                            v.skipped_match |= result;
                            result = false;
                            continue;
                        }
                    }
                }
            };
            result &= hit != negate;
        }
        result
    }

    fn host_of(&self, v: &Values, name: &str) -> String {
        v.one.get("hostname").map_or(name.to_string(), |h| expand_tokens(h, &|c| (c == 'h').then(|| name.to_string())).unwrap_or_else(|| h.clone()))
    }

    /// 실제 주소
    #[allow(dead_code)] // 시험에서 ssh -G와 견줄 때 쓴다
    pub fn real_host(&self, name: &str) -> String {
        self.host_of(&self.lookup(name), name)
    }

    /// 가져올 후보 전부
    pub fn sessions(&self) -> Vec<Found> {
        let mut out: Vec<(usize, Found)> = Vec::new();
        for name in &self.names {
            let v = self.lookup(name);
            // 조건이 맞지 않는 Host 안에서 Include한 파일의 이름이면 `ssh name`에도 적용되지 않는다
            let Some(line) = v.named else { continue };
            let f = self.session(name, &v);
            // Host 줄 하나에 여러 이름을 적었고 결과가 같으면 같은 서버의 다른 이름이다
            match out.iter_mut().find(|(l, o)| *l == line && o.same_server(&f)) {
                Some((_, same)) => same.aliases.push(name.clone()),
                None => out.push((line, f)),
            }
        }
        out.into_iter().map(|(_, f)| f).collect()
    }

    fn session(&self, name: &str, v: &Values) -> Found {
        let real = self.host_of(v, name);
        let mut f = Found { name: name.to_string(), host: real.trim_matches(['[', ']']).to_string(), port: 22, ..Default::default() };
        if let Some(p) = v.get("port") {
            match port_number(p) {
                Some(p) => f.port = p,
                None => f.note("bad_port", p),
            }
        }
        f.username = v.get("user").map(|u| self.fill(u, name, &f)).unwrap_or_default();
        self.pick_key(name, v, &mut f);
        self.pick_forwards(v, &mut f);
        if v.skipped_match {
            f.note("match_skipped", "");
        }
        // 터미널은 시스템 ssh를 실제 주소로 부른다. 그때 ~/.ssh/config에서 무엇이 적용되는가
        let after = if self.is_default && f.host != name { self.lookup(&f.host) } else { Values::default() };
        let jump = match (v.get("proxyjump"), v.get("proxycommand")) {
            (Some(j), _) => Ok(Some((j.to_string(), None))),
            (None, Some(cmd)) => jump_from_command(&cmd.replace("%r", &f.username)).map(Some).ok_or(cmd),
            _ => Ok(None),
        };
        let moved = self.is_default && f.host != name && self.host_of(&after, &f.host) != f.host;
        let new_proxy = jump == Ok(None) && (after.get("proxyjump").is_some() || after.get("proxycommand").is_some());
        match jump {
            // 바꿀 수 없는 프록시 명령이거나, 실제 주소로 부르면 다른 항목이 걸려 딴 곳으로 가는 경우:
            // 별칭을 그대로 주소로 쓰면 터미널에서는 원래대로 된다 (파일 전송은 안 됨)
            _ if self.is_default && safe_host(name) && (jump.is_err() || moved || new_proxy) => {
                f.host = name.to_string();
                f.note("alias_host", jump.err().unwrap_or_default());
            }
            Err(cmd) => f.note("proxy", cmd),
            Ok(Some((spec, key))) => {
                self.pick_jump(&self.fill(&spec, name, &f), name, &mut f);
                if let Some(k) = key {
                    f.note("jump_key", k);
                }
            }
            Ok(None) => {}
        }
        // 별칭에만 걸어 둔 설정은 실제 주소로 접속하면 적용되지 않는다. 가져오지 못해 달라지는 것을 알린다
        if f.host != name {
            let lost: Vec<&str> = LOST.iter().filter(|k| v.get(&k.to_lowercase()).is_some_and(|x| !["no", "ask", "any"].contains(&x) && after.get(&k.to_lowercase()) != Some(x))).copied().collect();
            if !lost.is_empty() {
                f.note("lost", lost.join(", "));
            }
        }
        f.check();
        f
    }

    /// 값 안의 %토큰과 ${환경 변수}. 풀지 못하면 적힌 그대로
    fn fill(&self, text: &str, name: &str, f: &Found) -> String {
        let known = |c| match c {
            'h' => Some(f.host.clone()),
            'n' => Some(name.to_string()),
            'p' => Some(f.port.to_string()),
            'r' => Some(if f.username.is_empty() { self.env.user.clone() } else { f.username.clone() }),
            _ => None,
        };
        expand(text, &self.env, &known).unwrap_or_else(|| text.to_string())
    }

    /// 키는 하나만 둘 수 있다: 실제로 있는 첫 번째, 하나도 없으면 맨 앞
    fn pick_key(&self, name: &str, v: &Values, f: &mut Found) {
        let keys: Vec<String> = v.keys.iter().map(|k| self.fill(k, name, f)).collect();
        let exists = |k: &str| self.on_disk(k).is_file();
        let Some(key) = keys.iter().find(|k| exists(k)).or(keys.first()) else { return };
        f.key_path = key.clone();
        f.check_key(&self.on_disk(key), false);
        // 나머지 키. 접속할 때 시스템 ssh가 실제 주소로도 찾아 쓰는 것(Host * 등)은 잃는 것이 아니다
        let after = if self.is_default { self.lookup(&f.host).keys } else { Vec::new() };
        let more = v.keys.iter().zip(&keys).filter(|(raw, k)| *k != key && exists(k) && !after.contains(raw)).count();
        if more > 0 {
            f.note("more_keys", more.to_string());
        }
    }

    fn on_disk(&self, path: &str) -> PathBuf {
        under(path, "~/").map_or(PathBuf::from(path), |rest| self.env.home.join(rest))
    }

    fn pick_jump(&self, spec: &str, name: &str, f: &mut Found) {
        let Some(hops) = self.hops(spec, name) else { return f.note("jump_bad", spec) };
        let texts = |list: &[Hop]| list.iter().map(|h| jump_text(&h.user, &h.host, h.port)).collect::<Option<Vec<_>>>().map(|t| t.join(","));
        // 이 PC의 설정이면 적힌 이름을 그대로 둔다: 시스템 ssh가 점프 서버의 주소, 키, 다시 거칠 서버까지 찾아 쓴다.
        // 다른 PC의 파일이면 여기서는 그 이름을 모르므로 실제 주소로 바꾼다
        let written: Vec<Hop> = spec.split(',').filter_map(parse_hop).collect();
        let named = self.is_default && written.iter().any(|h| self.lookup(&h.host).named.is_some());
        let Some(text) = named.then(|| texts(&written)).flatten().or_else(|| texts(&hops)) else { return f.note("jump_bad", spec) };
        f.jump_host = text;
        if hops.len() > 1 {
            f.note("jump_multi", hops.len().to_string());
        }
        if let Some(h) = hops.iter().find(|h| !named && !h.key.is_empty() && h.key != f.key_path) {
            f.note("jump_key", h.key.as_str());
        }
    }

    /// 점프 호스트를 실제로 거칠 순서대로 푼다. 별칭이면 그 설정의 주소·사용자·포트·키를 쓰고,
    /// 첫 별칭이 또 다른 서버를 거치면 그것을 앞에 붙인다. 돌고 돌거나 풀 수 없으면 None.
    /// 파일 전송(russh)도 점프 호스트 칸에 적힌 이름을 이것으로 푼다
    pub fn hops(&self, spec: &str, from: &str) -> Option<Vec<Hop>> {
        let mut seen = vec![from.to_string()];
        let mut out = Vec::new();
        let mut rest: Vec<Hop> = spec.split(',').map(parse_hop).collect::<Option<_>>()?;
        while let Some(mut hop) = rest.pop() {
            if seen.contains(&hop.host) || seen.len() > MAX_DEPTH {
                return None;
            }
            seen.push(hop.host.clone());
            let v = self.lookup(&hop.host);
            if rest.is_empty() {
                match (v.get("proxyjump"), v.get("proxycommand")) {
                    (Some(j), _) => rest = j.split(',').map(parse_hop).collect::<Option<_>>()?,
                    (None, Some(cmd)) => rest = jump_from_command(cmd)?.0.split(',').map(parse_hop).collect::<Option<_>>()?,
                    _ => {}
                }
            }
            let mut f = Found { host: self.host_of(&v, &hop.host), ..Default::default() };
            self.pick_key(&hop.host, &v, &mut f);
            hop.user = if hop.user.is_empty() { v.get("user").unwrap_or_default().to_string() } else { hop.user };
            hop.port = hop.port.or_else(|| v.get("port").and_then(port_number));
            hop.key = f.key_path;
            hop.host = f.host;
            out.insert(0, hop);
        }
        Some(out)
    }

    fn pick_forwards(&self, v: &Values, f: &mut Found) {
        let yes = |k: &str| v.get(k).is_some_and(|x| x.eq_ignore_ascii_case("yes"));
        if yes("clearallforwardings") {
            return;
        }
        let mut skipped = 0;
        for (kind, args) in &v.forwards {
            match split_forward(args).and_then(|(bind, port, dest)| Forward::new(*kind, &bind, &port, &dest)) {
                Some(mut w) => {
                    if w.bind.is_empty() && *kind != 'R' && yes("gatewayports") {
                        w.bind = "*".into();
                    }
                    f.forwards.push(w);
                }
                None => skipped += 1,
            }
        }
        if skipped > 0 {
            f.note("fwd_skipped", skipped.to_string());
        }
    }
}

/// 가져오지 못하면 접속 결과가 달라질 수 있는 설정. 나머지(연결 유지, 로그 등)는 알리지 않는다
const LOST: &[&str] = &[
    "KexAlgorithms", "HostKeyAlgorithms", "PubkeyAcceptedAlgorithms", "PubkeyAcceptedKeyTypes", "Ciphers", "MACs", "CertificateFile", "IdentityAgent",
    "PKCS11Provider", "HostKeyAlias", "UserKnownHostsFile", "StrictHostKeyChecking", "AddressFamily", "BindAddress", "BindInterface",
    "PreferredAuthentications", "ForwardAgent", "ForwardX11", "RemoteCommand", "LocalCommand", "SetEnv",
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hop {
    pub user: String,
    pub host: String,
    pub port: Option<u16>,
    pub key: String,
}

/// 점프 호스트 하나: "[user@]host[:port]" 또는 "ssh://[user@]host[:port]"
pub fn parse_hop(s: &str) -> Option<Hop> {
    let s = s.trim();
    let s = s.strip_prefix("ssh://").map_or(s, |x| x.trim_end_matches('/'));
    let (user, rest) = match s.rsplit_once('@') {
        Some(("", _)) => return None,
        Some((u, r)) => (u, r),
        None => ("", s),
    };
    let (host, port) = match rest.strip_prefix('[') {
        Some(r) => r.split_once(']').map(|(h, p)| (h, p.strip_prefix(':')))?,
        None if rest.matches(':').count() > 1 => (rest, None),
        None => rest.split_once(':').map_or((rest, None), |(h, p)| (h, Some(p))),
    };
    let port = match port {
        Some(p) => Some(port_number(p)?),
        None => None,
    };
    (!host.is_empty()).then(|| Hop { user: user.into(), host: host.into(), port, key: String::new() })
}

/// "ssh -W %h:%p bastion", "ssh bastion nc %h %p", "plink -nc %host:%port bastion" → (점프 호스트, 따로 적은 키).
/// 점프 호스트와 뜻이 같은 것만 바꾸고 나머지는 None
pub fn jump_from_command(cmd: &str) -> Option<(String, Option<String>)> {
    let mut words = split_args(cmd)?;
    // 셸의 방향 바꾸기(2>/dev/null 등)와 exec는 ssh의 인자가 아니다
    words.retain(|w| w != "exec" && !w.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(['>', '<']));
    let prog = words.first()?.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let with_value: &[&str] = match prog.trim_end_matches(".exe") {
        "ssh" => &["-B", "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o", "-P", "-p", "-Q", "-R", "-S", "-W", "-w"],
        "plink" => &["-P", "-l", "-pw", "-pwfile", "-i", "-load", "-nc", "-hostkey", "-proxycmd", "-m", "-D", "-L", "-R", "-sshlog", "-sshrawlog"],
        _ => return None,
    };
    let ssh = with_value.contains(&"-W");
    let (mut dest, mut user, mut port, mut key, mut first, mut target) = (None, None, None, None, None, None);
    let mut after = Vec::new();
    let mut it = words.into_iter().skip(1);
    while let Some(w) = it.next() {
        if !w.starts_with('-') || !after.is_empty() {
            // 첫 낱말은 거칠 서버, 그 뒤는 거기서 실행할 명령
            if dest.is_none() { dest = Some(w) } else { after.push(w) }
            continue;
        }
        // ssh의 한 글자 옵션은 묶거나 값을 붙여 쓸 수 있다: -qW %h:%p, -p2222
        let at = if ssh { w.char_indices().skip(1).find(|(_, c)| with_value.contains(&format!("-{c}").as_str())).map(|(i, _)| i) } else { None };
        let (flag, value) = match at {
            Some(i) if i + 1 < w.len() => (format!("-{}", &w[i..=i]), Some(w[i + 1..].to_string())),
            Some(i) => (format!("-{}", &w[i..=i]), Some(it.next()?)),
            None if with_value.contains(&w.as_str()) => (w, Some(it.next()?)),
            None => (w, None),
        };
        match flag.as_str() {
            "-W" | "-nc" => target = value,
            "-p" | "-P" => port = value,
            "-l" => user = value,
            "-i" => key = value,
            "-J" => first = value,
            "-load" => dest = value,
            "-F" | "-proxycmd" => return None,
            "-o" if value.as_ref()?.to_ascii_lowercase().starts_with("proxy") => return None,
            _ => {}
        }
    }
    let through = match target {
        Some(t) => after.is_empty() && ["%h:%p", "[%h]:%p", "%host:%port"].contains(&t.as_str()),
        // -W가 없던 때의 방식: 거칠 서버의 nc로 잇는다
        None => after.first().and_then(|w| w.rsplit('/').next()).is_some_and(|w| ["nc", "ncat", "netcat"].contains(&w)) && after.join(" ").contains("%h %p"),
    };
    let mut hop = parse_hop(&dest.filter(|_| through)?)?;
    hop.user = if hop.user.is_empty() { user.unwrap_or_default() } else { hop.user };
    hop.port = match port {
        Some(p) => Some(port_number(&p)?),
        None => hop.port,
    };
    let text = jump_text(&hop.user, &hop.host, hop.port)?;
    Some((first.map_or(text.clone(), |f| format!("{f},{text}")), key))
}

/// LocalForward 등의 인자 → (받는 주소, 받는 포트, 대상). 유닉스 소켓('/')이면 None.
/// 주소 칸을 비운 ":8080"은 모든 주소에서 받는다는 뜻이다 (앱에서는 *)
fn split_forward(args: &[String]) -> Option<(String, String, String)> {
    let dest = args.get(1).cloned().unwrap_or_default();
    match split_addr(args.first()?)?.as_slice() {
        [p] => Some((String::new(), p.clone(), dest)),
        [b, p] => Some((if b.is_empty() { "*".into() } else { b.clone() }, p.clone(), dest)),
        _ => None,
    }
}

/// %토큰과 ${환경 변수}를 푼다. 맨 앞의 %d는 홈 폴더이므로 "~"로 바꿔 다른 PC에서도 맞게 둔다. 모르는 것이 있으면 None
fn expand(s: &str, env: &Env, known: &dyn Fn(char) -> Option<String>) -> Option<String> {
    // 앞에서부터 한 번만 푼다. 값에 ${...}가 또 들어 있어도 글자 그대로 둔다 (자기 이름이 든 값이면 끝나지 않는다)
    let (mut text, mut rest) = (String::new(), s);
    while let Some(at) = rest.find("${") {
        let end = rest[at..].find('}')? + at;
        text.push_str(&rest[..at]);
        text.push_str(&(env.var)(&rest[at + 2..end])?);
        rest = &rest[end + 1..];
    }
    text.push_str(rest);
    if text.starts_with("%d/") || text.starts_with("%d\\") {
        text.replace_range(..2, "~");
    }
    expand_tokens(&text, &|c| match c {
        'd' => Some(env.home.to_string_lossy().to_string()),
        'u' => Some(env.user.clone()),
        _ => known(c),
    })
}

fn expand_tokens(s: &str, known: &dyn Fn(char) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '%' => match it.next()? {
                '%' => out.push('%'),
                t => out.push_str(&known(t)?),
            },
            c => out.push(c),
        }
    }
    Some(out)
}

/// 패턴 목록에 맞는가. '!'로 시작하는 것에 맞으면 다른 것이 맞아도 전체가 맞지 않은 것이 된다
fn matches_any<'a>(s: &str, patterns: impl Iterator<Item = &'a str>) -> bool {
    let mut hit = false;
    for p in patterns {
        match p.strip_prefix('!') {
            Some(p) if matches_glob(s, p) => return false,
            Some(_) => {}
            None => hit |= matches_glob(s, p),
        }
    }
    hit
}

/// '*'(아무것이나)와 '?'(한 글자)만 있는 패턴
pub fn matches_glob(s: &str, pattern: &str) -> bool {
    let (s, p) = (s.as_bytes(), pattern.as_bytes());
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while i < s.len() {
        if j < p.len() && p[j] == b'*' {
            star = Some((j, i));
            j += 1;
        } else if j < p.len() && (p[j] == b'?' || p[j] == s[i]) {
            i += 1;
            j += 1;
        } else if let Some((sj, si)) = star {
            j = sj + 1;
            i = si + 1;
            star = Some((sj, si + 1));
        } else {
            return false;
        }
    }
    p[j..].iter().all(|c| *c == b'*')
}

fn has_glob(s: &str) -> bool {
    s.contains(['*', '?'])
}

/// 경로의 어느 칸에나 *, ?를 쓸 수 있다. 점으로 시작하는 파일은 패턴도 점으로 시작할 때만. 결과는 글자 순서.
/// glob(7)의 [ ]는 다루지 않는다 (Include에 쓰는 일이 드물고, 그러면 "찾지 못한 Include"로 알려진다)
fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.components() {
        let text = part.as_os_str().to_string_lossy();
        if !has_glob(&text) {
            found.iter_mut().for_each(|p| p.push(part));
            continue;
        }
        let mut next = BTreeSet::new();
        for e in found.iter().flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten()) {
            let name = e.file_name().to_string_lossy().to_string();
            if (!name.starts_with('.') || text.starts_with('.')) && matches_glob(&name, &text) {
                next.insert(e.path());
            }
        }
        found = next.into_iter().collect();
    }
    found.retain(|p| p.exists());
    found
}
