// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// main.rs — PinyinIME setup program.
//
// Self-contained installer: the payload (PinyinImeTsf.dll, dict/pinyin.bin,
// optional data/pinyin.bin, hook PinyinIME.exe, PinyinIME.ico) is embedded at
// build time. Installs to %ProgramFiles%\PinyinIME, registers the TSF text
// service, and writes an Add/Remove Programs entry whose uninstall command is
// `PinyinIME-Setup.exe --uninstall --dir <dir>`.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_WRITE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_YESNO,
};

const APP_NAME: &str = "PinyinIME 拼音输入法";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PinyinIME";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "PinyinIMETray";

static TSF_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/p_tsf.dll"));
static IME_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/p_ime.exe"));
static TRAY_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/p_tray.exe"));
static IME_ICO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/p_ime.ico"));
static DICT_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/p_dict.bin"));
static DATA_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/p_data.bin"));

// ---------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

fn wide_bytes(s: &str) -> Vec<u8> {
    let mut v: Vec<u8> = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn message(text: &str, flags: u32) -> i32 {
    unsafe {
        let t = wide(text);
        let cap = wide(APP_NAME);
        MessageBoxW(0, t.as_ptr(), cap.as_ptr(), flags)
    }
}

fn default_install_dir() -> PathBuf {
    // Install under the user's LOCALAPPDATA so the input method can write its
    // user model (user.db / user.tsf.db) and logs next to itself without
    // needing admin at runtime. (Program Files is read-only for normal users,
    // and this app keeps its data beside the binary.)
    if let Ok(lad) = std::env::var("LOCALAPPDATA") {
        if !lad.is_empty() {
            return PathBuf::from(lad).join("Programs").join("PinyinIME");
        }
    }
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    PathBuf::from(pf).join("PinyinIME")
}

fn current_exe() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "PinyinIME-Setup.exe".to_string())
}

fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, data)
}

// --- registry helpers -------------------------------------------------------

unsafe fn open_key_root(root: HKEY, subkey: &str) -> HKEY {
    let sk = wide(subkey);
    let mut hk: HKEY = 0;
    let rc = RegCreateKeyExW(
        root,
        sk.as_ptr(),
        0,
        std::ptr::null(),
        0,
        KEY_WRITE,
        std::ptr::null(),
        &mut hk,
        std::ptr::null_mut(),
    );
    if rc == 0 {
        hk
    } else {
        0
    }
}

unsafe fn open_key(subkey: &str) -> HKEY {
    open_key_root(HKEY_LOCAL_MACHINE, subkey)
}

unsafe fn set_str(hk: HKEY, name: &str, data: &str) {
    let n = wide(name);
    let d = wide(data);
    RegSetValueExW(hk, n.as_ptr(), 0, REG_SZ, d.as_ptr() as *const u8, (d.len() * 2) as u32);
}

unsafe fn set_dword(hk: HKEY, name: &str, data: u32) {
    let n = wide(name);
    let b = data.to_le_bytes();
    RegSetValueExW(hk, n.as_ptr(), 0, REG_DWORD, b.as_ptr(), 4);
}

// --- DLL registration -------------------------------------------------------

/// Load `dll_path` and call its named export (e.g. DllRegisterServer).
unsafe fn call_dll_export(dll_path: &Path, export: &str) -> bool {
    let path_w = wide(&dll_path.to_string_lossy());
    let h: HMODULE = LoadLibraryW(path_w.as_ptr());
    if h == 0 {
        return false;
    }
    let name = wide_bytes(export);
    let proc = GetProcAddress(h, name.as_ptr());
    let ok = match proc {
        Some(f) => {
            let call: unsafe extern "system" fn() -> i32 = std::mem::transmute(f);
            call() == 0
        }
        None => false,
    };
    FreeLibrary(h);
    ok
}

// --- install / uninstall ----------------------------------------------------

fn do_install(dir: &Path, silent: bool) -> i32 {
    if !silent {
        let msg = format!(
            "将安装 {APP_NAME} v{APP_VERSION} 到：\n{}\n\n\
             安装内容：\n\
             · PinyinImeTsf.dll（TSF 文本服务，注册为系统输入法，不用全局键盘钩子）\n\
             · dict\\pinyin.bin（词库，{}）\n\
             · 后备程序 PinyinIME.exe 与图标（如需使用钩子版）\n\n\
             继续安装吗？",
            dir.display(),
            if DICT_BIN.is_empty() {
                "未随安装包提供".to_string()
            } else {
                format!("{} MB", DICT_BIN.len() / (1024 * 1024))
            }
        );
        if message(&msg, MB_YESNO | MB_ICONINFORMATION) != IDYES {
            return 0;
        }
    }

    if TSF_DLL.is_empty() {
        let m = format!(
            "安装包内没有 PinyinImeTsf.dll（构建时未找到 TSF 产出的 DLL）。\n\
             请先在 source/tsf 下构建 TSF 版本再重新构建安装程序。"
        );
        message(&m, MB_OK | MB_ICONERROR);
        return 1;
    }

    let mut errors: Vec<String> = Vec::new();

    if let Err(e) = std::fs::create_dir_all(dir) {
        message(
            &format!("无法创建安装目录：\n{}\n\n{e}", dir.display()),
            MB_OK | MB_ICONERROR,
        );
        return 1;
    }

    let put = |name: &str, data: &[u8], errs: &mut Vec<String>| {
        if data.is_empty() {
            return;
        }
        if let Err(e) = write_file(&dir.join(name), data) {
            if name == "PinyinImeTsf.dll" {
                errs.push(format!(
                    "{name}: {e}\n  （DLL 可能被正在使用输入法的程序占用；请关闭这些程序或重启后，再运行安装程序）"
                ));
            } else {
                errs.push(format!("{name}: {e}"));
            }
        }
    };
    put("PinyinImeTsf.dll", TSF_DLL, &mut errors);
    put("PinyinIME.exe", IME_EXE, &mut errors);
    put("PinyinIME.ico", IME_ICO, &mut errors);
    put("PinyinIMETray.exe", TRAY_EXE, &mut errors);
    put("dict/pinyin.bin", DICT_BIN, &mut errors);
    put("data/pinyin.bin", DATA_BIN, &mut errors);

    // Register the TSF text service (writes HKLM; installer runs elevated).
    let registered = unsafe { call_dll_export(&dir.join("PinyinImeTsf.dll"), "DllRegisterServer") };
    if !registered {
        errors.push("DllRegisterServer 失败（TSF 文本服务未注册）".to_string());
    }

    // Add/Remove Programs entry.
    unsafe {
        let hk = open_key(UNINSTALL_KEY);
        if hk != 0 {
            set_str(hk, "DisplayName", APP_NAME);
            set_str(hk, "DisplayVersion", APP_VERSION);
            set_str(hk, "Publisher", "Hake Huang");
            set_str(hk, "InstallLocation", &dir.to_string_lossy());
            let icon = dir.join("PinyinIME.ico");
            let icon_s = if IME_ICO.is_empty() {
                dir.join("PinyinImeTsf.dll").to_string_lossy().to_string()
            } else {
                icon.to_string_lossy().to_string()
            };
            set_str(hk, "DisplayIcon", &icon_s);
            set_str(
                hk,
                "UninstallString",
                &format!(
                    "\"{}\" --uninstall --dir \"{}\"",
                    current_exe(),
                    dir.display()
                ),
            );
            set_dword(hk, "NoModify", 1);
            set_dword(hk, "NoRepair", 1);
            RegCloseKey(hk);
        } else {
            errors.push("写入卸载信息失败（无管理员权限？）".to_string());
        }

        // Tray companion: start at login (per-user Run key).
        if !TRAY_EXE.is_empty() {
            let rk = open_key_root(HKEY_CURRENT_USER, RUN_KEY);
            if rk != 0 {
                let tray_path = dir.join("PinyinIMETray.exe");
                set_str(rk, RUN_VALUE, &format!("\"{}\"", tray_path.display()));
                RegCloseKey(rk);
            } else {
                errors.push("写入开机启动项失败（托盘图标需手动运行 PinyinIMETray.exe）".to_string());
            }
        }
    }

    if errors.is_empty() {
        let ok = format!(
            "安装完成。\n\n\
             位置：{}\n\n\
             启用方式：\n\
             设置 → 时间和语言 → 语言和区域 → 中文(简体) → 选项 → 添加键盘 → {APP_NAME}\n\
             然后用 Win+空格 切换到它。\n\n\
             托盘：运行 PinyinIMETray.exe（已设为登录自启），右键托盘图标可看「关于（版本）」/退出。",
            dir.display()
        );
        message(&ok, MB_OK | MB_ICONINFORMATION);
        0
    } else {
        let err = format!(
            "安装完成但有以下问题：\n\n{}\n\n位置：{}",
            errors.join("\n"),
            dir.display()
        );
        message(&err, MB_OK | MB_ICONERROR);
        1
    }
}

fn do_uninstall(dir: &Path, silent: bool) -> i32 {
    if !silent {
        let msg = format!(
            "将卸载 {APP_NAME} 并删除：\n{}\n\n继续吗？",
            dir.display()
        );
        if message(&msg, MB_YESNO | MB_ICONINFORMATION) != IDYES {
            return 0;
        }
    }

    let dll = dir.join("PinyinImeTsf.dll");
    if dll.exists() {
        unsafe {
            call_dll_export(&dll, "DllUnregisterServer");
        }
    }

    // Remove the Add/Remove Programs entry and the per-user login autostart.
    unsafe {
        let k = wide(UNINSTALL_KEY);
        RegDeleteTreeW(HKEY_LOCAL_MACHINE, k.as_ptr());
        let rk = wide(RUN_KEY);
        let rv = wide(RUN_VALUE);
        RegDeleteKeyValueW(HKEY_CURRENT_USER, rk.as_ptr(), rv.as_ptr());
        // also stop a running tray companion so files can be deleted
        let _ = std::process::Command::new("taskkill")
            .args(["/f", "/im", "PinyinIMETray.exe"])
            .output();
    }

    // Remove installed files. Best effort: loaded DLLs may block deletion.
    let mut leftover = false;
    if dir.exists() {
        if std::fs::remove_dir_all(dir).is_err() {
            leftover = true;
        }
    }

    if leftover {
        message(
            &format!(
                "已注销输入法并删除卸载信息。\n\
                 但目录未能完全删除（文件可能被正在使用的程序占用）：\n{}\n\n\
                 请关闭正在使用 PinyinIME 的程序后删除该目录，或重启后再删除。",
                dir.display()
            ),
            MB_OK | MB_ICONINFORMATION,
        );
    } else if !silent {
        message(&format!("已卸载 {APP_NAME}。"), MB_OK | MB_ICONINFORMATION);
    }
    0
}

// ---------------------------------------------------------------------------

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut uninstall = false;
    let mut silent = false;
    let mut dir: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--uninstall" | "/uninstall" | "-u" => uninstall = true,
            "--silent" | "/S" => silent = true,
            "--dir" | "/D" => {
                if i + 1 < args.len() {
                    dir = Some(PathBuf::from(&args[i + 1]));
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    let target = dir.unwrap_or_else(default_install_dir);
    let code = if uninstall {
        do_uninstall(&target, silent)
    } else {
        do_install(&target, silent)
    };
    std::process::exit(code);
}
