// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// lib.rs — PinyinIME TSF: a Text Services Framework text service (in-proc COM
// DLL), i.e. a proper Windows input method. Coexists with the WH_KEYBOARD_LL
// hook version (PinyinIME.exe) and reuses the same ime_engine dictionary/decoder.
//
// Exports: DllMain, DllGetClassObject, DllCanUnloadNow, DllRegisterServer,
// DllUnregisterServer.

#![allow(non_upper_case_globals)]
#![allow(dead_code)]

mod cand;
mod com;
mod dbg;
mod reg;
mod service;

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::sync::Mutex;

use com::*;
use service::{create_text_service, Iface};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HINSTANCE, HMODULE};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;

// ---------------------------------------------------------------------------
// globals

static LIVE_OBJECTS: AtomicUsize = AtomicUsize::new(0);
static HINSTANCE_STORE: AtomicIsize = AtomicIsize::new(0);
static ENGINE: Mutex<Option<ime_engine::Engine>> = Mutex::new(None);
static ENGINE_TRIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn live_add() {
    LIVE_OBJECTS.fetch_add(1, Ordering::SeqCst);
}
pub(crate) fn live_sub() {
    LIVE_OBJECTS.fetch_sub(1, Ordering::SeqCst);
}

fn hinstance() -> HINSTANCE {
    HINSTANCE_STORE.load(Ordering::SeqCst) as HINSTANCE
}

/// Full path of this DLL.
pub(crate) fn dll_full_path() -> String {
    unsafe {
        let h = hinstance();
        let mut buf = [0u16; 1024];
        let n = GetModuleFileNameW(h, buf.as_mut_ptr(), buf.len() as u32) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

/// Directory that contains the DLL (and therefore `dict/`, `data/`, user db).
pub(crate) fn dll_dir() -> PathBuf {
    std::path::Path::new(&dll_full_path())
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Run `f` with the shared engine, loading it lazily on first use.
pub(crate) fn with_engine<R>(f: impl FnOnce(&mut ime_engine::Engine) -> R) -> Option<R> {
    let mut guard = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() && !ENGINE_TRIED.swap(true, Ordering::SeqCst) {
        let dir = dll_dir();
        let base = dir.join("dict").join("pinyin.bin");
        let ext = dir.join("data").join("pinyin.bin");
        match ime_engine::Engine::load_with_ext(&base, &ext) {
            Ok(mut e) => {
                e.load_user_model(&dir.join("user.tsf.db"));
                *guard = Some(e);
                dbg::log(&format!("engine loaded from {}", base.display()));
            }
            Err(err) => {
                // leave None; the input method still runs but produces no candidates
                dbg::log(&format!("engine load FAILED: {err} (base={})", base.display()));
            }
        }
    }
    match guard.as_mut() {
        Some(e) => Some(f(e)),
        None => None,
    }
}

pub(crate) fn save_user_model_now() {
    let dir = dll_dir();
    let mut guard = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = guard.as_mut() {
        let _ = e.save_user_model(&dir.join("user.tsf.db"));
    }
}

// ---------------------------------------------------------------------------
// IClassFactory

#[repr(C)]
struct ClassFactory {
    hdr: Iface,
    refs: AtomicUsize,
}

type FnQI = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HR;
type FnRef = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct CfVtbl {
    qi: FnQI,
    addref: FnRef,
    release: FnRef,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *mut *mut c_void) -> HR,
    lock_server: unsafe extern "system" fn(*mut c_void, i32) -> HR,
}

static CF_VTBL: CfVtbl = CfVtbl {
    qi: cf_qi,
    addref: cf_addref,
    release: cf_release,
    create_instance: cf_create_instance,
    lock_server: cf_lock_server,
};

fn create_factory() -> *mut ClassFactory {
    let cf = Box::into_raw(Box::new(ClassFactory {
        hdr: Iface {
            vtbl: &CF_VTBL as *const CfVtbl as *const c_void,
            obj: std::ptr::null_mut(),
        },
        refs: AtomicUsize::new(1),
    }));
    unsafe {
        (*cf).hdr.obj = cf as *mut c_void;
    }
    live_add();
    cf
}

unsafe extern "system" fn cf_qi(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HR {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if guid_eq(&*iid, &IID_IUNKNOWN) || guid_eq(&*iid, &IID_IClassFactory) {
        *out = this;
        cf_addref(this);
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cf_addref(this: *mut c_void) -> u32 {
    let hdr = &*(this as *const Iface);
    let cf = &*(hdr.obj as *const ClassFactory);
    (cf.refs.fetch_add(1, Ordering::SeqCst) + 1) as u32
}

unsafe extern "system" fn cf_release(this: *mut c_void) -> u32 {
    let hdr = &*(this as *const Iface);
    let cf_ptr = hdr.obj as *mut ClassFactory;
    let cf = &*cf_ptr;
    let n = cf.refs.fetch_sub(1, Ordering::SeqCst);
    if n == 1 {
        drop(Box::from_raw(cf_ptr));
        live_sub();
        0
    } else {
        (n - 1) as u32
    }
}

unsafe extern "system" fn cf_create_instance(
    _this: *mut c_void,
    punk_outer: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HR {
    if ppv.is_null() || riid.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if !punk_outer.is_null() {
        return CLASS_E_NOAGGREGATION;
    }
    let svc = create_text_service();
    let tip = &mut (*svc).tip as *mut Iface as *mut c_void;
    let mut out: *mut c_void = std::ptr::null_mut();
    let hr = qi(tip, &*riid, &mut out);
    if hr == S_OK && !out.is_null() {
        *ppv = out;
    }
    release(tip); // drop the creation reference
    hr
}

unsafe extern "system" fn cf_lock_server(_this: *mut c_void, _lock: i32) -> HR {
    S_OK
}

// ---------------------------------------------------------------------------
// DLL exports

#[no_mangle]
pub extern "system" fn DllMain(hinst: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        HINSTANCE_STORE.store(hinst as isize, Ordering::SeqCst);
        dbg::log("DLL_PROCESS_ATTACH");
    }
    1
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HR {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if !guid_eq(&*rclsid, &CLSID_TEXT_SERVICE) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let cf = create_factory();
    let hdr = &mut (*cf).hdr as *mut Iface as *mut c_void;
    let mut out: *mut c_void = std::ptr::null_mut();
    let hr = qi(hdr, &*riid, &mut out);
    if hr == S_OK && !out.is_null() {
        *ppv = out;
    }
    release(hdr); // drop the creation reference
    hr
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HR {
    if LIVE_OBJECTS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HR {
    reg::register_service()
}

#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HR {
    reg::unregister_service()
}

// silence unused import warning (HMODULE is referenced via hinstance's HHANDLE alias)
#[allow(dead_code)]
fn _module_handle(_h: HMODULE) {}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::core::GUID;

    #[test]
    fn class_factory_creates_service_with_expected_interfaces() {
        unsafe {
            let mut factory: *mut c_void = std::ptr::null_mut();
            let hr = DllGetClassObject(&CLSID_TEXT_SERVICE, &IID_IClassFactory, &mut factory);
            assert_eq!(hr, S_OK, "DllGetClassObject hr={hr:#x}");
            assert!(!factory.is_null());

            // IClassFactory::CreateInstance (slot 3)
            let create: unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                *const GUID,
                *mut *mut c_void,
            ) -> HR = vcall(factory, 3);
            let mut svc: *mut c_void = std::ptr::null_mut();
            let hr = create(
                factory,
                std::ptr::null_mut(),
                &IID_ITfTextInputProcessor,
                &mut svc,
            );
            assert_eq!(hr, S_OK, "CreateInstance hr={hr:#x}");
            assert!(!svc.is_null());

            // QI for ITfKeyEventSink must succeed (distinct interface pointer).
            let mut ks: *mut c_void = std::ptr::null_mut();
            let hr = qi(svc, &IID_ITfKeyEventSink, &mut ks);
            assert_eq!(hr, S_OK, "QI(ITfKeyEventSink) hr={hr:#x}");
            assert!(!ks.is_null());
            assert_ne!(svc as usize, ks as usize, "key interface is a distinct pointer");

            // QI for an unimplemented interface must fail cleanly.
            let mut bad: *mut c_void = std::ptr::null_mut();
            let hr = qi(svc, &IID_ITfEditSession, &mut bad);
            assert_eq!(hr, E_NOINTERFACE);
            assert!(bad.is_null());

            release(ks);
            release(svc);
            release(factory);
        }
    }

    #[test]
    fn class_factory_rejects_unknown_clsid() {
        unsafe {
            let mut factory: *mut c_void = std::ptr::null_mut();
            let hr = DllGetClassObject(&IID_IUNKNOWN, &IID_IClassFactory, &mut factory);
            assert_eq!(hr, CLASS_E_CLASSNOTAVAILABLE);
            assert!(factory.is_null());
        }
    }
}
