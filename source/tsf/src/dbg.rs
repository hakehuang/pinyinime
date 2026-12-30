// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// dbg.rs — tiny diagnostics log for the TSF text service.
// Writes to %TEMP%\pinyinime-tsf.log. Off by default unless the file already
// exists OR the env var PINYINIME_TSF_LOG is set; this keeps normal operation
// silent while letting the owner flip it on to diagnose a host app.

use std::io::Write;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());
static ENABLED: AtomicU8 = AtomicU8::new(0); // 0=unknown, 1=off, 2=on

fn enabled() -> bool {
    match ENABLED.load(Ordering::Relaxed) {
        2 => true,
        1 => false,
        _ => {
            let on = std::env::var("PINYINIME_TSF_LOG").is_ok()
                || std::env::temp_dir().join("pinyinime-tsf.log").exists();
            ENABLED.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
    }
}

pub fn log(msg: &str) {
    if !enabled() {
        return;
    }
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = std::env::temp_dir().join("pinyinime-tsf.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[pid {}] {msg}", std::process::id());
    }
}
