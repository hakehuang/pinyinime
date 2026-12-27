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
    win::run();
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
