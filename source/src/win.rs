// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// win.rs — Windows frontend: low-level keyboard hook, candidate window,
// unicode commit via SendInput, tray icon. All offline, zero network.
//
// Built against windows-sys 0.52 (isize handle types).

#![cfg(windows)]

use crate::engine::{export_user_db, import_user_db, language_pack_by_name, Engine, Item};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, SelectObject, SetBkMode,
    SetTextColor, ValidateRect, DT_NOPREFIX, DT_SINGLELINE, HBRUSH, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, ReleaseCapture, SendInput, SetCapture, UnregisterHotKey,
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
};
use windows_sys::Win32::UI::Input::Ime::{
    ImmGetContext, ImmGetOpenStatus, ImmReleaseContext, ImmSetConversionStatus, ImmSetOpenStatus,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow,
    DispatchMessageW, GetClassNameW, GetCursorPos, GetDlgItem, GetForegroundWindow, GetMessageW,
    GetParent, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
    LoadImageW, MoveWindow, SendMessageW, SetDlgItemTextW, SetForegroundWindow,
    SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, UnhookWindowsHookEx,
    ES_AUTOVSCROLL, ES_MULTILINE, ES_PASSWORD, ES_READONLY, GUITHREADINFO, GWL_STYLE, HHOOK, HICON,
    HMENU, HWND_TOPMOST, IMAGE_ICON,
    IDC_ARROW, IDI_APPLICATION, LLKHF_INJECTED, LR_LOADFROMFILE, MSG, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WM_APP, WM_CAPTURECHANGED, WM_COMMAND, WM_DESTROY,
    WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_RBUTTONDOWN, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WM_PAINT, WNDCLASSW, WS_CHILD,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VSCROLL,
};

// ---------------------------------------------------------------------------
// state

struct State {
    enabled: bool,
    buffer: Vec<u8>, // lowercase letters
    items: Vec<Item>,
    page: usize,
    quote_open: bool,
    commits_since_save: u32,
}

struct App {
    engine: Engine,
    state: State,
    hwnd: HWND,
    dict_dir: PathBuf,
    /// Active language name (a dict file stem, e.g. "pinyin" / "jyutping").
    lang: String,
}

static APP: Mutex<Option<App>> = Mutex::new(None);
static SENDING: AtomicBool = AtomicBool::new(false);
static DEBUG: AtomicBool = AtomicBool::new(false);
static DBG_HWND: AtomicUsize = AtomicUsize::new(0);
static DBG_LOG: Mutex<String> = Mutex::new(String::new());
static DBG_LOG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static TASKBAR_CREATED: AtomicUsize = AtomicUsize::new(0);
// Whether the tray icon is currently registered with the shell (retried by
// the 1s timer until it succeeds, so startup never blocks on the tray).
static TRAY_ADDED: AtomicBool = AtomicBool::new(false);
// Ctrl+Alt+Shift chord tracking: armed when Shift goes down while Ctrl and Alt
// are held and no other key is pressed; toggles CN/EN when Shift is released.
static TOGGLE_ARMED: AtomicBool = AtomicBool::new(false);
// Candidate window dragging: DRAG_ACTIVE while the left button is held on the
// candidate window, DRAG_MANUAL once the user has moved it (so auto-positioning
// leaves it where they put it, until the candidate list is dismissed).
static DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);
static DRAG_MANUAL: AtomicBool = AtomicBool::new(false);
// (cursor x, cursor y, window x, window y) captured at mouse-down
static DRAG_START: Mutex<(i32, i32, i32, i32)> = Mutex::new((0, 0, 0, 0));

const MENU_DEBUG: isize = 1003;
const MENU_ABOUT: isize = 1004;
const MENU_EXPORT_USER: isize = 1005;
const MENU_IMPORT_USER: isize = 1006;
const WM_APP_LOG: u32 = WM_APP + 3;
const HOTKEY_DEBUG: i32 = 1;
const DBG_CAP_CHARS: usize = 120_000;

fn debug_on() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

/// True when `hwnd` looks like a password field: a native EDIT/RichEdit control
/// with ES_PASSWORD or a password mask character, or a class named *password*.
/// Best effort — browser/UWP password inputs expose no ES_PASSWORD and would
/// additionally need UI Automation.
unsafe fn window_is_password(hwnd: HWND) -> bool {
    if hwnd == 0 {
        return false;
    }
    if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & ES_PASSWORD as u32 != 0 {
        return true;
    }
    // EM_GETPASSWORDCHAR (0x00D2): non-zero when the control masks input
    const EM_GETPASSWORDCHAR: u32 = 0x00D2;
    if SendMessageW(hwnd, EM_GETPASSWORDCHAR, 0, 0) != 0 {
        return true;
    }
    let mut buf = [0u16; 64];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n > 0 {
        let cls = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
        if cls.contains("password") {
            return true;
        }
    }
    false
}

/// True when the focus is a password field, in which case the debug log must
/// record nothing at all (no event, no timing, no candidate).
unsafe fn in_password_field() -> bool {
    let fg = GetForegroundWindow();
    if fg == 0 {
        return false;
    }
    let mut gti: GUITHREADINFO = std::mem::zeroed();
    gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let mut pid: u32 = 0;
    let tid = GetWindowThreadProcessId(fg, &mut pid);
    let mut h: HWND = 0;
    if tid != 0 && wm::GetGUIThreadInfo(tid, &mut gti) != 0 {
        h = gti.hwndFocus;
        if h == 0 {
            h = gti.hwndCaret;
        }
    }
    let mut cur = h;
    let mut depth = 0;
    while cur != 0 && depth < 6 {
        if window_is_password(cur) {
            return true;
        }
        cur = GetParent(cur);
        depth += 1;
    }
    false
}

/// Append one line to the debug pane + debug.log. No-op when debug is off.
///
/// Privacy rules for everything passed here:
///   * log only event type / timing / candidate index (and numeric scores),
///   * never log the typed letters, key values, committed text or candidate text,
///   * log nothing at all while the focus is a password field.
fn debug_log(line: String) {
    if !debug_on() {
        return;
    }
    if unsafe { in_password_field() } {
        return;
    }
    let stamped = format!("[{:?}] {}\r\n", std::time::SystemTime::now(), line);
    {
        let mut buf = DBG_LOG.lock().unwrap_or_else(|e| e.into_inner());
        buf.push_str(&stamped);
        if buf.len() > DBG_CAP_CHARS {
            let cut = buf.len() - DBG_CAP_CHARS;
            let pos = buf[cut..].find('\n').map(|p| cut + p + 1).unwrap_or(cut);
            buf.drain(..pos);
        }
        let snapshot = buf.clone();
        let hwnd = DBG_HWND.load(Ordering::Relaxed) as HWND;
        drop(buf);
        if hwnd != 0 {
            unsafe {
                SetDlgItemTextW(hwnd, 1, to_wide_null(&snapshot).as_ptr());
            }
        }
    }
    if let Ok(Some(p)) = DBG_LOG_PATH.lock().map(|g| g.clone()) {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
            let _ = f.write_all(stamped.as_bytes());
        }
    }
}

/// UTF-16 with a trailing NUL. Note: the NUL matters — it is passed straight to
/// Win32 APIs (SetDlgItemTextW, CreateWindowExW) that read until NUL, so a
/// missing terminator would read past the end of this buffer.
fn to_wide_null(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

/// Force the foreground thread's system IME (e.g. Microsoft Pinyin) into
/// English/alphanumeric state so it doesn't fight PinyinIME over keystrokes.
///
/// Two knobs are set: the IME open/close flag (closed = English) and the
/// conversion mode (0 = IME_CMODE_ALPHANUMERIC). Some IMEs only respect one of
/// the two, so both are forced. Called on toggle-to-Chinese, on every keystroke
/// while Chinese mode is active, and on a 1s timer to re-assert if another
/// input method or the user re-opens a Chinese IME.
unsafe fn ensure_ime_english() {
    let fg = GetForegroundWindow();
    if fg == 0 {
        return;
    }
    let himc = ImmGetContext(fg);
    if himc == 0 {
        return;
    }
    if ImmGetOpenStatus(himc) != 0 {
        ImmSetOpenStatus(himc, 0); // close IME -> English
    }
    ImmSetConversionStatus(himc, 0, 0); // alphanumeric conversion mode
    ImmReleaseContext(fg, himc);
}

/// True when the current process runs at Low integrity level — e.g. started
/// from a sandbox / restricted shell. In that case Windows refuses
/// Shell_NotifyIcon (no tray icon) and UIPI blocks input injection into
/// normal (Medium-IL) apps, so the IME would appear completely dead.
/// A normal double-click from Explorer runs at Medium integrity.
unsafe fn is_low_integrity() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut tok: HANDLE = 0;
    if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 || tok == 0 {
        return false;
    }
    let mut len: u32 = 0;
    GetTokenInformation(tok, TokenIntegrityLevel, std::ptr::null_mut(), 0, &mut len);
    if len == 0 {
        CloseHandle(tok);
        return false;
    }
    let mut buf: Vec<u8> = vec![0; len as usize];
    let ok = GetTokenInformation(
        tok,
        TokenIntegrityLevel,
        buf.as_mut_ptr() as *mut std::ffi::c_void,
        len,
        &mut len,
    );
    CloseHandle(tok);
    if ok == 0 {
        return false;
    }
    let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
    let sid = label.Label.Sid;
    if sid.is_null() {
        return false;
    }
    let cnt = *GetSidSubAuthorityCount(sid) as u32;
    if cnt == 0 {
        return false;
    }
    let rid = *GetSidSubAuthority(sid, cnt - 1);
    rid < 0x2000 // below SECURITY_MANDATORY_MEDIUM_RID => Low / untrusted
}

/// Warn and stop when launched at Low integrity (it cannot work there).
fn abort_if_low_integrity() -> bool {
    if unsafe { is_low_integrity() } {
        unsafe {
            MessageBoxSimple(
                "PinyinIME 正以「低完整性级别」运行：\n\
                 Windows 会拒绝添加托盘图标，也无法把文字输入到普通窗口，所以看起来完全不能用。\n\n\
                 常见原因：exe 继承了所在目录的低完整性标签（例如本机 C:\\Apps\\dsh 被标为 Low）。\n\
                 修复：在普通（非沙箱）PowerShell 里执行\n\
                 icacls \"<PinyinIME所在目录>\" /setintegritylevel (OI)(CI)Medium /T\n\
                 再重新启动 PinyinIME.exe；或改用管理员安装程序安装的副本。",
            );
        }
        return true;
    }
    false
}

// standard values not exported by windows-sys 0.52 under these names
const MOD_ALT: u32 = 0x1;
const MOD_CONTROL: u32 = 0x2;
const MF_CHECKED: u32 = 0x8;
const MF_STRING: u32 = 0x0;
const MF_POPUP: u32 = 0x10;
const MF_SEPARATOR: u32 = 0x800;
// Language submenu ids occupy [MENU_LANG_BASE, MENU_LANG_BASE + 100).
const MENU_LANG_BASE: isize = 1100;

const WM_APP_UPDATE: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
const ID_TRAY: u32 = 1;
const MENU_TOGGLE: isize = 1001;
const MENU_EXIT: isize = 1002;
const TIMER_SAVE: usize = 7;
const TIMER_TOP: usize = 8;
const TIMER_IME: usize = 9;
const TRAY_TIP: &str = "拼音IME - Ctrl+Alt+Shift 切换中英";

const PAGE_SIZE: usize = 9;
const MAX_ITEMS: usize = 45;

fn punct_char(vk: u32, shift: bool, quote_open: &mut bool) -> Option<Vec<u16>> {
    let ch = match (vk, shift) {
        (0xBC, false) => '，', // ,
        (0xBE, false) => '。', // .
        (0xBA, false) => '；', // ;
        (0xBA, true) => '：',  // :
        (0xBF, true) => '？',  // ? (shift+/)
        (0x31, true) => '！',  // !
        (0xDE, false) => {
            let c = if *quote_open { '’' } else { '‘' };
            *quote_open = !*quote_open;
            c
        }
        (0xDE, true) => {
            let c = if *quote_open { '”' } else { '“' };
            *quote_open = !*quote_open;
            c
        }
        _ => return None,
    };
    Some(vec![ch as u16])
}

// ---------------------------------------------------------------------------
// language switching

/// Per-language user-model file. The default language keeps the historical
/// `user.db` name; other languages get their own `user.<lang>.db` so word ids
/// from one dictionary never load into another.
fn user_db_path(dir: &std::path::Path, lang: &str) -> PathBuf {
    if lang == "pinyin" {
        dir.join("user.db")
    } else {
        dir.join(format!("user.{lang}.db"))
    }
}

fn lang_label(lang: &str) -> &str {
    match lang {
        "pinyin" => "中文拼音",
        "jyutping" => "粤语拼音 (Jyutping)",
        other => other,
    }
}

/// Languages selectable from the tray menu: every `dict/<lang>.bin` whose stem
/// resolves to a known language pack. `pinyin` sorts first.
fn avail_languages(dir: &std::path::Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir.join("dict")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("bin") {
                continue;
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                if language_pack_by_name(stem).is_some() && !out.iter().any(|x| x == stem) {
                    out.push(stem.to_string());
                }
            }
        }
    }
    out.sort_by(|a, b| {
        let ka = if a == "pinyin" { 0 } else { 1 };
        let kb = if b == "pinyin" { 0 } else { 1 };
        ka.cmp(&kb).then(a.cmp(b))
    });
    out
}

/// Resolve the persisted language (lang.txt) against the available dicts,
/// falling back to the built-in default `pinyin`.
fn resolve_startup_lang(dir: &std::path::Path) -> String {
    let saved = std::fs::read_to_string(dir.join("lang.txt"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(lang) = saved {
        if language_pack_by_name(&lang).is_some() && dir.join("dict").join(format!("{lang}.bin")).exists() {
            return lang;
        }
    }
    "pinyin".to_string()
}

fn switch_language(hwnd: HWND, lang: String) {
    let dir = match APP.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(a) => a.dict_dir.clone(),
        None => return,
    };
    if APP
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|a| a.lang == lang)
        .unwrap_or(false)
    {
        return;
    }
    let pack = match language_pack_by_name(&lang) {
        Some(p) => p,
        None => return,
    };
    let base = dir.join("dict").join(format!("{lang}.bin"));
    let ext = dir.join("data").join(format!("{lang}.bin"));
    let mut engine = match Engine::load_with_pack(&base, pack) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("switch language {lang} failed: {e}");
            return;
        }
    };
    engine.load_user_model(&user_db_path(&dir, &lang));
    {
        let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(app) = guard.as_mut() {
            if app.state.commits_since_save > 0 {
                let old_db = user_db_path(&app.dict_dir, &app.lang);
                app.engine.save_user_model(&old_db);
            }
            app.engine = engine;
            app.lang = lang.clone();
            app.state.buffer.clear();
            app.state.items.clear();
            app.state.page = 0;
            app.state.commits_since_save = 0;
        }
    }
    let _ = std::fs::write(dir.join("lang.txt"), &lang);
    if ext.exists() {
        spawn_ext_merge(base, ext, lang.clone());
    }
    unsafe { wm::PostMessageW(hwnd, WM_APP_UPDATE, 0, 0) };
}

/// Load base + extension with `lang`'s pack on a background thread and hot-swap
/// the merged engine in, only if the language is still active when it finishes.
fn spawn_ext_merge(base: PathBuf, ext: PathBuf, lang: String) {
    std::thread::spawn(move || {
        let pack = match language_pack_by_name(&lang) {
            Some(p) => p,
            None => return,
        };
        match Engine::load_with_ext_pack(&base, &ext, pack) {
            Ok(mut merged) => {
                let hwnd = {
                    let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
                    match guard.as_mut() {
                        Some(app) if app.lang == lang => {
                            merged.transfer_user_model_from(&app.engine);
                            app.engine = merged;
                            Some(app.hwnd)
                        }
                        _ => None,
                    }
                };
                if let Some(hwnd) = hwnd {
                    unsafe { wm::PostMessageW(hwnd, WM_APP_UPDATE, 0, 0) };
                }
            }
            Err(e) => eprintln!("ext dict merge failed: {e}"),
        }
    });
}

// ---------------------------------------------------------------------------
// entry

pub fn run() {
    // A Low-integrity process (started from a sandbox/restricted shell) can
    // neither add a tray icon nor inject input into normal apps — bail out
    // with an explanation instead of looking "dead".
    if abort_if_low_integrity() {
        return;
    }
    unsafe {
        // Single instance: a session-local named mutex. A second copy would
        // install a second WH_KEYBOARD_LL hook and double-handle every key, so
        // bail out immediately if an instance is already running.
        let mutex_name: Vec<u16> = "Local\\PinyinIME_SingleInstance\0".encode_utf16().collect();
        let single_mutex: HANDLE = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if single_mutex == 0 || GetLastError() == ERROR_ALREADY_EXISTS {
            if single_mutex != 0 {
                CloseHandle(single_mutex);
            }
            MessageBoxSimple("拼音IME 已在运行：请勿重复启动。退出请在托盘图标上点右键 → 退出");
            return;
        }

        let hinst: HINSTANCE = GetModuleHandleW(std::ptr::null());

        let exe = exe_path();
        let dir = exe.parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf();
        // Language selection: persisted in lang.txt (default "pinyin").
        // dict/<lang>.bin is the always-loaded base; data/<lang>.bin is an
        // optional extension merged in the background (two-stage load).
        let lang = resolve_startup_lang(&dir);
        let dict_path = dir.join("dict").join(format!("{lang}.bin"));
        let ext_path = dir.join("data").join(format!("{lang}.bin"));
        // Stage 1: load the base dict synchronously so the IME is ready fast.
        let pack = language_pack_by_name(&lang)
            .unwrap_or_else(|| Box::new(crate::engine::PinyinPack));
        let engine = match Engine::load_with_pack(&dict_path, pack) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("FATAL: cannot load dict {:?}: {}", dict_path, e);
                MessageBoxSimple(&format!("词典 dict/{lang}.bin 加载失败"));
                return;
            }
        };

        let mut app = App {
            engine,
            state: State {
                enabled: true,
                buffer: Vec::new(),
                items: Vec::new(),
                page: 0,
                quote_open: false,
                commits_since_save: 0,
            },
            hwnd: 0,
            dict_dir: dir.clone(),
            lang: lang.clone(),
        };
        app.engine.load_user_model(&user_db_path(&dir, &lang));

        let class_name: Vec<u16> = "PinyinIME_Cand\0".encode_utf16().collect();
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class_name.as_ptr();
        wc.hCursor = wm::LoadCursorW(0, IDC_ARROW);
        wc.hIcon = wm::LoadIconW(0, IDI_APPLICATION);
        wm::RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as u32,
            class_name.as_ptr(),
            std::ptr::null(),
            WS_POPUP as u32,
            0,
            0,
            440,
            120,
            0,
            0 as HMENU,
            hinst,
            std::ptr::null(),
        );
        if hwnd == 0 {
            MessageBoxSimple("候选窗口创建失败，无法显示托盘图标");
            return;
        }
        app.hwnd = hwnd;

        // Register the "TaskbarCreated" message so we can re-add the icon
        // after Explorer restarts (or if it wasn't ready at startup).
        let taskbar_created: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
        TASKBAR_CREATED.store(wm::RegisterWindowMessageW(taskbar_created.as_ptr()) as usize, Ordering::SeqCst);

        *APP.lock().unwrap_or_else(|e| e.into_inner()) = Some(app);

        {
            let p = dir.join("debug.log");
            *DBG_LOG_PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
        }

        add_tray_icon(hwnd, TRAY_TIP);
        unsafe {
            RegisterHotKey(hwnd, HOTKEY_DEBUG, (MOD_CONTROL | MOD_ALT) as u32, 0x44); // Ctrl+Alt+D
        }

        let hook: HHOOK = wm::SetWindowsHookExW(wm::WH_KEYBOARD_LL as i32, Some(keybd_proc), hinst, 0);
        if hook == 0 {
            eprintln!("FATAL: SetWindowsHookExW failed");
            return;
        }

        // Stage 2: merge the extension dict on a background thread and hot-swap
        // it into the running engine when ready (startup stays snappy).
        if ext_path.exists() {
            spawn_ext_merge(dict_path.clone(), ext_path.clone(), lang.clone());
        }

        SetTimer(hwnd, TIMER_SAVE, 30_000, None);
        SetTimer(hwnd, TIMER_TOP, 200, None);
        SetTimer(hwnd, TIMER_IME, 1_000, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        UnhookWindowsHookEx(hook);
        remove_tray_icon(hwnd);

        let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(app) = guard.as_mut() {
            app.engine.save_user_model(&user_db_path(&app.dict_dir, &app.lang));
        }

        CloseHandle(single_mutex);
    }
}

// ---------------------------------------------------------------------------
// tray-only companion for the TSF text service
//
// A TSF text service is an in-proc DLL with no process/UI of its own, so it
// cannot own a tray icon. This tiny companion (PinyinIMETray.exe) provides the
// tray icon + right-click menu (关于/版本, 退出) without installing any keyboard
// hook — the actual typing is done by the registered TSF input method.

pub fn run_tray_only() {
    if abort_if_low_integrity() {
        return;
    }
    unsafe {
        let mutex_name: Vec<u16> = "Local\\PinyinIME_Tray_SingleInstance\0".encode_utf16().collect();
        let single_mutex: HANDLE = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if single_mutex == 0 || GetLastError() == ERROR_ALREADY_EXISTS {
            if single_mutex != 0 {
                CloseHandle(single_mutex);
            }
            MessageBoxSimple("拼音IME 托盘已在运行：请在托盘图标上点右键。");
            return;
        }

        let hinst: HINSTANCE = GetModuleHandleW(std::ptr::null());
        let class_name: Vec<u16> = "PinyinIME_TrayHost\0".encode_utf16().collect();
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(tray_wnd_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class_name.as_ptr();
        wc.hCursor = wm::LoadCursorW(0, IDC_ARROW);
        wc.hIcon = wm::LoadIconW(0, IDI_APPLICATION);
        wm::RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW as u32,
            class_name.as_ptr(),
            std::ptr::null(),
            WS_POPUP as u32,
            0,
            0,
            0,
            0,
            0,
            0 as HMENU,
            hinst,
            std::ptr::null(),
        );
        if hwnd == 0 {
            MessageBoxSimple("托盘窗口创建失败");
            CloseHandle(single_mutex);
            return;
        }

        let taskbar_created: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
        TASKBAR_CREATED.store(
            wm::RegisterWindowMessageW(taskbar_created.as_ptr()) as usize,
            Ordering::SeqCst,
        );

        // Tray-only process: retry here (no keyboard hook depends on this loop).
        for _ in 0..10 {
            add_tray_icon(hwnd, "PinyinIME 输入法（右键：关于/退出）");
            if TRAY_ADDED.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        remove_tray_icon(hwnd);
        CloseHandle(single_mutex);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        match msg {
            WM_APP_TRAY => {
                let msg_id = lparam as u32 & 0xFFFF;
                if msg_id == WM_RBUTTONDOWN {
                    show_tray_only_menu(hwnd);
                }
                0
            }
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as isize;
                if id == MENU_ABOUT {
                    show_about();
                } else if id == MENU_EXIT {
                    DestroyWindow(hwnd);
                } else if id == MENU_EXPORT_USER {
                    tray_export_user();
                } else if id == MENU_IMPORT_USER {
                    tray_import_user();
                }
                0
            }
            WM_DESTROY => {
                wm::PostQuitMessage(0);
                0
            }
            _ if msg as usize == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                TRAY_ADDED.store(false, Ordering::SeqCst);
                add_tray_icon(hwnd, "PinyinIME 输入法（右键：关于/退出）");
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }));
    match result {
        Ok(v) => v,
        Err(_) => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_tray_only_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    let t_export: Vec<u16> = "导出用户数据…\0".encode_utf16().collect();
    let t_import: Vec<u16> = "导入用户数据…\0".encode_utf16().collect();
    let t_about: Vec<u16> = "关于 PinyinIME（版本）…\0".encode_utf16().collect();
    let t_exit: Vec<u16> = "退出托盘\0".encode_utf16().collect();
    AppendMenuW(menu, 0, MENU_EXPORT_USER as usize, t_export.as_ptr());
    AppendMenuW(menu, 0, MENU_IMPORT_USER as usize, t_import.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, 0, MENU_ABOUT as usize, t_about.as_ptr());
    AppendMenuW(menu, 0, MENU_EXIT as usize, t_exit.as_ptr());
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(menu, 0x0080 | 0x0002, pt.x, pt.y, 0, hwnd, std::ptr::null());
    DestroyMenu(menu);
}

/// Path of the TSF version's own user model (`user.tsf.db` next to the exe).
fn tsf_user_db_path() -> PathBuf {
    let mut p = exe_path();
    p.set_file_name("user.tsf.db");
    p
}

unsafe fn tray_export_user() {
    let src = tsf_user_db_path();
    if !src.exists() {
        MessageBoxSimple("还没有可导出的用户数据（user.tsf.db 不存在）。");
        return;
    }
    let mut out = exe_path();
    out.set_file_name("user.migrate.db");
    match export_user_db(&src, &out) {
        Ok(()) => MessageBoxSimple(&format!("已导出用户数据到：\n{}", out.display())),
        Err(e) => MessageBoxSimple(&format!("导出失败：{e}")),
    }
}

unsafe fn tray_import_user() {
    let mut src = exe_path();
    src.set_file_name("user.migrate.db");
    if !src.exists() {
        MessageBoxSimple(&format!("未找到迁移文件：\n{}", src.display()));
        return;
    }
    let dst = tsf_user_db_path();
    match import_user_db(&src, &dst) {
        Ok(()) => MessageBoxSimple("导入成功；TSF 版用户模型文件已更新（下次加载生效）。"),
        Err(e) => MessageBoxSimple(&format!("导入失败：{e}")),
    }
}

unsafe fn MessageBoxSimple(text: &str) {
    let mut t: Vec<u16> = text.encode_utf16().collect();
    t.push(0);
    let mut cap: Vec<u16> = "PinyinIME\0".encode_utf16().collect();
    wm::MessageBoxW(0, t.as_ptr(), cap.as_mut_ptr(), 0);
}

/// Public message box for the CLI paths in main.rs.
pub fn info_box(text: &str) {
    unsafe { MessageBoxSimple(text) }
}

/// Show the version + copyright box (tray menu → 关于).
unsafe fn show_about() {
    let text = format!(
        "PinyinIME —— 本地离线拼音输入法\n\
         版本: v{}\n\
         \n\
         Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>\n\
         author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.\n\
         许可: Apache License 2.0\n\
         \n\
         完全离线：零网络请求、零外部依赖。",
        env!("CARGO_PKG_VERSION"),
    );
    MessageBoxSimple(&text);
}

/// True if a PinyinIME GUI instance currently holds the single-instance mutex.
pub fn single_instance_running() -> bool {
    unsafe {
        let name: Vec<u16> = "Local\\PinyinIME_SingleInstance\0".encode_utf16().collect();
        let m = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if m == 0 {
            return false;
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        CloseHandle(m);
        exists
    }
}

const MIGRATE_FILE: &str = "user.migrate.db";

/// Tray menu → 导出用户数据: write the current language's user model to a
/// portable, signed `user.migrate.db` next to the exe.
unsafe fn menu_export_user() {
    let (dir, lang) = match APP.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(a) => (a.dict_dir.clone(), a.lang.clone()),
        None => return,
    };
    let src = user_db_path(&dir, &lang);
    if !src.exists() {
        MessageBoxSimple("还没有可导出的用户数据（user.db 不存在）。");
        return;
    }
    let out = dir.join(MIGRATE_FILE);
    match export_user_db(&src, &out) {
        Ok(()) => MessageBoxSimple(&format!("已导出用户数据到：\n{}", out.display())),
        Err(e) => MessageBoxSimple(&format!("导出失败：{e}")),
    }
}

/// Tray menu → 导入用户数据: verify the signed `user.migrate.db`, re-encrypt it
/// for this machine, and reload the running engine.
unsafe fn menu_import_user() {
    let (dir, lang) = match APP.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some(a) => (a.dict_dir.clone(), a.lang.clone()),
        None => return,
    };
    let src = dir.join(MIGRATE_FILE);
    if !src.exists() {
        MessageBoxSimple(&format!("未找到迁移文件：\n{}", src.display()));
        return;
    }
    let dst = user_db_path(&dir, &lang);
    match import_user_db(&src, &dst) {
        Ok(()) => {
            // Drop the APP guard BEFORE the message box: MessageBox pumps
            // messages (WM_TIMER etc.), whose handlers also lock APP. Holding
            // the guard across MessageBoxSimple deadlocks the UI thread.
            {
                let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(app) = guard.as_mut() {
                    app.engine.reload_user_model(&dst);
                }
            }
            MessageBoxSimple("导入成功，用户模型已重新加载。");
        }
        Err(e) => MessageBoxSimple(&format!("导入失败：{e}")),
    }
}

fn exe_path() -> PathBuf {
    unsafe {
        let mut buf = [0u16; 1024];
        let n = GetModuleFileNameW(0 as HINSTANCE, buf.as_mut_ptr(), buf.len() as u32) as usize;
        String::from_utf16_lossy(&buf[..n]).into()
    }
}

/// Load the app icon from `PinyinIME.ico` next to the exe, falling back to the
/// system default application icon. Returns (icon, owned): an owned icon (loaded
/// from file) must be DestroyIcon'd; the shared default must NOT be destroyed.
fn load_app_icon() -> (HICON, bool) {
    unsafe {
        let mut path = exe_path();
        path.set_file_name("PinyinIME.ico");
        let wide = to_wide_null(path.to_string_lossy().as_ref());
        let h = LoadImageW(0, wide.as_ptr(), IMAGE_ICON, 0, 0, LR_LOADFROMFILE);
        if h != 0 {
            (h as HICON, true)
        } else {
            (wm::LoadIconW(0, IDI_APPLICATION), false)
        }
    }
}

// ---------------------------------------------------------------------------
// tray

unsafe fn add_tray_icon(hwnd: HWND, tip_text: &str) {
    if hwnd == 0 {
        eprintln!("tray: invalid window handle, cannot add icon");
        return;
    }
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    // cbSize MUST be set: without it Shell_NotifyIconW may fail and the
    // icon never appears (this was the bug — it was left as 0).
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = ID_TRAY;
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    let (hicon, owned) = load_app_icon();
    nid.hIcon = hicon;
    let mut tip: Vec<u16> = tip_text.encode_utf16().collect();
    tip.push(0);
    let n = tip.len().min(nid.szTip.len());
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    // One attempt only. If the shell/tray isn't ready yet (early logon, or
    // Explorer restarting) the caller retries: the main loop retries from the
    // 1s timer, so IMPORTANTLY this must not sleep — blocking here would delay
    // the message loop (and therefore the keyboard hook) by seconds.
    let added = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
    // The shell keeps its own copy; free an icon we loaded from a file.
    if owned {
        DestroyIcon(hicon);
    }
    if added {
        TRAY_ADDED.store(true, Ordering::SeqCst);
    } else {
        eprintln!("tray: Shell_NotifyIconW(NIM_ADD) failed");
    }
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.hWnd = hwnd;
    nid.uID = ID_TRAY;
    Shell_NotifyIconW(NIM_DELETE, &nid);
    TRAY_ADDED.store(false, Ordering::SeqCst);
}

unsafe fn show_balloon(hwnd: HWND, title: &str, text: &str) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = ID_TRAY;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;

    let title_u16: Vec<u16> = title.encode_utf16().collect();
    let text_u16: Vec<u16> = text.encode_utf16().collect();
    let nt = title_u16.len().min(63);
    let nx = text_u16.len().min(255);
    nid.szInfoTitle[..nt].copy_from_slice(&title_u16[..nt]);
    nid.szInfo[..nx].copy_from_slice(&text_u16[..nx]);

    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

// ---------------------------------------------------------------------------
// candidate window

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
    match msg {
        WM_PAINT => {
            let mut ps: windows_sys::Win32::Graphics::Gdi::PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            paint_candidates(hdc, &ps.rcPaint);
            EndPaint(hwnd, &ps);
            0
        }
        WM_APP_UPDATE => {
            update_window_position(hwnd);
            let show = {
                let guard = APP.lock().unwrap_or_else(|e| e.into_inner());
                match guard.as_ref() {
                    Some(app) => app.state.enabled && !app.state.buffer.is_empty(),
                    None => false,
                }
            };
            if !show {
                // list dismissed: forget the manual drag position, next session
                // follows the caret again
                DRAG_MANUAL.store(false, Ordering::Relaxed);
            }
            ShowWindow(hwnd, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_APP_TRAY => {
            let msg_id = lparam as u32 & 0xFFFF;
            if msg_id == WM_RBUTTONDOWN {
                show_tray_menu(hwnd);
            }
            0
        }
        // --- drag the candidate window with the left mouse button ---
        WM_LBUTTONDOWN => {
            let mut pt: POINT = std::mem::zeroed();
            GetCursorPos(&mut pt);
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut rc);
            *DRAG_START.lock().unwrap_or_else(|e| e.into_inner()) = (pt.x, pt.y, rc.left, rc.top);
            DRAG_ACTIVE.store(true, Ordering::Relaxed);
            DRAG_MANUAL.store(true, Ordering::Relaxed);
            SetCapture(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            if DRAG_ACTIVE.load(Ordering::Relaxed) {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                let (sx, sy, wx, wy) = *DRAG_START.lock().unwrap_or_else(|e| e.into_inner());
                let nx = wx + (pt.x - sx);
                let ny = wy + (pt.y - sy);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    nx,
                    ny,
                    0,
                    0,
                    (SWP_NOSIZE | SWP_NOACTIVATE) as u32,
                );
            }
            0
        }
        WM_LBUTTONUP => {
            if DRAG_ACTIVE.load(Ordering::Relaxed) {
                DRAG_ACTIVE.store(false, Ordering::Relaxed);
                ReleaseCapture();
            }
            0
        }
        WM_CAPTURECHANGED => {
            DRAG_ACTIVE.store(false, Ordering::Relaxed);
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as isize;
            if id == MENU_TOGGLE {
                toggle_enabled();
            } else if id == MENU_DEBUG {
                toggle_debug();
            } else if id == MENU_EXIT {
                debug_log("exit requested".into());
                DestroyWindow(hwnd);
            } else if id == MENU_ABOUT {
                show_about();
            } else if id == MENU_EXPORT_USER {
                menu_export_user();
            } else if id == MENU_IMPORT_USER {
                menu_import_user();
            } else if id >= MENU_LANG_BASE && id < MENU_LANG_BASE + 100 {
                let idx = (id - MENU_LANG_BASE) as usize;
                let langs = APP
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map(|a| avail_languages(&a.dict_dir))
                    .unwrap_or_default();
                if let Some(lang) = langs.get(idx) {
                    switch_language(hwnd, lang.clone());
                }
            }
            0
        }
        WM_HOTKEY => {
            if wparam == HOTKEY_DEBUG as usize {
                toggle_debug();
            }
            0
        }
        WM_APP_LOG => {
            let snapshot = DBG_LOG.lock().unwrap_or_else(|e| e.into_inner()).clone();
            SetDlgItemTextW(hwnd, 1, to_wide_null(&snapshot).as_ptr());
            0
        }
        WM_SIZE => {
            let w = (lparam & 0xFFFF) as i32;
            let h = ((lparam >> 16) & 0xFFFF) as i32;
            wm::MoveWindow(
                GetDlgItem(hwnd, 1),
                0,
                0,
                w,
                h,
                1,
            );
            0
        }
        WM_TIMER => {
            if wparam == TIMER_SAVE {
                let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(app) = guard.as_mut() {
                    if app.state.commits_since_save > 0 {
                        app.engine.save_user_model(&user_db_path(&app.dict_dir, &app.lang));
                        app.state.commits_since_save = 0;
                    }
                }
            } else if wparam == TIMER_TOP {
                // Re-assert topmost while visible so other topmost popups
                // (menus / tooltips / other IME candidates) can't cover us.
                if wm::IsWindowVisible(hwnd) != 0 {
                    wm::SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        (SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) as u32,
                    );
                }
            } else if wparam == TIMER_IME {
                // Re-assert the foreground IME is English while Chinese mode is
                // on, so switching the system input method mid-session can't
                // bring another IME back and double-handle our keystrokes.
                let enabled = APP
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map(|a| a.state.enabled)
                    .unwrap_or(false);
                if enabled {
                    unsafe { ensure_ime_english(); }
                }
                // If the tray icon could not be added at startup (shell not
                // ready), retry once a second from the message loop.
                if !TRAY_ADDED.load(Ordering::SeqCst) {
                    unsafe { add_tray_icon(hwnd, TRAY_TIP); }
                }
            }
            0
        }
        WM_DESTROY => {
            let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(app) = guard.as_mut() {
                app.engine.save_user_model(&user_db_path(&app.dict_dir, &app.lang));
            }
            wm::PostQuitMessage(0);
            0
        }
        _ if msg as usize == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            // Explorer restarted: the old icon is gone, re-add it.
            TRAY_ADDED.store(false, Ordering::SeqCst);
            add_tray_icon(hwnd, TRAY_TIP);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    }));
    match result {
        Ok(v) => v,
        Err(_) => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    let (enabled, dict_dir, cur_lang) = {
        let guard = APP.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(a) => (a.state.enabled, a.dict_dir.clone(), a.lang.clone()),
            None => (false, PathBuf::new(), String::new()),
        }
    };
    let dbg = debug_on();
    let t0: Vec<u16> = "调试模式\0".encode_utf16().collect();
    let t1: Vec<u16> = if enabled { "关闭中文输入\0" } else { "开启中文输入\0" }.encode_utf16().collect();
    let t2: Vec<u16> = "退出\0".encode_utf16().collect();
    AppendMenuW(menu, MF_CHECKED * dbg as u32, MENU_DEBUG as usize, t0.as_ptr());
    AppendMenuW(menu, 0, MENU_TOGGLE as usize, t1.as_ptr());

    // Language submenu: one radio entry per available dict/<lang>.bin.
    let langs = avail_languages(&dict_dir);
    let sub = CreatePopupMenu();
    for (i, lang) in langs.iter().enumerate() {
        let label: Vec<u16> = format!("{}\0", lang_label(lang)).encode_utf16().collect();
        let flags = MF_STRING | if *lang == cur_lang { MF_CHECKED } else { 0 };
        AppendMenuW(sub, flags, (MENU_LANG_BASE as usize) + i, label.as_ptr());
    }
    let sub_label: Vec<u16> = "切换语言\0".encode_utf16().collect();
    AppendMenuW(menu, MF_POPUP | MF_STRING, sub as usize, sub_label.as_ptr());

    // User-model migration (cross-machine, signature-verified).
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    let t_export: Vec<u16> = "导出用户数据…\0".encode_utf16().collect();
    let t_import: Vec<u16> = "导入用户数据…\0".encode_utf16().collect();
    AppendMenuW(menu, 0, MENU_EXPORT_USER as usize, t_export.as_ptr());
    AppendMenuW(menu, 0, MENU_IMPORT_USER as usize, t_import.as_ptr());

    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    let t3: Vec<u16> = "关于 PinyinIME…\0".encode_utf16().collect();
    AppendMenuW(menu, 0, MENU_ABOUT as usize, t3.as_ptr());
    AppendMenuW(menu, 0, MENU_EXIT as usize, t2.as_ptr());
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(menu, 0x0080 | 0x0002, pt.x, pt.y, 0, hwnd, std::ptr::null());
    DestroyMenu(menu);
}

fn toggle_debug() {
    let now = !debug_on();
    DEBUG.store(now, Ordering::SeqCst);
    if now {
        ensure_debug_window();
        debug_log("=== debug mode ON ===".into());
        if let Some(app) = APP.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let w = app.engine.gate_weights();
            debug_log(format!(
                "gate weights: ctx={:.4} len={:.4} user={:.4} repeat={:.4}",
                w[0], w[1], w[2], w[3]
            ));
        }
    } else {
        debug_log("=== debug mode OFF ===".into());
        let hwnd = DBG_HWND.load(Ordering::Relaxed) as HWND;
        if hwnd != 0 {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }
}

fn ensure_debug_window() {
    use std::sync::atomic::AtomicBool;
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if DBG_HWND.load(Ordering::Relaxed) != 0 {
        unsafe { ShowWindow(DBG_HWND.load(Ordering::Relaxed) as HWND, 5) }; // SW_SHOW
        return;
    }
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls: Vec<u16> = "PinyinIME_Debug\0".encode_utf16().collect();
        if !REGISTERED.swap(true, Ordering::SeqCst) {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(debug_wnd_proc);
            wc.hInstance = hinst;
            wc.lpszClassName = cls.as_ptr();
            wc.hCursor = wm::LoadCursorW(0, IDC_ARROW);
            wm::RegisterClassW(&wc);
        }
        let title: Vec<u16> = "拼音IME 调试\0".encode_utf16().collect();
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            (wm::WS_OVERLAPPEDWINDOW | WS_VSCROLL) as u32,
            100,
            100,
            720,
            520,
            0,
            0 as HMENU,
            hinst,
            std::ptr::null(),
        );
        let edit = CreateWindowExW(
            0,
            to_wide_null("EDIT").as_ptr(),
            std::ptr::null(),
            ((WS_CHILD | windows_sys::Win32::UI::WindowsAndMessaging::WS_VISIBLE) as u32
                | ES_MULTILINE as u32
                | ES_AUTOVSCROLL as u32
                | ES_READONLY as u32),
            0,
            0,
            700,
            480,
            hwnd,
            1 as HMENU,
            hinst,
            std::ptr::null(),
        );
        // monospace font
        let hfont: HFONT = CreateFontW(
            -14, 0, 0, 0, 400, 0u32, 0u32, 0u32, 1u32, 0u32, 0u32, 0u32, 0u32,
            {
                const FACE: &[u16] = &[
                    0x0043, 0x006F, 0x006E, 0x0073, 0x006F, 0x006C, 0x0061, 0x0073, 0x0000,
                ]; // "Consolas"
                FACE.as_ptr()
            },
        );
        wm::SendMessageW(edit, 0x0030 /* WM_SETFONT */, hfont as usize, 1);
        DBG_HWND.store(hwnd as usize, Ordering::SeqCst);
        ShowWindow(hwnd, 5); // SW_SHOW
    }
}

unsafe extern "system" fn debug_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
    match msg {
        WM_SIZE => {
            let w = (lparam & 0xFFFF) as i32;
            let h = ((lparam >> 16) & 0xFFFF) as i32;
            MoveWindow(GetDlgItem(hwnd, 1), 0, 0, w, h, 1);
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    }));
    match result {
        Ok(v) => v,
        Err(_) => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn toggle_enabled() {
    let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(app) = guard.as_mut() {
        app.state.enabled = !app.state.enabled;
        app.state.buffer.clear();
        app.state.items.clear();
        let now_enabled = app.state.enabled;
        let hwnd = app.hwnd;
        drop(guard);
        let msg = if now_enabled { "已切换到中文输入" } else { "已切换到英文输入" };
        unsafe { show_balloon(hwnd, "拼音IME", msg); }
        debug_log(format!("toggle EN/CN -> {}", if now_enabled { "CN" } else { "EN" }));
        if now_enabled {
            unsafe { ensure_ime_english(); }
        }
        unsafe {
            wm::PostMessageW(hwnd, WM_APP_UPDATE, 0, 0);
        }
    }
}

unsafe fn update_window_position(hwnd: HWND) {
    // The user dragged the window: leave it where they put it (but keep it on
    // top) until the candidate list is dismissed.
    if DRAG_MANUAL.load(Ordering::Relaxed) {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            (SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) as u32,
        );
        return;
    }
    let mut gti: GUITHREADINFO = std::mem::zeroed();
    gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let fg = GetForegroundWindow();
    let mut pid: u32 = 0;
    let tid = GetWindowThreadProcessId(fg, &mut pid);
    let ok = tid != 0 && wm::GetGUIThreadInfo(tid, &mut gti) != 0 && gti.hwndCaret != 0;
    let (mut x, caret_top, caret_bottom) = if ok {
        let mut pb = POINT { x: gti.rcCaret.left, y: gti.rcCaret.bottom };
        let mut pt = POINT { x: gti.rcCaret.left, y: gti.rcCaret.top };
        ClientToScreen(gti.hwndCaret, &mut pb);
        ClientToScreen(gti.hwndCaret, &mut pt);
        (pb.x, pt.y, pb.y)
    } else {
        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        (pt.x, pt.y, pt.y)
    };

    // candidate window is fixed 440x120 (see CreateWindowExW)
    const CAND_W: i32 = 440;
    const CAND_H: i32 = 120;

    // work area of the monitor under the caret (multi-monitor safe)
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let mon = MonitorFromPoint(POINT { x, y: caret_bottom }, MONITOR_DEFAULTTONEAREST);
    let _ = GetMonitorInfoW(mon, &mut mi);
    let wa = mi.rcWork;

    // Caret inside the taskbar / appbar reserved band (e.g. typing in the
    // taskbar search box). Anything we put next to the caret there lands under
    // the shell flyout, which lives in a higher z-order band that topmost can
    // never beat, so just park the candidate list at the top of the work area.
    if caret_bottom > wa.bottom {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            wa.left + 8,
            wa.top + 8,
            0,
            0,
            (SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW) as u32,
        );
        return;
    }

    let mut y = caret_bottom + 4;
    // flip above the caret when it would overflow the bottom of the work area
    if y + CAND_H > wa.bottom {
        y = caret_top - CAND_H - 4;
    }
    // hard clamp: never let the window dip below the work-area bottom (taskbar),
    // even when the caret itself sits under the taskbar (window partially off-screen)
    if y + CAND_H > wa.bottom {
        y = wa.bottom - CAND_H;
    }
    // clamp into the work area (top / left / right)
    if y < wa.top {
        y = wa.top;
    }
    if x < wa.left {
        x = wa.left;
    }
    if x + CAND_W > wa.right {
        x = wa.right - CAND_W;
    }

    SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, (SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW) as u32);
}

unsafe fn paint_candidates(hdc: HDC, rc: &RECT) {
    let guard = APP.lock().unwrap_or_else(|e| e.into_inner());
    let app = match guard.as_ref() {
        Some(a) => a,
        None => {
            ValidateRect(hdc, std::ptr::null());
            return;
        }
    };
    let st = &app.state;

    let brush: HBRUSH = CreateSolidBrush(0x00FAF9F6);
    FillRect(hdc, rc, brush);
    DeleteObject(brush);

    let mut y = 4i32;
    // line 1: composition + page info
    {
        let mut line: Vec<u16> = Vec::new();
        for b in &st.buffer {
            line.push(*b as u16);
        }
        line.push(' ' as u16);
        let total_pages = if st.items.is_empty() {
            1
        } else {
            st.items.len().div_ceil(PAGE_SIZE)
        };
        line.extend(format!("[{}/{}]", st.page + 1, total_pages).encode_utf16());
        line.push(0);
        text_out(hdc, 8, y, &line, 0xFF7A3B, 15, true);
    }
    y += 26;
    if st.items.is_empty() {
        let s: Vec<u16> = "(空格或数字上屏  回车=英文  Esc=取消)\0".encode_utf16().collect();
        text_out(hdc, 8, y, &s, 0x666666, 14, false);
    } else {
        let start = st.page * PAGE_SIZE;
        for (i, item) in st.items.iter().skip(start).take(PAGE_SIZE).enumerate() {
            let mut s: Vec<u16> = Vec::new();
            s.push((b'1' + i as u8) as u16);
            s.push('.' as u16);
            s.push(' ' as u16);
            s.extend_from_slice(&item.text_u16);
            s.push(0);
            let color = if i == 0 { 0x000000 } else { 0x333333 };
            text_out(hdc, 8, y, &s, color, 15, i == 0);
            y += 22;
        }
    }
}

unsafe fn text_out(hdc: HDC, x: i32, y: i32, s: &[u16], color_bgr: u32, h: i32, bold: bool) {
    let weight = if bold { 700 } else { 400 };
    let hfont: HFONT = CreateFontW(
        -h,
        0,
        0,
        0,
        weight,
        0u32,
        0u32,
        0u32,
        1u32, // DEFAULT_CHARSET
        0,
        0,
        0,
        0,
        {
            const FACE: &[u16] = &[0x004D, 0x0069, 0x0063, 0x0072, 0x006F, 0x0073, 0x006F, 0x0066, 0x0074, 0x0020, 0x0059, 0x0061, 0x0048, 0x0065, 0x0069, 0x0000]; // "Microsoft YaHei"
            FACE.as_ptr()
        },
    );
    let old = SelectObject(hdc, hfont);
    SetTextColor(hdc, color_bgr);
    SetBkMode(hdc, 1); // TRANSPARENT
    let mut rc = RECT { left: x, top: y, right: x + 620, bottom: y + h + 8 };
    DrawTextW(hdc, s.as_ptr(), (s.len() - 1) as i32, &mut rc, (DT_SINGLELINE | DT_NOPREFIX) as u32);
    SelectObject(hdc, old);
    DeleteObject(hfont);
}

// ---------------------------------------------------------------------------
// keyboard hook

#[repr(C)]
struct KBDLLHOOKSTRUCT {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
}

unsafe extern "system" fn keybd_proc(ncode: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // A panic must never unwind across the FFI / hook boundary (that would abort
    // the whole process and take the IME down). If anything below panics on a
    // malformed input, fall back to passing the key through unchanged.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<isize> {
        if ncode >= 0 && !SENDING.load(Ordering::SeqCst) {
            let kbd = &*(lparam as *const KBDLLHOOKSTRUCT);
            if kbd.flags & LLKHF_INJECTED as u32 == 0 {
                let vk = kbd.vk_code;
                let is_down = wparam == WM_KEYDOWN as usize || wparam == WM_SYSKEYDOWN as usize;
                let is_up = wparam == WM_KEYUP as usize || wparam == WM_SYSKEYUP as usize;

                // Ctrl+Alt+Shift (and nothing else) toggles CN/EN.
                // NOTE: do NOT swallow the chord's own keys — pass both down/up
                // through so the foreground app never sees a stuck Ctrl/Alt/Shift.
                if is_ctrl_vk(vk) || is_alt_vk(vk) {
                    // a fresh Ctrl or Alt press cannot carry a chord from before
                    if is_down {
                        TOGGLE_ARMED.store(false, Ordering::SeqCst);
                    }
                } else if is_shift_vk(vk) {
                    if is_down {
                        let ctrl_down =
                            unsafe { GetAsyncKeyState(0x11) as u16 & 0x8000 != 0 }; // VK_CONTROL
                        let alt_down =
                            unsafe { GetAsyncKeyState(0x12) as u16 & 0x8000 != 0 }; // VK_MENU
                        TOGGLE_ARMED.store(ctrl_down && alt_down, Ordering::SeqCst);
                    } else if is_up && TOGGLE_ARMED.load(Ordering::SeqCst) {
                        TOGGLE_ARMED.store(false, Ordering::SeqCst);
                        toggle_enabled();
                    }
                } else if is_down {
                    // any other key between Ctrl+Alt+Shift down and Shift up breaks the chord
                    TOGGLE_ARMED.store(false, Ordering::SeqCst);
                }

                if handle_key(vk, is_down, is_up) == KeyAction::Swallow {
                    return Some(1);
                }
            }
        }
        None
    }));
    match result {
        Ok(Some(1)) => 1,
        _ => wm::CallNextHookEx(0, ncode, wparam, lparam),
    }
}

fn is_shift_vk(vk: u32) -> bool {
    matches!(vk, 0x10 | 0xA0 | 0xA1) // VK_SHIFT / VK_LSHIFT / VK_RSHIFT
}

fn is_ctrl_vk(vk: u32) -> bool {
    matches!(vk, 0x11 | 0xA2 | 0xA3) // VK_CONTROL / VK_LCONTROL / VK_RCONTROL
}

fn is_alt_vk(vk: u32) -> bool {
    matches!(vk, 0x12 | 0xA4 | 0xA5) // VK_MENU / VK_LMENU / VK_RMENU
}

#[derive(PartialEq, Debug)]
enum KeyAction {
    Swallow,
    Pass,
}

/// Coarse key category: the debug log records *what kind of* key event happened
/// but never the key value itself.
fn key_kind(vk: u32) -> &'static str {
    match vk {
        0x41..=0x5A => "letter",
        0x30..=0x39 => "digit",
        0x20 => "space",
        0x0D => "enter",
        0x1B => "esc",
        0x08 => "backspace",
        0xBB | 0xBD => "paging",
        _ => "symbol",
    }
}

fn handle_key(vk: u32, is_down: bool, is_up: bool) -> KeyAction {
    let t0 = std::time::Instant::now();
    let (action, buf_len, enabled) = handle_key_inner(vk, is_down, is_up);
    if debug_on() && is_down {
        let mode = if enabled { "CN" } else { "EN" };
        debug_log(format!(
            "key {} -> {:?} | {} buf={} ({:.1} us)",
            key_kind(vk),
            action,
            mode,
            buf_len,
            t0.elapsed().as_secs_f64() * 1e6
        ));
    }
    action
}

fn handle_key_inner(vk: u32, is_down: bool, is_up: bool) -> (KeyAction, usize, bool) {
    let mut guard = APP.lock().unwrap_or_else(|e| e.into_inner());
    let app = match guard.as_mut() {
        Some(a) => a,
        None => return (KeyAction::Pass, 0, false),
    };

    let ctrl = unsafe { GetAsyncKeyState(0x11) as u16 & 0x8000 != 0 };
    let shift = unsafe { GetAsyncKeyState(0x10) as u16 & 0x8000 != 0 };

    let st = &mut app.state;

    // Ctrl+Space toggle works in every mode
    if is_down && vk == 0x20 && ctrl {
        st.enabled = !st.enabled;
        st.buffer.clear();
        st.items.clear();
        if st.enabled {
            unsafe { ensure_ime_english(); }
        }
        debug_log(format!("toggle EN/CN -> {}", if st.enabled { "CN" } else { "EN" }));
        unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
        return (KeyAction::Swallow, 0, st.enabled);
    }

    if !st.enabled {
        return (KeyAction::Pass, 0, false);
    }

    // Chinese mode is active: keep the system IME out of the way.
    unsafe { ensure_ime_english(); }

    // letters
    if (0x41..=0x5A).contains(&vk) {
        if !is_down || ctrl {
            return (if st.buffer.is_empty() { KeyAction::Pass } else { KeyAction::Swallow }, st.buffer.len(), true);
        }
        st.buffer.push((vk - 0x41 + b'a' as u32) as u8);
        refresh_candidates(&app.engine, st);
        unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
        return (KeyAction::Swallow, st.buffer.len(), true);
    }

    if st.buffer.is_empty() {
        if is_down && !ctrl {
            if let Some(chars) = punct_char(vk, shift, &mut st.quote_open) {
                send_chars(&chars);
                debug_log("punct direct".into());
                return (KeyAction::Swallow, 0, true);
            }
        }
        return (KeyAction::Pass, 0, true);
    }

    // ---- composing ----
    match vk {
        0x08 => {
            // backspace
            if is_down {
                st.buffer.pop();
                refresh_candidates(&app.engine, st);
                unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
            }
            (KeyAction::Swallow, st.buffer.len(), true)
        }
        0x0D => {
            // enter: commit raw letters as-is
            if is_down {
                let raw: Vec<u16> = st.buffer.iter().map(|&b| b as u16).collect();
                debug_log(format!("commit raw english (len {})", raw.len()));
                send_chars(&raw);
                clear(st);
                unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
            }
            (KeyAction::Swallow, 0, true)
        }
        0x1B => {
            if is_down {
                debug_log("cancel composition".into());
                clear(st);
                unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
            }
            (KeyAction::Swallow, 0, true)
        }
        0x20 => {
            if is_down {
                commit_at(&mut app.engine, st, 0);
                unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
            }
            (KeyAction::Swallow, 0, true)
        }
        0x30..=0x39 if !shift => {
            if is_down {
                let n = (vk - 0x30) as usize;
                if n >= 1 {
                    commit_at(&mut app.engine, st, n - 1);
                } else {
                    send_chars(&[b'0' as u16]);
                    clear(st);
                }
                unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
            }
            (KeyAction::Swallow, 0, true)
        }
        0xBB => {
            // '=' next page
            if is_down {
                let total_pages = st.items.len().div_ceil(PAGE_SIZE);
                if st.page + 1 < total_pages {
                    st.page += 1;
                    debug_log(format!("page -> {}", st.page + 1));
                    unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
                }
            }
            (KeyAction::Swallow, st.buffer.len(), true)
        }
        0xBD => {
            // '-' previous page
            if is_down && st.page > 0 {
                st.page -= 1;
                debug_log(format!("page -> {}", st.page + 1));
                unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
            }
            (KeyAction::Swallow, st.buffer.len(), true)
        }
        _ => {
            if is_down && !ctrl {
                if let Some(chars) = punct_char(vk, shift, &mut st.quote_open) {
                    commit_at(&mut app.engine, st, 0);
                    send_chars(&chars);
                    debug_log("punct after commit".into());
                    unsafe { wm::PostMessageW(app.hwnd, WM_APP_UPDATE, 0, 0) };
                    return (KeyAction::Swallow, 0, true);
                }
            }
            (KeyAction::Pass, st.buffer.len(), true)
        }
    }
}

fn clear(st: &mut State) {
    st.buffer.clear();
    st.items.clear();
    st.page = 0;
}

fn refresh_candidates(engine: &Engine, st: &mut State) {
    let letters: String = st.buffer.iter().map(|&b| b as char).collect();
    if debug_on() {
        let t0 = std::time::Instant::now();
        st.items = engine.suggest(&letters, MAX_ITEMS);
        let us = t0.elapsed().as_micros();
        // candidate index + numeric score only; the candidate text and the
        // typed letters never reach the log
        let top: Vec<String> = st
            .items
            .iter()
            .take(9)
            .enumerate()
            .map(|(i, it)| format!("#{}:{:.2}", i + 1, it.score))
            .collect();
        debug_log(format!(
            "query -> {} items in {} us | top {}",
            st.items.len(),
            us,
            top.join(" ")
        ));
    } else {
        st.items = engine.suggest(&letters, MAX_ITEMS);
    }
    if st.page * PAGE_SIZE >= st.items.len() {
        st.page = 0;
    }
}

fn commit_at(engine: &mut Engine, st: &mut State, idx_in_page: usize) {
    let idx = st.page * PAGE_SIZE + idx_in_page;
    if idx >= st.items.len() {
        return;
    }
    let item = st.items[idx].clone();
    SENDING.store(true, Ordering::SeqCst);
    send_chars(&item.text_u16);
    SENDING.store(false, Ordering::SeqCst);
    // feed the MoE-style gate: shown list + user's choice = preference sample
    let shown = st.items.clone();
    if debug_on() {
        match engine.learn_selection(&shown, idx) {
            Some((b, a, _cw, _tw)) => debug_log(format!(
                "learn: chose candidate #{}; weights {} -> {}",
                idx + 1,
                fmt_weights(b),
                fmt_weights(a)
            )),
            None => debug_log(format!(
                "learn: chose candidate #{} (model #1), gate unchanged",
                idx + 1
            )),
        }
    } else {
        engine.learn_selection(&shown, idx);
    }
    st.commits_since_save += 1;
    clear(st);
}

fn fmt_weights(w: [f64; 4]) -> String {
    format!("ctx={:.4} len={:.4} user={:.4} repeat={:.4}", w[0], w[1], w[2], w[3])
}

fn send_chars(chars: &[u16]) {
    unsafe {
        for &ch in chars {
            let mut inputs = [
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: ch,
                            dwFlags: KEYEVENTF_UNICODE,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: ch,
                            dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
            ];
            SendInput(2, inputs.as_mut_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }
}
// 注：部分内容可能由AI生成
