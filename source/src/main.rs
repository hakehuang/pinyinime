// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// main.rs — entry point.
// Windows: low-level keyboard hook IME with candidate window (win.rs).
// Other OS: small CLI demo of the engine (for testing).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod win;

mod engine;

use engine::Engine;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        match args[1].as_str() {
            "--export-user" => std::process::exit(cli_migrate(&args, true)),
            "--import-user" => std::process::exit(cli_migrate(&args, false)),
            "--help" | "-h" => {
                win::info_box(
                    "用法:\n  PinyinIME                        启动输入法\n  \
                     PinyinIME --export-user [文件]    导出用户数据（默认 user.migrate.db）\n  \
                     PinyinIME --import-user [文件]    导入用户数据\n  \
                     PinyinIME --lang <语言>           配合导出/导入：指定语言（默认 pinyin）",
                );
                return;
            }
            _ => {}
        }
    }
    win::run();
}

/// Resolve the exe's directory (where user.db / user.migrate.db live).
#[cfg(windows)]
fn exe_dir() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// Handle `--export-user` / `--import-user` from the command line. Returns the
/// process exit code (0 ok, 1 error).
#[cfg(windows)]
fn cli_migrate(args: &[String], export: bool) -> i32 {
    let dir = exe_dir();
    let mut lang = "pinyin".to_string();
    let mut path_arg: Option<String> = None;
    let mut i = 2;
    while i < args.len() {
        if args[i] == "--lang" && i + 1 < args.len() {
            lang = args[i + 1].clone();
            i += 2;
        } else if !args[i].starts_with("--") && path_arg.is_none() {
            path_arg = Some(args[i].clone());
            i += 1;
        } else {
            i += 1;
        }
    }
    let db = if lang == "pinyin" {
        dir.join("user.db")
    } else {
        dir.join(format!("user.{lang}.db"))
    };
    let default_mig = dir.join("user.migrate.db");
    if export {
        let out = path_arg
            .map(std::path::PathBuf::from)
            .unwrap_or(default_mig);
        match engine::export_user_db(&db, &out) {
            Ok(()) => {
                win::info_box(&format!("已导出用户数据到：\n{}", out.display()));
                0
            }
            Err(e) => {
                win::info_box(&format!("导出失败：{e}"));
                1
            }
        }
    } else {
        if win::single_instance_running() {
            win::info_box("请先退出正在运行的 PinyinIME，再执行导入。");
            return 1;
        }
        let src = path_arg
            .map(std::path::PathBuf::from)
            .unwrap_or(default_mig);
        match engine::import_user_db(&src, &db) {
            Ok(()) => {
                win::info_box(&format!("导入成功：\n{}", db.display()));
                0
            }
            Err(e) => {
                win::info_box(&format!("导入失败：{e}"));
                1
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {
    // CLI demo: pinyin-ime <dict.bin> "letters" ...
    let args: Vec<String> = std::env::args().collect();
    let dict_path = std::path::Path::new(
        if args.len() > 1 { args[1].as_str() } else { "dict/pinyin.bin" },
    );
    let t0 = std::time::Instant::now();
    let eng = Engine::load(dict_path).expect("failed to load dict");
    println!("dict loaded in {} ms", t0.elapsed().as_millis());

    if args.len() > 2 {
        for q in &args[2..] {
            let t = std::time::Instant::now();
            let items = eng.suggest(q, 30);
            let dt = t.elapsed();
            println!("{} -> ({:.3} ms)", q, dt.as_secs_f64() * 1000.0);
            for (i, it) in items.iter().enumerate() {
                println!(
                    "  {}. {} [score {:.2} freq {} fuzzy {} partial {}]",
                    i + 1, it.text, it.score, it.freq, it.fuzzy, it.partial
                );
            }
        }
    } else {
        // benchmark a few typical inputs
        for q in ["ni", "nihao", "jintian", "jintiantianqibucuo", "renminribao", "zang"] {
            let t = std::time::Instant::now();
            let items = eng.suggest(q, 30);
            let dt = t.elapsed();
            let top: Vec<&str> = items.iter().map(|i| i.text.as_str()).take(3).collect();
            println!("{q:>22} -> {:>8.3} ms  {:?}", dt.as_secs_f64() * 1000.0, top);
        }
    }
}
// 注：部分内容可能由AI生成
