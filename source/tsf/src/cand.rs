// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// cand.rs — minimal candidate window for the TSF text service.
//
// The window is created on the thread that owns the text service (the app's UI
// thread) and is pumped by the app's message loop. A thread-local holds the
// state so the window proc can paint without touching the service object.

use std::cell::RefCell;
use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, InvalidateRect, SelectObject, SetBkMode, SetTextColor, DT_NOPREFIX, DT_SINGLELINE,
    HBRUSH, HFONT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetGUIThreadInfo, RegisterClassW, SetWindowPos,
    ShowWindow, GUITHREADINFO, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const CLASS_NAME: &[u16] = &[
    0x0050, 0x0069, 0x006E, 0x0079, 0x0069, 0x006E, 0x0049, 0x004D, 0x0045, 0x0054, 0x0073, 0x0066,
    0x0043, 0x0061, 0x006E, 0x0064, 0x0000,
]; // "PinyinIMETsfCand"

struct CandState {
    hwnd: HWND,
    preedit: String,
    items: Vec<String>,
    sel: usize,
    shown: bool,
}

thread_local! {
    static ST: RefCell<CandState> = RefCell::new(CandState {
        hwnd: 0,
        preedit: String::new(),
        items: Vec::new(),
        sel: 0,
        shown: false,
    });
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

unsafe fn ensure_window() -> HWND {
    let existing = ST.with(|st| st.borrow().hwnd);
    if existing != 0 {
        return existing;
    }
    let hinst = GetModuleHandleW(std::ptr::null());
    let mut wc: WNDCLASSW = std::mem::zeroed();
    wc.lpfnWndProc = Some(wnd_proc);
    wc.hInstance = hinst;
    wc.lpszClassName = CLASS_NAME.as_ptr();
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as u32,
        CLASS_NAME.as_ptr(),
        std::ptr::null(),
        WS_POPUP as u32,
        0,
        0,
        300,
        56,
        0,
        0,
        hinst,
        std::ptr::null(),
    );
    ST.with(|st| st.borrow_mut().hwnd = hwnd);
    crate::dbg::log(&format!("cand window created hwnd={hwnd:#x}"));
    hwnd
}

/// Show/refresh the candidate window near the caret.
pub fn show(preedit: &str, items: &[String], sel: usize) {
    unsafe {
        let hwnd = ensure_window();
        if hwnd == 0 {
            return;
        }
        ST.with(|st| {
            let mut s = st.borrow_mut();
            s.preedit = preedit.to_string();
            s.items = items.to_vec();
            s.sel = sel;
            s.shown = true;
        });
        position(hwnd);
        InvalidateRect(hwnd, std::ptr::null(), 1);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Re-assert topmost WITHOUT touching position/size. (Without
        // SWP_NOMOVE|SWP_NOSIZE this call would move to (0,0) and resize to
        // 0x0, making the window invisible — that was the "看不到输入框" bug.)
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            (SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE) as u32,
        );
    }
}

/// Hide the candidate window.
pub fn hide() {
    ST.with(|st| {
        let mut s = st.borrow_mut();
        if s.hwnd != 0 {
            unsafe { ShowWindow(s.hwnd, SW_HIDE) };
        }
        s.shown = false;
        s.preedit.clear();
        s.items.clear();
    });
}

unsafe fn position(hwnd: HWND) {
    let mut pt = POINT { x: 0, y: 0 };
    let mut gui: GUITHREADINFO = std::mem::zeroed();
    gui.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let mut via_caret = false;
    if GetGUIThreadInfo(GetCurrentThreadId(), &mut gui) != 0 && gui.hwndCaret != 0 {
        pt.x = gui.rcCaret.left;
        pt.y = gui.rcCaret.bottom;
        ClientToScreen(gui.hwndCaret, &mut pt);
        via_caret = true;
    } else {
        GetCursorPos(&mut pt);
    }
    crate::dbg::log(&format!(
        "cand pos=({},{}) via_caret={via_caret} hwnd={hwnd:#x}",
        pt.x, pt.y
    ));
    SetWindowPos(hwnd, HWND_TOPMOST, pt.x, pt.y + 2, 300, 56, SWP_NOACTIVATE);
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: windows_sys::Win32::Graphics::Gdi::PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let brush: HBRUSH = CreateSolidBrush(rgb(0xFA, 0xF9, 0xF6));
            FillRect(hdc, &ps.rcPaint, brush);
            DeleteObject(brush);

            let (preedit, items, sel) = ST.with(|st| {
                let s = st.borrow();
                (s.preedit.clone(), s.items.clone(), s.sel)
            });

            let face: &[u16] = &[
                0x004D, 0x0069, 0x0063, 0x0072, 0x006F, 0x0073, 0x006F, 0x0066, 0x0074, 0x0020,
                0x0059, 0x0061, 0x0048, 0x0065, 0x0069, 0x0000,
            ];
            let hfont: HFONT = CreateFontW(
                -16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, face.as_ptr(),
            );
            let old = SelectObject(hdc, hfont);
            SetBkMode(hdc, 1); // TRANSPARENT

            // preedit line
            let mut pre: Vec<u16> = preedit.encode_utf16().collect();
            SetTextColor(hdc, rgb(0x20, 0x20, 0x20));
            let mut rc = RECT {
                left: 8,
                top: 4,
                right: ps.rcPaint.right - 8,
                bottom: 26,
            };
            DrawTextW(
                hdc,
                pre.as_mut_ptr(),
                pre.len() as i32,
                &mut rc,
                (DT_SINGLELINE | DT_NOPREFIX) as u32,
            );

            // candidate line
            let mut line = String::new();
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    line.push_str("   ");
                }
                line.push_str(&format!("{}.{}", i + 1, it));
                if i == sel {
                    // mark the highlighted one with a leading '*'
                    let _ = &mut line;
                }
            }
            let mut cand: Vec<u16> = line.encode_utf16().collect();
            SetTextColor(hdc, rgb(0x00, 0x5A, 0xC8));
            let mut rc2 = RECT {
                left: 8,
                top: 28,
                right: ps.rcPaint.right - 8,
                bottom: 52,
            };
            DrawTextW(
                hdc,
                cand.as_mut_ptr(),
                cand.len() as i32,
                &mut rc2,
                (DT_SINGLELINE | DT_NOPREFIX) as u32,
            );

            SelectObject(hdc, old);
            DeleteObject(hfont);
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => 3, // MA_NOACTIVATE
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// keep the c_void import used (avoids an unused-import warning on some profiles)
const _: Option<*mut c_void> = None;
