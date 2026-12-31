//! 종료 확인: 끊길 것이 있으면 앱을 끄기 전에 화면에서 묻는다 (QuitDialog.svelte)
//!
//! - 키로 끄는 것(⌘Q, Alt+F4)은 실수로 눌리기 쉬워 늘 묻는다. 창의 닫기 단추나 메뉴로 끄는 것은 설정(confirm_close)에 따른다
//! - 끊길 것이 있는지는 화면이 미리 알려 둔다(quit_guard). 열린 것이 없거나 화면이 아직 뜨지 않았으면 바로 꺼진다
//! - 묻는 창이 뜨지 않으면(화면이 멎음) 운영체제의 창으로 대신 묻는다. 끌 수 없는 앱이 되면 안 된다
//! - 컴퓨터를 끄거나 로그아웃하는 것은 막지 않는다

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

static ASK_KEY: AtomicBool = AtomicBool::new(false);
static ASK_CLICK: AtomicBool = AtomicBool::new(false);
/// 끄기로 했다. 이제부터는 막지 않는다
static DECIDED: AtomicBool = AtomicBool::new(false);
/// 물은 횟수
static ASKED: AtomicU32 = AtomicU32::new(0);
/// 몇 번째 물음까지 화면에 떴는가
static SEEN: AtomicU32 = AtomicU32::new(0);

/// 화면이 알려 주는 것: 키로 끌 때와 눌러서 끌 때 물을지 (끊길 것이 없으면 둘 다 false)
#[tauri::command]
pub fn quit_guard(key: bool, click: bool) {
    ASK_KEY.store(key, SeqCst);
    ASK_CLICK.store(click, SeqCst);
}

/// 묻는 창이 화면에 떴다
#[tauri::command]
pub fn quit_seen() {
    SEEN.store(ASKED.load(SeqCst), SeqCst);
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    DECIDED.store(true, SeqCst);
    app.exit(0);
}

fn must_ask(key: bool) -> bool {
    !DECIDED.load(SeqCst) && if key { &ASK_KEY } else { &ASK_CLICK }.load(SeqCst)
}

/// 앱을 끄려고 한다. 물어야 하면 묻는 창을 띄우고 true를 돌려준다 (이번에는 끄지 않는다)
fn hold(app: &AppHandle, key: bool) -> bool {
    if !must_ask(key) {
        return false;
    }
    let asked = ASKED.fetch_add(1, SeqCst) + 1;
    // 창을 최소화했거나 숨긴 채로 Dock·작업 표시줄에서 끄면 묻는 창이 보이지 않는다
    if let Some(win) = app.get_webview_window("main") {
        if win.is_minimized().unwrap_or(false) {
            let _ = win.unminimize();
        }
        let _ = win.show();
        let _ = win.set_focus();
        // 다른 앱을 쓰는 중이면 앞으로 나오지 못할 수 있다 → Dock·작업 표시줄의 아이콘으로 알린다 (이미 앞에 있으면 아무 일도 없다)
        let _ = win.request_user_attention(Some(tauri::UserAttentionType::Critical));
    }
    let _ = app.emit("quit-request", key);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        if SEEN.load(SeqCst) < asked {
            ask_with_os(app);
        }
    });
    true
}

/// 화면이 멎어 있을 때 운영체제의 창으로 묻는다
fn ask_with_os(app: AppHandle) {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, SeqCst) {
        return;
    }
    // 저장소가 잠긴 채 멎었어도 창은 떠야 하므로 기다리지 않는다
    let english = app.state::<crate::AppState>().session_store.try_lock().is_ok_and(|s| s.settings.language == "en");
    let (text, quit, cancel) = if english {
        ("SeonTerm is not responding. Quit anyway? Every open connection will be closed.", "Quit", "Cancel")
    } else {
        ("SeonTerm이 응답하지 않습니다. 그래도 종료할까요? 열려 있는 연결이 모두 끊깁니다.", "종료", "취소")
    };
    let buttons = MessageDialogButtons::OkCancelCustom(quit.to_string(), cancel.to_string());
    let mut dialog = app.dialog().message(text).title("SeonTerm").buttons(buttons);
    // 앱 창에 붙인다. 붙이지 않으면 macOS에서는 앱과 따로 떠서, 앱이 꺼진 뒤에도 남는다
    if let Some(win) = app.get_webview_window("main") {
        dialog = dialog.parent(&win);
    }
    dialog.show(move |yes| {
        OPEN.store(false, SeqCst);
        if yes {
            quit_app(app);
        } else {
            // 화면이 돌아오면 늦게 뜰 앱의 창도 함께 닫는다 (취소했는데 또 묻지 않게)
            let _ = app.emit("quit-cancel", ());
        }
    });
}

/// 창을 닫으라고 한다 (macOS의 빨간 단추, Windows의 X·Alt+F4·작업 표시줄의 창 닫기)
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        if hold(window.app_handle(), alt_f4()) {
            api.prevent_close();
        }
    }
}

/// Alt+F4로 닫는 것인가. 보통은 화면이 키를 먼저 받아 처리하고(App.svelte), 화면에 포커스가 없을 때만 여기로 온다.
/// 닫으라는 뜻만 전해지므로 키가 눌려 있는지를 본다
#[cfg(windows)]
fn alt_f4() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    const VK_MENU: i32 = 0x12;
    const VK_F4: i32 = 0x73;
    // 눌려 있으면 맨 위 비트가 켜져서 음수다
    unsafe { GetAsyncKeyState(VK_MENU) < 0 || GetAsyncKeyState(VK_F4) < 0 }
}
#[cfg(not(windows))]
fn alt_f4() -> bool {
    false
}

/// macOS의 ⌘Q, 메뉴의 종료, Dock의 종료는 창을 닫지 않고 [NSApp terminate:]로 바로 끝난다.
/// 끝내도 되는지 묻는 applicationShouldTerminate:를 tao의 대리자가 만들어 두지 않아서, 앱을 켤 때 우리가 더한다
#[cfg(target_os = "macos")]
pub mod mac {
    use std::ffi::{c_char, c_void, CStr};
    use std::sync::OnceLock;
    use tauri::Manager;

    type Id = *mut c_void;
    type Sel = *mut c_void;
    /// NSApplicationTerminateReply
    const CANCEL: usize = 0;
    const NOW: usize = 1;

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn object_getClass(object: Id) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn class_addMethod(class: Id, name: Sel, imp: extern "C" fn(Id, Sel, Id) -> usize, types: *const c_char) -> bool;
        fn objc_msgSend();
    }

    /// `[object name]`. 받는 것이 nil이면 0이나 nil이 나온다
    pub unsafe fn send<R>(object: Id, name: &CStr) -> R {
        let f: extern "C" fn(Id, Sel) -> R = std::mem::transmute(objc_msgSend as *const ());
        f(object, sel_registerName(name.as_ptr()))
    }
    pub unsafe fn class(name: &CStr) -> Id {
        objc_getClass(name.as_ptr())
    }

    static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

    /// 앱을 켤 때 메인 스레드에서 한 번 부른다
    pub fn install(app: &tauri::AppHandle) {
        let _ = APP.set(app.clone());
        unsafe {
            let delegate: Id = send(send(class(c"NSApplication"), c"sharedApplication"), c"delegate");
            if !delegate.is_null() {
                let name = sel_registerName(c"applicationShouldTerminate:".as_ptr());
                class_addMethod(object_getClass(delegate), name, should_terminate, c"Q@:@".as_ptr());
            }
        }
    }

    extern "C" fn should_terminate(_: Id, _: Sel, ns_app: Id) -> usize {
        let Some(app) = APP.get() else { return NOW };
        let event = unsafe { apple_event() };
        if event.is_some_and(is_system_going_down) {
            return NOW;
        }
        // 메뉴에서 마우스로 고른 것만 눌러서 끄는 것이다. Dock의 종료는 애플 이벤트로 오는데, ⌘Tab으로 앱을 바꾸다 누른 Q와
        // 가려낼 수 없어 키로 끄는 것으로 친다 (Tab 바로 옆의 Q는 실수로 눌리기 쉽다)
        let click = event.is_none() && unsafe { just_clicked(ns_app) };
        let hold = if unsafe { sheet_open(app) } {
            // 파일을 고르는 창이 붙어 있으면 묻는 창이 그 뒤에 가려진다. 저장 창일 때 AppKit이 하는 것처럼 끄지 않고 둔다
            super::must_ask(!click)
        } else {
            super::hold(app, !click)
        };
        if hold {
            CANCEL
        } else {
            NOW
        }
    }

    /// 방금(1초 안) 마우스를 눌렀거나 뗐는가. currentEvent는 마지막으로 받은 사건이라 오래된 것일 수 있다
    unsafe fn just_clicked(ns_app: Id) -> bool {
        let event: Id = send(ns_app, c"currentEvent");
        // NSEventType 1~4: 왼쪽·오른쪽 단추를 누름, 뗌
        if event.is_null() || !(1..=4).contains(&send::<usize>(event, c"type")) {
            return false;
        }
        let now: f64 = send(send(class(c"NSProcessInfo"), c"processInfo"), c"systemUptime");
        now - send::<f64>(event, c"timestamp") < 1.0
    }

    unsafe fn sheet_open(app: &tauri::AppHandle) -> bool {
        let window = app.get_webview_window("main").and_then(|w| w.ns_window().ok()).unwrap_or(std::ptr::null_mut());
        !send::<Id>(window, c"attachedSheet").is_null()
    }

    /// 애플 이벤트로 끄는 것이면 그 까닭(kAEQuitReason). 까닭이 적혀 있지 않으면 0
    unsafe fn apple_event() -> Option<u32> {
        let event: Id = send(send(class(c"NSAppleEventManager"), c"sharedAppleEventManager"), c"currentAppleEvent");
        if event.is_null() {
            return None;
        }
        let attribute: extern "C" fn(Id, Sel, u32) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let reason = attribute(event, sel_registerName(c"attributeDescriptorForKeyword:".as_ptr()), u32::from_be_bytes(*b"why?"));
        Some(send(reason, c"typeCodeValue"))
    }

    /// 로그아웃, 재시동, 시스템 종료 (AERegistry.h의 kAELogOut, kAEReallyLogOut, kAERestart, kAEShowRestartDialog, kAEShutDown, kAEShowShutdownDialog, kAEQuitAll)
    fn is_system_going_down(reason: u32) -> bool {
        [b"logo", b"rlgo", b"rest", b"rrst", b"shut", b"rsdn", b"quia"].iter().any(|r| u32::from_be_bytes(**r) == reason)
    }
}
