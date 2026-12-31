// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// service.rs — the TSF text service object.
//
// Implements ITfTextInputProcessor (activation), ITfKeyEventSink (key handling)
// and a per-commit ITfEditSession (insert text via ITfInsertAtSelection).
// Deliberately minimal: no in-app composition (preedit is drawn by our own
// candidate window), so we never create a document manager/context of our own.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::core::GUID;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::cand;
use crate::com::*;
use ime_engine::Item;

const PAGE_SIZE: usize = 9;

static KEY_LOG_COUNT: AtomicUsize = AtomicUsize::new(0);

const VK_BACK: u32 = 0x08;
const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_OEM_MINUS: u32 = 0xBD;
const VK_OEM_PLUS: u32 = 0xBB;
const VK_OEM_7: u32 = 0xDE;

/// A COM interface header. Every implemented interface is its own header, so
/// QueryInterface can hand out distinct pointers (each with a different vtable).
#[repr(C)]
pub struct Iface {
    pub vtbl: *const c_void,
    pub obj: *mut c_void,
}

// ---- vtable function-pointer types -----------------------------------------

type FnQI = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HR;
type FnRef = unsafe extern "system" fn(*mut c_void) -> u32;
type FnKey = unsafe extern "system" fn(*mut c_void, *mut c_void, usize, isize, *mut i32) -> HR;

#[repr(C)]
pub struct TipVtbl {
    pub qi: FnQI,
    pub addref: FnRef,
    pub release: FnRef,
    pub activate: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> HR,
    pub deactivate: unsafe extern "system" fn(*mut c_void) -> HR,
    // ITfTextInputProcessorEx (superset of ITfTextInputProcessor) — needed for
    // immersive/UWP apps (e.g. the taskbar search box).
    pub activate_ex: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32) -> HR,
}

#[repr(C)]
pub struct KeyVtbl {
    pub qi: FnQI,
    pub addref: FnRef,
    pub release: FnRef,
    pub on_set_focus: unsafe extern "system" fn(*mut c_void, i32) -> HR,
    pub on_test_key_down: FnKey,
    pub on_test_key_up: FnKey,
    pub on_key_down: FnKey,
    pub on_key_up: FnKey,
    pub on_preserved_key: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *mut i32) -> HR,
}

#[repr(C)]
pub struct EsVtbl {
    pub qi: FnQI,
    pub addref: FnRef,
    pub release: FnRef,
    pub do_edit_session: unsafe extern "system" fn(*mut c_void, u32) -> HR,
}

static TIP_VTBL: TipVtbl = TipVtbl {
    qi: ts_qi,
    addref: ts_addref,
    release: ts_release,
    activate: tip_activate,
    deactivate: tip_deactivate,
    activate_ex: tip_activate_ex,
};

static KEY_VTBL: KeyVtbl = KeyVtbl {
    qi: ts_qi,
    addref: ts_addref,
    release: ts_release,
    on_set_focus: ks_on_set_focus,
    on_test_key_down: ks_on_test_key_down,
    on_test_key_up: ks_on_test_key_up,
    on_key_down: ks_on_key_down,
    on_key_up: ks_on_key_up,
    on_preserved_key: ks_on_preserved_key,
};

static ES_VTBL: EsVtbl = EsVtbl {
    qi: es_qi,
    addref: es_addref,
    release: es_release,
    do_edit_session: es_do_edit_session,
};

// ---- the text service object ------------------------------------------------

pub struct Inner {
    pub thread_mgr: *mut c_void,
    pub keystroke_mgr: *mut c_void,
    pub tid: u32,
    pub buffer: String,
    pub items: Vec<Item>,
    pub page: usize,
    pub eaten: [bool; 256],
    pub commits: u32,
}

#[repr(C)]
pub struct TextService {
    pub tip: Iface,
    pub key: Iface,
    pub refs: AtomicUsize,
    pub inner: Inner,
}

impl Drop for TextService {
    fn drop(&mut self) {
        unsafe {
            if !self.inner.keystroke_mgr.is_null() {
                keystroke_mgr_unadvise(self.inner.keystroke_mgr, self.inner.tid);
                release(self.inner.keystroke_mgr);
            }
            if !self.inner.thread_mgr.is_null() {
                release(self.inner.thread_mgr);
            }
        }
    }
}

pub fn create_text_service() -> *mut TextService {
    let svc = Box::into_raw(Box::new(TextService {
        tip: Iface {
            vtbl: &TIP_VTBL as *const TipVtbl as *const c_void,
            obj: std::ptr::null_mut(),
        },
        key: Iface {
            vtbl: &KEY_VTBL as *const KeyVtbl as *const c_void,
            obj: std::ptr::null_mut(),
        },
        refs: AtomicUsize::new(1),
        inner: Inner {
            thread_mgr: std::ptr::null_mut(),
            keystroke_mgr: std::ptr::null_mut(),
            tid: 0,
            buffer: String::new(),
            items: Vec::new(),
            page: 0,
            eaten: [false; 256],
            commits: 0,
        },
    }));
    unsafe {
        (*svc).tip.obj = svc as *mut c_void;
        (*svc).key.obj = svc as *mut c_void;
    }
    crate::live_add();
    svc
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

// ---- shared IUnknown thunks -------------------------------------------------

unsafe extern "system" fn ts_qi(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HR {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;
    let iid = &*iid;
    if guid_eq(iid, &IID_IUNKNOWN)
        || guid_eq(iid, &IID_ITfTextInputProcessor)
        || guid_eq(iid, &IID_ITfTextInputProcessorEx)
    {
        *out = &mut (*svc).tip as *mut Iface as *mut c_void;
        ts_addref(this);
        S_OK
    } else if guid_eq(iid, &IID_ITfKeyEventSink) {
        *out = &mut (*svc).key as *mut Iface as *mut c_void;
        ts_addref(this);
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn ts_addref(this: *mut c_void) -> u32 {
    let iface = &*(this as *const Iface);
    let svc = &*(iface.obj as *const TextService);
    (svc.refs.fetch_add(1, Ordering::SeqCst) + 1) as u32
}

unsafe extern "system" fn ts_release(this: *mut c_void) -> u32 {
    let iface = &*(this as *const Iface);
    let svc_ptr = iface.obj as *mut TextService;
    let svc = &*svc_ptr;
    let n = svc.refs.fetch_sub(1, Ordering::SeqCst);
    if n == 1 {
        cand::hide();
        drop(Box::from_raw(svc_ptr));
        crate::live_sub();
        0
    } else {
        (n - 1) as u32
    }
}

// ---- ITfTextInputProcessor --------------------------------------------------

unsafe extern "system" fn tip_activate(
    this: *mut c_void,
    ptim: *mut c_void,
    tid: u32,
) -> HR {
    do_activate(this, ptim, tid)
}

unsafe extern "system" fn tip_activate_ex(
    this: *mut c_void,
    ptim: *mut c_void,
    tid: u32,
    flags: u32,
) -> HR {
    crate::dbg::log(&format!("activate_ex flags={flags:#x}"));
    do_activate(this, ptim, tid)
}

unsafe fn do_activate(this: *mut c_void, ptim: *mut c_void, tid: u32) -> HR {
    if ptim.is_null() {
        return E_FAIL;
    }
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;

    // Clean up any previous activation.
    if !(*svc).inner.keystroke_mgr.is_null() {
        keystroke_mgr_unadvise((*svc).inner.keystroke_mgr, (*svc).inner.tid);
        release((*svc).inner.keystroke_mgr);
        (*svc).inner.keystroke_mgr = std::ptr::null_mut();
    }
    if !(*svc).inner.thread_mgr.is_null() {
        release((*svc).inner.thread_mgr);
        (*svc).inner.thread_mgr = std::ptr::null_mut();
    }

    let mut km: *mut c_void = std::ptr::null_mut();
    if qi(ptim, &IID_ITfKeystrokeMgr, &mut km) != S_OK || km.is_null() {
        return E_FAIL;
    }
    add_ref(ptim);
    (*svc).inner.thread_mgr = ptim;
    (*svc).inner.keystroke_mgr = km;
    (*svc).inner.tid = tid;

    let keysink = &mut (*svc).key as *mut Iface as *mut c_void;
    let adv = keystroke_mgr_advise(km, tid, keysink, 1);
    crate::dbg::log(&format!(
        "activate tid={tid} advise={adv:#x} kmgr={km:p}"
    ));
    S_OK
}

unsafe extern "system" fn tip_deactivate(this: *mut c_void) -> HR {
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;
    if !(*svc).inner.keystroke_mgr.is_null() {
        keystroke_mgr_unadvise((*svc).inner.keystroke_mgr, (*svc).inner.tid);
        release((*svc).inner.keystroke_mgr);
        (*svc).inner.keystroke_mgr = std::ptr::null_mut();
    }
    if !(*svc).inner.thread_mgr.is_null() {
        release((*svc).inner.thread_mgr);
        (*svc).inner.thread_mgr = std::ptr::null_mut();
    }
    (*svc).inner.buffer.clear();
    (*svc).inner.items.clear();
    (*svc).inner.page = 0;
    cand::hide();
    crate::save_user_model_now();
    crate::dbg::log("deactivate");
    S_OK
}

// ---- ITfKeyEventSink --------------------------------------------------------

fn ctrl_or_alt_down() -> bool {
    unsafe {
        (GetAsyncKeyState(0x11) as u16 & 0x8000) != 0 || (GetAsyncKeyState(0x12) as u16 & 0x8000) != 0
    }
}

unsafe fn would_eat(svc: *mut TextService, vk: u32) -> bool {
    let composing = !(&(*svc).inner.buffer).is_empty();
    match vk {
        0x41..=0x5A => !ctrl_or_alt_down(),      // letters
        0x31..=0x39 | 0x61..=0x69 => composing,  // 1-9 / numpad 1-9
        VK_SPACE | VK_RETURN | VK_BACK | VK_ESCAPE | VK_OEM_MINUS | VK_OEM_PLUS | VK_OEM_7 => {
            composing
        }
        _ => false,
    }
}

unsafe extern "system" fn ks_on_set_focus(this: *mut c_void, foreground: i32) -> HR {
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;
    if foreground == 0 {
        (*svc).inner.buffer.clear();
        (*svc).inner.items.clear();
        (*svc).inner.page = 0;
        cand::hide();
    }
    S_OK
}

unsafe extern "system" fn ks_on_test_key_down(
    this: *mut c_void,
    _pic: *mut c_void,
    wparam: usize,
    _lparam: isize,
    eaten: *mut i32,
) -> HR {
    if eaten.is_null() {
        return E_POINTER;
    }
    *eaten = 0;
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;
    if would_eat(svc, wparam as u32) {
        *eaten = 1;
    }
    S_OK
}

unsafe extern "system" fn ks_on_test_key_up(
    this: *mut c_void,
    _pic: *mut c_void,
    wparam: usize,
    _lparam: isize,
    eaten: *mut i32,
) -> HR {
    if eaten.is_null() {
        return E_POINTER;
    }
    *eaten = 0;
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;
    if (*svc).inner.eaten[(wparam as u32 & 0xFF) as usize] {
        *eaten = 1;
    }
    S_OK
}

unsafe extern "system" fn ks_on_key_down(
    this: *mut c_void,
    pic: *mut c_void,
    wparam: usize,
    _lparam: isize,
    eaten: *mut i32,
) -> HR {
    if eaten.is_null() {
        return E_POINTER;
    }
    *eaten = 0;
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;
    let vk = wparam as u32;
    let eat = would_eat(svc, vk);
    let n = KEY_LOG_COUNT.fetch_add(1, Ordering::Relaxed);
    if n < 300 {
        crate::dbg::log(&format!(
            "keydown vk=0x{vk:02x} eat={} buf_len={}",
            eat as i32,
            (&(*svc).inner.buffer).len()
        ));
    }
    if !eat {
        return S_OK;
    }
    *eaten = 1;
    (*svc).inner.eaten[(vk & 0xFF) as usize] = true;
    process_key(svc, pic, vk);
    S_OK
}

unsafe extern "system" fn ks_on_key_up(
    this: *mut c_void,
    _pic: *mut c_void,
    wparam: usize,
    _lparam: isize,
    eaten: *mut i32,
) -> HR {
    if eaten.is_null() {
        return E_POINTER;
    }
    *eaten = 0;
    let iface = &*(this as *const Iface);
    let svc = iface.obj as *mut TextService;
    let idx = (wparam as u32 & 0xFF) as usize;
    if (*svc).inner.eaten[idx] {
        (*svc).inner.eaten[idx] = false;
        *eaten = 1;
    }
    S_OK
}

unsafe extern "system" fn ks_on_preserved_key(
    _this: *mut c_void,
    _pic: *mut c_void,
    _rguid: *const GUID,
    eaten: *mut i32,
) -> HR {
    if !eaten.is_null() {
        *eaten = 0;
    }
    S_OK
}

// ---- key processing ---------------------------------------------------------

unsafe fn letter_of(vk: u32) -> Option<char> {
    if (0x41..=0x5A).contains(&vk) {
        Some((vk as u8 - b'A' + b'a') as char)
    } else {
        None
    }
}

unsafe fn refresh(svc: *mut TextService) {
    let preedit = (*svc).inner.buffer.clone();
    if preedit.is_empty() {
        (*svc).inner.items.clear();
        (*svc).inner.page = 0;
        cand::hide();
        return;
    }
    let items = crate::with_engine(|e| e.suggest(&preedit, 30)).unwrap_or_default();
    crate::dbg::log(&format!("refresh len={} cands={}", preedit.len(), items.len()));
    (*svc).inner.items = items;
    show_page(svc);
}

unsafe fn show_page(svc: *mut TextService) {
    let preedit = (*svc).inner.buffer.clone();
    if preedit.is_empty() {
        cand::hide();
        return;
    }
    let page_start = (*svc).inner.page * PAGE_SIZE;
    let page_items: Vec<String> = (*svc)
        .inner
        .items
        .iter()
        .skip(page_start)
        .take(PAGE_SIZE)
        .map(|it| it.text.clone())
        .collect();
    cand::show(&preedit, &page_items, 0);
}

unsafe fn pick_and_commit(svc: *mut TextService, pic: *mut c_void, slot: usize) {
    let idx = (*svc).inner.page * PAGE_SIZE + slot;
    if idx >= (*svc).inner.items.len() {
        return;
    }
    let (text, wid, t16) = {
        let it = &(&(*svc).inner.items)[idx];
        (it.text.clone(), it.word_id, it.text_u16.clone())
    };
    let _ = crate::with_engine(|e| e.learn(&[(wid, text.clone(), t16.clone())]));
    commit_text(svc, pic, &text);
}

unsafe fn commit_text(svc: *mut TextService, pic: *mut c_void, text: &str) {
    if !pic.is_null() && !text.is_empty() {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let es = create_edit_session(pic, utf16);
        let mut hr: HR = 0;
        let tid = (*svc).inner.tid;
        let req = context_request_edit_session(
            pic,
            tid,
            es as *mut c_void,
            TF_ES_SYNC | TF_ES_READWRITE,
            &mut hr,
        );
        crate::dbg::log(&format!(
            "commit len={} req={req:#x} hr_session={hr:#x}",
            text.chars().count()
        ));
        release(es as *mut c_void);
    } else {
        crate::dbg::log(&format!(
            "commit SKIPPED pic_null={} empty={}",
            pic.is_null(),
            text.is_empty()
        ));
    }
    (*svc).inner.buffer.clear();
    (*svc).inner.items.clear();
    (*svc).inner.page = 0;
    cand::hide();
    (*svc).inner.commits = (*svc).inner.commits.wrapping_add(1);
    if (*svc).inner.commits % 20 == 0 {
        crate::save_user_model_now();
    }
}

unsafe fn process_key(svc: *mut TextService, pic: *mut c_void, vk: u32) {
    match vk {
        0x41..=0x5A => {
            if let Some(ch) = letter_of(vk) {
                (*svc).inner.buffer.push(ch);
                (*svc).inner.page = 0;
                refresh(svc);
            }
        }
        0x31..=0x39 => pick_and_commit(svc, pic, (vk - 0x31) as usize),
        0x61..=0x69 => pick_and_commit(svc, pic, (vk - 0x61) as usize),
        VK_SPACE | VK_RETURN => pick_and_commit(svc, pic, 0),
        VK_ESCAPE => {
            (*svc).inner.buffer.clear();
            (*svc).inner.items.clear();
            (*svc).inner.page = 0;
            cand::hide();
        }
        VK_BACK => {
            if (*svc).inner.buffer.pop().is_some() {
                (*svc).inner.page = 0;
                refresh(svc);
            } else {
                cand::hide();
            }
        }
        VK_OEM_MINUS => {
            if (*svc).inner.page > 0 {
                (*svc).inner.page -= 1;
                show_page(svc);
            }
        }
        VK_OEM_PLUS => {
            let len = (*svc).inner.items.len();
            let max_page = if len == 0 { 0 } else { (len - 1) / PAGE_SIZE };
            if (*svc).inner.page < max_page {
                (*svc).inner.page += 1;
                show_page(svc);
            }
        }
        VK_OEM_7 => {
            (*svc).inner.buffer.push('\'');
            (*svc).inner.page = 0;
            refresh(svc);
        }
        _ => {}
    }
}

// ---- ITfEditSession ---------------------------------------------------------

#[repr(C)]
pub struct EditSession {
    pub hdr: Iface,
    pub refs: AtomicUsize,
    pub ctx: *mut c_void,
    pub text: Vec<u16>,
}

fn create_edit_session(ctx: *mut c_void, text: Vec<u16>) -> *mut EditSession {
    unsafe {
        add_ref(ctx);
    }
    let es = Box::into_raw(Box::new(EditSession {
        hdr: Iface {
            vtbl: &ES_VTBL as *const EsVtbl as *const c_void,
            obj: std::ptr::null_mut(),
        },
        refs: AtomicUsize::new(1),
        ctx,
        text,
    }));
    unsafe {
        (*es).hdr.obj = es as *mut c_void;
    }
    crate::live_add();
    es
}

unsafe extern "system" fn es_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HR {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    let iid = &*iid;
    if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_ITfEditSession) {
        *out = this;
        es_addref(this);
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn es_addref(this: *mut c_void) -> u32 {
    let iface = &*(this as *const Iface);
    let es = &*(iface.obj as *const EditSession);
    (es.refs.fetch_add(1, Ordering::SeqCst) + 1) as u32
}

unsafe extern "system" fn es_release(this: *mut c_void) -> u32 {
    let iface = &*(this as *const Iface);
    let es_ptr = iface.obj as *mut EditSession;
    let es = &*es_ptr;
    let n = es.refs.fetch_sub(1, Ordering::SeqCst);
    if n == 1 {
        if !(*es_ptr).ctx.is_null() {
            release((*es_ptr).ctx);
        }
        drop(Box::from_raw(es_ptr));
        crate::live_sub();
        0
    } else {
        (n - 1) as u32
    }
}

unsafe extern "system" fn es_do_edit_session(this: *mut c_void, ec: u32) -> HR {
    let iface = &*(this as *const Iface);
    let es = iface.obj as *mut EditSession;
    if (*es).ctx.is_null() || (*es).text.is_empty() {
        return S_OK;
    }
    let ins = context_insert_at_selection((*es).ctx);
    if !ins.is_null() {
        insert_text_at_selection(ins, ec, (*es).text.as_ptr(), (*es).text.len() as i32);
        release(ins);
    }
    S_OK
}
