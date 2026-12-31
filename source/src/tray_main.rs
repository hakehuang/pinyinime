// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// tray_main.rs — tray companion for the TSF text service.
//
// A TSF text service (PinyinImeTsf.dll) is an in-proc DLL with no process or
// UI of its own. This tiny exe provides the tray icon + right-click menu
// (关于/版本, 退出) without installing any keyboard hook.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod win;

mod engine;

#[cfg(windows)]
fn main() {
    win::run_tray_only();
}

#[cfg(not(windows))]
fn main() {}
// 注：部分内容可能由AI生成
