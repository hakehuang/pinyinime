// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// reg.rs — DllRegisterServer / DllUnregisterServer.
//
// Registers the text service with TSF: the COM CLSID (InprocServer32) plus the
// TIP profile and categories via ITfInputProcessorProfiles / ITfCategoryMgr
// (the same calls Microsoft's SampleIME uses). Requires administrator (HKLM).

use std::ffi::c_void;

use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_WRITE, REG_SZ,
};

use crate::com::*;

fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

unsafe fn set_string(subkey: &str, value_name: &str, data: &str) -> bool {
    let sk = wide(subkey);
    let mut hk: HKEY = 0;
    let rc = RegCreateKeyExW(
        HKEY_LOCAL_MACHINE,
        sk.as_ptr(),
        0,
        std::ptr::null(),
        0,
        KEY_WRITE,
        std::ptr::null(),
        &mut hk,
        std::ptr::null_mut(),
    );
    if rc != 0 {
        return false;
    }
    let vn = wide(value_name);
    let dw = wide(data);
    let bytes = (dw.len() * 2) as u32;
    let rc2 = RegSetValueExW(hk, vn.as_ptr(), 0, REG_SZ, dw.as_ptr() as *const u8, bytes);
    RegCloseKey(hk);
    rc2 == 0
}

fn clsid_key() -> String {
    // must match com::CLSID_TEXT_SERVICE
    r"SOFTWARE\Classes\CLSID\{707A9E48-C812-407B-A957-D2C593F6A48C}".to_string()
}

pub fn register_service() -> HR {
    unsafe {
        let hr_init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let dll = crate::dll_full_path();

        // 1) COM in-proc server registration.
        let key = clsid_key();
        let mut ok = set_string(&key, "", "PinyinIME TSF Text Service");
        ok &= set_string(&format!(r"{}\InprocServer32", key), "", &dll);
        ok &= set_string(
            &format!(r"{}\InprocServer32", key),
            "ThreadingModel",
            "Apartment",
        );
        if !ok {
            if hr_init >= 0 {
                CoUninitialize();
            }
            return E_FAIL;
        }

        // 2) TIP profile registration.
        let mut profiles: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_TF_InputProcessorProfiles,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER as u32,
            &IID_ITfInputProcessorProfiles,
            &mut profiles,
        );
        if hr == S_OK && !profiles.is_null() {
            profiles_register(profiles, &CLSID_TEXT_SERVICE);
            let desc = wide("PinyinIME 拼音输入法");
            profiles_add_language_profile(
                profiles,
                &CLSID_TEXT_SERVICE,
                LANGID_ZH_CN,
                &GUID_PROFILE,
                desc.as_ptr(),
                (desc.len() - 1) as u32,
                std::ptr::null(),
                0,
                0,
            );
            release(profiles);
        } else {
            ok = false;
        }

        // 3) TSF categories (keyboard + useful capabilities).
        let mut cat: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_TF_CategoryMgr,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER as u32,
            &IID_ITfCategoryMgr,
            &mut cat,
        );
        if hr == S_OK && !cat.is_null() {
            for guid in [
                &GUID_TFCAT_TIP_KEYBOARD,
                &GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
                &GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
                &GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
                &GUID_TFCAT_TIPCAP_COMLESS,
            ] {
                category_register(cat, &CLSID_TEXT_SERVICE, guid, &CLSID_TEXT_SERVICE);
            }
            release(cat);
        } else {
            ok = false;
        }

        if hr_init >= 0 {
            CoUninitialize();
        }
        if ok {
            S_OK
        } else {
            E_FAIL
        }
    }
}

pub fn unregister_service() -> HR {
    unsafe {
        let hr_init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);

        let mut profiles: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_TF_InputProcessorProfiles,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER as u32,
            &IID_ITfInputProcessorProfiles,
            &mut profiles,
        );
        if hr == S_OK && !profiles.is_null() {
            profiles_remove_language_profile(profiles, &CLSID_TEXT_SERVICE, LANGID_ZH_CN, &GUID_PROFILE);
            profiles_unregister(profiles, &CLSID_TEXT_SERVICE);
            release(profiles);
        }

        let mut cat: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_TF_CategoryMgr,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER as u32,
            &IID_ITfCategoryMgr,
            &mut cat,
        );
        if hr == S_OK && !cat.is_null() {
            for guid in [
                &GUID_TFCAT_TIP_KEYBOARD,
                &GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
                &GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
                &GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
                &GUID_TFCAT_TIPCAP_COMLESS,
            ] {
                category_unregister(cat, &CLSID_TEXT_SERVICE, guid, &CLSID_TEXT_SERVICE);
            }
            release(cat);
        }

        // 4) Remove the COM CLSID key.
        let key = wide(&clsid_key());
        RegDeleteTreeW(HKEY_LOCAL_MACHINE, key.as_ptr());

        if hr_init >= 0 {
            CoUninitialize();
        }
        S_OK
    }
}
