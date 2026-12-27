// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// build.rs — embed PinyinIME.ico into the Windows .exe as icon resource ID 1,
// so Explorer / the taskbar / the file itself show the custom icon (not the
// generic default). Uses the MSVC resource compiler (rc.exe), which is on PATH
// when building under vcvars64; otherwise it degrades to no icon.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=PinyinIME.ico");

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("app.rc");
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("PinyinIME.ico");
    if !manifest.exists() || !icon.exists() {
        println!("cargo:warning=app.rc/PinyinIME.ico missing; building without embedded icon");
        return;
    }

    let out_dir = std::env::var("OUT_DIR").unwrap_or_else(|_| ".".to_string());
    let res = Path::new(&out_dir).join("app.res");

    let status = std::process::Command::new("rc.exe")
        .arg("/fo")
        .arg(&res)
        .arg(&manifest)
        .status();

    match status {
        Ok(s) if s.success() => {
            // Link the compiled resource into every binary target (PinyinIME.exe).
            println!("cargo:rustc-link-arg-bins={}", res.display());
        }
        _ => {
            println!("cargo:warning=rc.exe unavailable; building without embedded icon");
        }
    }
}
