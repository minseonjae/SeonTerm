//! 다른 앱이 남긴 파일의 글자 풀기. UTF-8이 아닐 수 있다 (한글 Windows의 ANSI는 코드 페이지 949). 글자표는 OS의 것을 쓴다

#[allow(dead_code)] // page와 unsure는 시험에서 본다
pub struct Decoded {
    pub text: String,
    /// 쓴 코드 페이지. None이면 UTF-8이나 UTF-16
    pub page: Option<u32>,
    /// 어느 방식인지 확실하지 않아서, 글자가 깨져 보이면 바꿀 수 있게 고르는 칸을 보여 줄지
    pub unsure: bool,
}

/// picked: 사용자가 고른 코드 페이지. fallback: UTF-8이 아닐 때 쓸 코드 페이지 (default_page)
pub fn decode(bytes: &[u8], picked: Option<u32>, fallback: u32) -> Decoded {
    let sure = |text| Decoded { text, page: None, unsure: false };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => return sure(String::from_utf8_lossy(rest).into_owned()),
        [0xFF, 0xFE, rest @ ..] => return sure(utf16(rest, u16::from_le_bytes)),
        [0xFE, 0xFF, rest @ ..] => return sure(utf16(rest, u16::from_be_bytes)),
        _ if bytes.is_ascii() => return sure(String::from_utf8_lossy(bytes).into_owned()),
        _ => {}
    }
    if let Some(page) = picked {
        return Decoded { text: by_line(bytes, page), page: Some(page), unsure: true };
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        // CP949로 적은 "체크"(C3 BC C5 A9)나 "회화"는 우연히 UTF-8로도 맞다. 진짜 UTF-8 한글·한자는 모두 세 바이트(U+0800 이상)이므로,
        // 두 바이트 글자뿐이고 그 코드 페이지로도 맞으면 코드 페이지로 본다
        let short_only = s.chars().all(|c| c < '\u{800}');
        if !(short_only && fallback != 1252 && ansi(bytes, fallback).is_some()) {
            return Decoded { text: s.to_string(), page: None, unsure: true };
        }
    }
    Decoded { text: by_line(bytes, fallback), page: Some(fallback), unsure: true }
}

/// 줄마다 따로 푼다: 한 줄이 깨졌어도(끝이 잘린 파일 등) 나머지는 제대로 읽는다.
/// '\n'(0x0A)은 어느 코드 페이지에서도 두 바이트 글자의 뒷바이트로 쓰이지 않는다
fn by_line(bytes: &[u8], page: u32) -> String {
    bytes.split_inclusive(|b| *b == b'\n').map(|l| ansi(l, page).unwrap_or_else(|| broken_line(l, page))).collect()
}

/// 풀 수 없는 바이트가 있는 줄: 풀리는 데까지 풀고 나머지는 �로 바꾼다
fn broken_line(line: &[u8], page: u32) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < line.len() {
        let n = if line[i] < 0x80 { 1 } else { 2.min(line.len() - i) };
        // macOS의 949 표에는 1998년에 더한 두 글자가 없다
        if let (949, [0xA2, x @ (0xE6 | 0xE7), ..]) = (page, &line[i..]) {
            out.push(if *x == 0xE6 { '€' } else { '®' });
            i += 2;
            continue;
        }
        match (1..=n).rev().find_map(|n| ansi(&line[i..i + n], page).map(|s| (n, s))) {
            Some((n, s)) => {
                out.push_str(&s);
                i += n;
            }
            None => {
                out.push('\u{FFFD}');
                i += 1;
            }
        }
    }
    out
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// UTF-8이 아닌 파일을 이 컴퓨터에서 먼저 어떻게 볼지. languages: 화면 언어와 OS 언어 ("ko-KR" 등, 앞이 먼저)
pub fn default_page(languages: &[&str]) -> u32 {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetACP() -> u32;
        }
        // 65001은 "UTF-8로 쓰기"를 켠 Windows. 그 전에 저장한 파일은 언어로 짐작한다
        let acp = unsafe { GetACP() };
        if acp != 65001 {
            return acp;
        }
    }
    let by = |l: &&str| {
        let l = l.to_lowercase();
        match l.split('-').next()? {
            "ko" => Some(949),
            "ja" => Some(932),
            "zh" => Some(if l.contains("tw") || l.contains("hk") || l.contains("hant") { 950 } else { 936 }),
            _ => None,
        }
    };
    languages.iter().find_map(by).unwrap_or(1252)
}

/// 코드 페이지 → 글. 잘못된 바이트가 있으면 None
#[cfg(target_os = "macos")]
pub fn ansi(bytes: &[u8], page: u32) -> Option<String> {
    use std::os::raw::c_void;
    #[repr(C)]
    struct CFRange {
        location: isize,
        length: isize,
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringConvertWindowsCodepageToEncoding(page: u32) -> u32;
        fn CFStringCreateWithBytes(alloc: *const c_void, bytes: *const u8, len: isize, encoding: u32, external: u8) -> *const c_void;
        fn CFStringGetLength(s: *const c_void) -> isize;
        fn CFStringGetCharacters(s: *const c_void, range: CFRange, buffer: *mut u16);
        fn CFRelease(cf: *const c_void);
    }
    unsafe {
        let encoding = CFStringConvertWindowsCodepageToEncoding(page);
        if encoding == u32::MAX {
            return None; // kCFStringEncodingInvalidId
        }
        let s = CFStringCreateWithBytes(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize, encoding, 0);
        if s.is_null() {
            return None;
        }
        let mut units = vec![0u16; CFStringGetLength(s) as usize];
        CFStringGetCharacters(s, CFRange { location: 0, length: units.len() as isize }, units.as_mut_ptr());
        CFRelease(s);
        String::from_utf16(&units).ok()
    }
}

#[cfg(windows)]
pub fn ansi(bytes: &[u8], page: u32) -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(page: u32, flags: u32, src: *const u8, len: i32, dst: *mut u16, cap: i32) -> i32;
    }
    const MB_ERR_INVALID_CHARS: u32 = 8;
    if bytes.is_empty() {
        return Some(String::new());
    }
    unsafe {
        let n = MultiByteToWideChar(page, MB_ERR_INVALID_CHARS, bytes.as_ptr(), bytes.len() as i32, std::ptr::null_mut(), 0);
        if n <= 0 {
            return None;
        }
        let mut units = vec![0u16; n as usize];
        MultiByteToWideChar(page, MB_ERR_INVALID_CHARS, bytes.as_ptr(), bytes.len() as i32, units.as_mut_ptr(), n);
        String::from_utf16(&units).ok()
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn ansi(_: &[u8], _: u32) -> Option<String> {
    None
}

/// 파일 하나를 글로 바꾼다: BOM → UTF-16 → UTF-8 → ANSI 차례로 본다
pub fn decode_file(bytes: &[u8], korean: bool) -> String {
    let body = match bytes {
        [0xFF, 0xFE, rest @ ..] => return utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => return utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => rest,
        // BOM 없는 UTF-16LE (영문으로 시작하면 짝수 번째 바이트가 0이다)
        [_, 0, _, 0, ..] => return utf16(bytes, u16::from_le_bytes),
        _ => bytes,
    };
    if let Ok(s) = std::str::from_utf8(body) {
        return s.to_string();
    }
    // UTF-8이 아니면 줄마다 따로 본다: 한 줄만 다른 인코딩이어도 나머지는 제대로 읽는다
    body.split_inclusive(|b| *b == b'\n').map(|l| decode_name(l, korean)).collect()
}

/// 짧은 글 하나(PuTTY 세션 이름 등). 어느 인코딩인지 적혀 있지 않으므로 짐작한다.
/// CP949의 "키"(C5 B0)는 UTF-8의 두 바이트 글자로도 읽히므로, 한글 환경에서는 한글처럼 세 바이트 이상인 글자뿐일 때만 UTF-8로 본다
pub fn decode_name(bytes: &[u8], korean: bool) -> String {
    let utf8 = std::str::from_utf8(bytes).ok();
    if let Some(s) = utf8 {
        if !korean || s.chars().all(|c| c.is_ascii() || c >= '\u{800}') {
            return s.to_string();
        }
    }
    ansi(bytes, 949)
        .or_else(|| utf8.map(str::to_string))
        // 어느 쪽도 아니면 서유럽 글자로 본다 (글자를 버리지 않게)
        .unwrap_or_else(|| bytes.iter().map(|&b| b as char).collect())
}

/// "%BC%AD" → 바이트. PuTTY와 같은 규칙: 뒤에 두 글자가 있으면 16진수로 본다
pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1).and_then(|c| hex(*c)), b.get(i + 2).and_then(|c| hex(*c))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}
