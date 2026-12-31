// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// com.rs — hand-rolled COM plumbing for the TSF text service (no external crates).
//
// windows-sys exposes TSF interfaces only as `*mut c_void`, so we read the
// vtable pointer ourselves and call through the right slot. Slot numbers and
// signatures are taken verbatim from the Windows SDK `msctf.h` (10.0.22621).

use std::ffi::c_void;
use windows_sys::core::GUID;

pub type HR = i32;

pub const S_OK: HR = 0;
pub const S_FALSE: HR = 1;
pub const E_NOINTERFACE: HR = 0x8000_4002u32 as HR;
pub const E_POINTER: HR = 0x8000_4003u32 as HR;
pub const E_FAIL: HR = 0x8000_4005u32 as HR;
pub const E_UNEXPECTED: HR = 0x8000_FFFFu32 as HR;
pub const E_OUTOFMEMORY: HR = 0x8007_000Eu32 as HR;
pub const CLASS_E_NOAGGREGATION: HR = 0x8004_0110u32 as HR;
pub const CLASS_E_CLASSNOTAVAILABLE: HR = 0x8004_0111u32 as HR;

// --- interface ids (msctf.h) -------------------------------------------------

pub const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
pub const IID_IClassFactory: GUID = GUID::from_u128(0x00000001_0000_0000_c000_000000000046);
pub const IID_ITfTextInputProcessor: GUID = GUID::from_u128(0xaa80e7f7_2021_11d2_93e0_0060b067b86e);
pub const IID_ITfTextInputProcessorEx: GUID =
    GUID::from_u128(0x6e4e2102_f9cd_433d_b496_303ce03a6507);
pub const IID_ITfKeyEventSink: GUID = GUID::from_u128(0xaa80e7f5_2021_11d2_93e0_0060b067b86e);
pub const IID_ITfEditSession: GUID = GUID::from_u128(0xaa80e803_2021_11d2_93e0_0060b067b86e);
pub const IID_ITfThreadMgr: GUID = GUID::from_u128(0xaa80e801_2021_11d2_93e0_0060b067b86e);
pub const IID_ITfKeystrokeMgr: GUID = GUID::from_u128(0xaa80e7f0_2021_11d2_93e0_0060b067b86e);
pub const IID_ITfInsertAtSelection: GUID = GUID::from_u128(0x55ce16ba_3014_41c1_9ceb_fade1446ac6c);
pub const IID_ITfInputProcessorProfiles: GUID =
    GUID::from_u128(0x1f02b6c5_7842_4ee6_8a0b_9a24183a95ca);
pub const IID_ITfCategoryMgr: GUID = GUID::from_u128(0xc3acefb5_f69d_4905_938f_fcadcf4be830);

// --- class ids / our own registration ids -----------------------------------

pub const CLSID_TF_ThreadMgr: GUID = GUID::from_u128(0x529a9e6b_6587_4f23_ab9e_9c7d683e3c50);
pub const CLSID_TF_InputProcessorProfiles: GUID =
    GUID::from_u128(0x33c53a50_f456_4884_b049_85fd643ecfed);
pub const CLSID_TF_CategoryMgr: GUID = GUID::from_u128(0xa4b544a1_438d_4b41_9325_869523e2d6c7);

/// Our text-service CLSID (must match `tsf/install.ps1`).
pub const CLSID_TEXT_SERVICE: GUID = GUID::from_u128(0x707A9E48_C812_407B_A957_D2C593F6A48C);
/// Our language-profile GUID (must match `tsf/install.ps1`).
pub const GUID_PROFILE: GUID = GUID::from_u128(0xB61715B4_5311_48C4_99E5_ACA435F416BE);

// --- TSF categories (verified against Uuid.Lib) -----------------------------

pub const GUID_TFCAT_TIP_KEYBOARD: GUID = GUID::from_u128(0x34745C63_B2F0_4784_8B67_5E12C8701A31);
pub const GUID_TFCAT_TIPCAP_UIELEMENTENABLED: GUID =
    GUID::from_u128(0x49D2F9CF_1F5E_11D7_A6D3_00065B84435C);
pub const GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT: GUID =
    GUID::from_u128(0xCCF05DD7_4A87_11D7_A6E2_00065B84435C);
pub const GUID_TFCAT_TIPCAP_COMLESS: GUID = GUID::from_u128(0x364215D9_75BC_11D7_A6EF_00065B84435C);
pub const GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT: GUID =
    GUID::from_u128(0x13A016DF_560B_46CD_947A_4C3AF1E0E35D);
pub const GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT: GUID =
    GUID::from_u128(0x25504FB4_7BAB_4BC1_9C69_CF81890F0EF5);

/// LANGID for zh-CN.
pub const LANGID_ZH_CN: u16 = 0x0804;

// --- vtable access -----------------------------------------------------------

#[inline]
pub unsafe fn vcall<F: Copy>(obj: *mut c_void, slot: usize) -> F {
    let vt = *(obj as *const *const *const c_void);
    std::mem::transmute_copy(&*vt.add(slot))
}

pub fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

// --- IUnknown ----------------------------------------------------------------

pub unsafe fn add_ref(obj: *mut c_void) -> u32 {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = vcall(obj, 1);
    f(obj)
}

pub unsafe fn release(obj: *mut c_void) -> u32 {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = vcall(obj, 2);
    f(obj)
}

pub unsafe fn qi(obj: *mut c_void, iid: &GUID, out: &mut *mut c_void) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HR =
        vcall(obj, 0);
    f(obj, iid as *const GUID, out as *mut *mut c_void)
}

// --- ITfThreadMgr / ITfKeystrokeMgr -----------------------------------------

pub unsafe fn thread_mgr_activate(tm: *mut c_void, ptid: *mut u32) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, *mut u32) -> HR = vcall(tm, 3);
    f(tm, ptid)
}

pub unsafe fn keystroke_mgr_advise(
    km: *mut c_void,
    tid: u32,
    sink: *mut c_void,
    foreground: i32,
) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, u32, *mut c_void, i32) -> HR = vcall(km, 3);
    f(km, tid, sink, foreground)
}

pub unsafe fn keystroke_mgr_unadvise(km: *mut c_void, tid: u32) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, u32) -> HR = vcall(km, 4);
    f(km, tid)
}

// --- ITfContext / ITfInsertAtSelection --------------------------------------

pub const TF_ES_SYNC: u32 = 0x1;
pub const TF_ES_READWRITE: u32 = 0x6;

pub unsafe fn context_request_edit_session(
    ctx: *mut c_void,
    tid: u32,
    session: *mut c_void,
    flags: u32,
    phr: *mut HR,
) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, u32, *mut c_void, u32, *mut HR) -> HR =
        vcall(ctx, 3);
    f(ctx, tid, session, flags, phr)
}

pub unsafe fn context_insert_at_selection(ctx: *mut c_void) -> *mut c_void {
    let mut ins: *mut c_void = std::ptr::null_mut();
    if qi(ctx, &IID_ITfInsertAtSelection, &mut ins) == S_OK && !ins.is_null() {
        ins
    } else {
        std::ptr::null_mut()
    }
}

pub unsafe fn insert_text_at_selection(
    ins: *mut c_void,
    ec: u32,
    text: *const u16,
    cch: i32,
) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, u32, u32, *const u16, i32, *mut *mut c_void)
        -> HR = vcall(ins, 3);
    let mut range: *mut c_void = std::ptr::null_mut();
    let hr = f(ins, ec, 0, text, cch, &mut range);
    if !range.is_null() {
        release(range);
    }
    hr
}

// --- registration APIs (ITfInputProcessorProfiles / ITfCategoryMgr) ---------

pub unsafe fn profiles_register(p: *mut c_void, clsid: &GUID) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID) -> HR = vcall(p, 3);
    f(p, clsid as *const GUID)
}

pub unsafe fn profiles_unregister(p: *mut c_void, clsid: &GUID) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID) -> HR = vcall(p, 4);
    f(p, clsid as *const GUID)
}

pub unsafe fn profiles_add_language_profile(
    p: *mut c_void,
    clsid: &GUID,
    langid: u16,
    profile: &GUID,
    desc: *const u16,
    cch_desc: u32,
    icon_file: *const u16,
    cch_file: u32,
    icon_index: u32,
) -> HR {
    let f: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        u16,
        *const GUID,
        *const u16,
        u32,
        *const u16,
        u32,
        u32,
    ) -> HR = vcall(p, 5);
    f(
        p,
        clsid as *const GUID,
        langid,
        profile as *const GUID,
        desc,
        cch_desc,
        icon_file,
        cch_file,
        icon_index,
    )
}

pub unsafe fn profiles_remove_language_profile(
    p: *mut c_void,
    clsid: &GUID,
    langid: u16,
    profile: &GUID,
) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, u16, *const GUID) -> HR = vcall(p, 6);
    f(p, clsid as *const GUID, langid, profile as *const GUID)
}

pub unsafe fn category_register(
    c: *mut c_void,
    clsid: &GUID,
    catid: &GUID,
    guid: &GUID,
) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *const GUID) -> HR =
        vcall(c, 3);
    f(c, clsid as *const GUID, catid as *const GUID, guid as *const GUID)
}

pub unsafe fn category_unregister(
    c: *mut c_void,
    clsid: &GUID,
    catid: &GUID,
    guid: &GUID,
) -> HR {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *const GUID) -> HR =
        vcall(c, 4);
    f(c, clsid as *const GUID, catid as *const GUID, guid as *const GUID)
}
