// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// dict_check.rs — load a pinyin.bin (or base+ext) and print suggestions (console bin).
// usage: dict_check <base.bin> [ext.bin] [query ...]
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: dict_check <base.bin> [ext.bin] [query ...]");
        std::process::exit(2);
    }
    let (base, ext, queries): (&str, Option<&str>, &[String]) = if args.len() >= 2 && Path::new(&args[1]).exists() {
        (&args[0], Some(&args[1]), &args[2..])
    } else {
        (&args[0], None, &args[1..])
    };

    let t = std::time::Instant::now();
    let eng = match ext {
        Some(e) => {
            eprintln!("loading base={base} ext={e}");
            ime_engine::Engine::load_with_ext(Path::new(base), Path::new(e))
        }
        None => ime_engine::Engine::load(Path::new(base)),
    };
    let eng = match eng {
        Ok(e) => e,
        Err(e) => {
            eprintln!("LOAD FAILED: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("loaded in {} ms", t.elapsed().as_millis());

    let default_queries = [
        "nihao".to_string(),
        "zifuchuan".to_string(),
        "xinge".to_string(),
        "jintian".to_string(),
    ];
    let qs: &[String] = if queries.is_empty() { &default_queries } else { queries };
    for q in qs {
        let items = eng.suggest(q, 10);
        let top: Vec<&str> = items.iter().take(5).map(|i| i.text.as_str()).collect();
        println!("{q:>16} -> {top:?}");
    }
}
