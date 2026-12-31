// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// build.rs — collect the installer payload and embed the manifest + icon.
//
// Payload sources are read from the repo (relative to this crate) if they
// exist; a missing source becomes a zero-length OUT_DIR file so the binary
// still compiles (runtime skips empty payloads).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn stage(src: &Path, dst: &Path) {
    if src.exists() {
        if let Err(e) = fs::copy(src, dst) {
            println!("cargo:warning=failed to copy {}: {e}", src.display());
            let _ = fs::write(dst, b"");
        }
    } else {
        let _ = fs::write(dst, b"");
        println!("cargo:warning=payload missing: {}", src.display());
    }
    println!("cargo:rerun-if-changed={}", src.display());
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let repo = manifest_dir.join("../.."); // PinyinIME repo root
    let tsf = manifest_dir.join("../tsf");

    let payloads: [(&str, PathBuf); 6] = [
        (
            "p_tsf.dll",
            tsf.join("target/release/PinyinImeTsf.dll"),
        ),
        ("p_ime.exe", repo.join("PinyinIME.exe")),
        ("p_tray.exe", repo.join("source/target/release/PinyinIMETray.exe")),
        ("p_ime.ico", repo.join("PinyinIME.ico")),
        ("p_dict.bin", repo.join("dict/pinyin.bin")),
        ("p_data.bin", repo.join("data/pinyin.bin")),
    ];
    for (name, src) in payloads {
        stage(&src, &out_dir.join(name));
    }

    // Manifest (requireAdministrator) + icon. rc.exe is on PATH under vcvars64.
    let res = out_dir.join("installer.res");
    let status = Command::new("rc.exe")
        .arg("/fo")
        .arg(&res)
        .arg("installer.rc")
        .status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", res.display()),
        _ => println!("cargo:warning=rc.exe unavailable; installer built without manifest/icon"),
    }
    println!("cargo:rerun-if-changed=installer.rc");
    println!("cargo:rerun-if-changed=installer.manifest");
}
