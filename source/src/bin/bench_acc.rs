// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// bench_acc.rs — sentence accuracy benchmark for the pinyin engine.
// usage: bench_acc <base.bin> [ext.bin] < eval_set.tsv
// input lines:  <pinyin>\t<ground-truth hanzi sentence>
// prints sentence top-1 / top-3 exact-match and top-1 character accuracy (LCS).

use ime_engine::Engine;
use std::io::BufRead;
use std::path::Path;

fn sentence_text(s: &ime_engine::Sentence) -> String {
    s.words.iter().map(|w| w.1.as_str()).collect()
}

fn lcs_similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut dp = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in 0..a.len() {
        for j in 0..b.len() {
            dp[i + 1][j + 1] = if a[i] == b[j] {
                dp[i][j] + 1
            } else {
                dp[i][j + 1].max(dp[i + 1][j])
            };
        }
    }
    dp[a.len()][b.len()] as f64 / b.len() as f64
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: bench_acc <base.bin> [ext.bin] < eval_set.tsv");
        std::process::exit(2);
    }
    let base = Path::new(&args[0]);
    let eng = if args.len() >= 2 && Path::new(&args[1]).exists() {
        Engine::load_with_ext(base, Path::new(&args[1]))
    } else {
        Engine::load(base)
    };
    let eng = eng.expect("dict load failed");

    let mut total = 0usize;
    let mut skipped = 0usize;
    let mut top1 = 0usize;
    let mut top3 = 0usize;
    let mut char_acc = 0.0f64;
    let mut errors = Vec::new();

    for line in std::io::stdin().lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut it = line.split('\t');
        let (Some(py), Some(truth)) = (it.next(), it.next()) else {
            continue;
        };
        let (py, truth) = (py.trim(), truth.trim());
        if py.is_empty() || truth.is_empty() {
            continue;
        }
        let sents = eng.decode_kbest(py, 3);
        if sents.is_empty() {
            skipped += 1;
            continue;
        }
        let texts: Vec<String> = sents.iter().map(sentence_text).collect();
        total += 1;
        if texts[0] == truth {
            top1 += 1;
        }
        if texts.iter().take(3).any(|t| t == truth) {
            top3 += 1;
        }
        char_acc += lcs_similarity(&texts[0], truth);
        if errors.len() < 5 && texts[0] != truth {
            errors.push(format!("  {py}\n    want: {truth}\n    got : {}", texts[0]));
        }
    }

    let pct = |n: usize| if total == 0 { 0.0 } else { n as f64 * 100.0 / total as f64 };
    println!("total={total} skipped={skipped}");
    println!("sentence top-1 = {:.2}% ({top1}/{total})", pct(top1));
    println!("sentence top-3 = {:.2}% ({top3}/{total})", pct(top3));
    println!("char acc (top-1, LCS) = {:.2}%", char_acc / total.max(1) as f64 * 100.0);
    if !errors.is_empty() {
        eprintln!("first {} errors:", errors.len());
        for e in errors {
            eprintln!("{e}");
        }
    }
}
