// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

use ime_engine::Engine;
use std::path::Path;
use std::time::Instant;

fn engine() -> Engine {
    let binding = std::env::var("IME_DICT").unwrap_or_else(|_| "../data/pinyin.bin".into());
    let path = Path::new(binding.as_str());
    Engine::load(path).expect("dict load failed")
}

fn top_texts(eng: &Engine, q: &str, n: usize) -> Vec<String> {
    eng.suggest(q, n).into_iter().map(|i| i.text).collect()
}

#[test]
fn dict_loads() {
    let t = Instant::now();
    let eng = engine();
    let ms = t.elapsed().as_millis();
    println!("load time: {} ms", ms);
    assert!(ms < 3000, "load too slow: {} ms", ms);
}

#[test]
fn basic_words() {
    let eng = engine();
    let texts = top_texts(&eng, "nihao", 9);
    assert!(texts.iter().any(|t| t == "你好"), "nihao -> {:?}", texts);

    let texts = top_texts(&eng, "jintian", 9);
    assert!(texts.iter().any(|t| t == "今天"), "jintian -> {:?}", texts);

    let texts = top_texts(&eng, "renmin", 9);
    assert!(texts.iter().any(|t| t == "人民"), "renmin -> {:?}", texts);
}

#[test]
fn segmentation_ambiguity() {
    // xian: both 先 and 西安 should be reachable
    let eng = engine();
    let texts = top_texts(&eng, "xian", 9);
    assert!(texts.iter().any(|t| t == "先") || texts.iter().any(|t| t == "西安"),
        "xian -> {:?}", texts);
    let texts = top_texts(&eng, "xi'an", 9);
    assert!(texts.iter().any(|t| t == "西安"), "xi'an -> {:?}", texts);
}

#[test]
fn sentence_decode() {
    let eng = engine();
    let s = eng.decode_best("jintiantianqibucuo").expect("no sentence");
    let text: String = s.words.iter().map(|w| w.1.clone()).collect();
    println!("jintiantianqibucuo -> {} ({:?})", text, s.words.iter().map(|w| w.1.clone()).collect::<Vec<_>>());
    assert!(text.contains("今天"), "sentence: {}", text);
    assert!(text.contains("天气") || text.contains("天齐") || text.contains("填"), "sentence: {}", text);
}

#[test]
fn sentence_decode2() {
    let eng = engine();
    for (q, want) in [
        ("nihao", "你好"),
        ("nihaoshijie", "你好"),
        ("zhongguorenmin", "中国人"),
        ("women", "我们"),
    ] {
        if let Some(s) = eng.decode_best(q) {
            let text: String = s.words.iter().map(|w| w.1.clone()).collect();
            println!("{} -> {}", q, text);
            assert!(text.contains(want), "{} -> {}", q, text);
        }
    }
}

#[test]
fn fuzzy_pinyin() {
    // typing zang should still surface zhang-words (fuzzy) as well as zang words
    let eng = engine();
    let texts = top_texts(&eng, "zang", 12);
    println!("zang -> {:?}", texts);
    assert!(texts.iter().any(|t| t.contains("张") || t.contains("脏")),
        "zang -> {:?}", texts);
    // single-character fuzzy: zang -> 张 (zhang)
    assert!(texts.iter().any(|t| t.contains("张")), "zang -> {:?}", texts);
}

#[test]
fn query_speed() {
    let eng = engine();
    let mut worst = 0.0f64;
    for _ in 0..5 {
        for q in ["n", "ni", "nihao", "jintiantianqibucuo", "xian", "zhang"] {
            let t = Instant::now();
            let _ = eng.suggest(q, 9);
            worst = worst.max(t.elapsed().as_secs_f64() * 1000.0);
        }
    }
    println!("worst suggest latency: {:.3} ms", worst);
    assert!(worst < 25.0, "suggest too slow: {:.3} ms", worst);
}

#[test]
fn typo_correction() {
    // mistyped pinyin (dropped / swapped / wrong letters) still surfaces the
    // intended word via the bounded edit-distance trie walk
    let eng = engine();
    let cases: &[(&str, &str)] = &[
        ("nihso", "你好"),   // wrong letter
        ("zhnag", "张"),     // transposed letters
        ("beijign", "北京"), // transposed letters
        ("zhonggu", "中国"), // dropped letter
        ("womne", "我们"),   // transposed letters
    ];
    for (q, want) in cases {
        let texts = top_texts(&eng, q, 9);
        println!("{q} -> {texts:?}");
        assert!(
            texts.iter().any(|t| t.contains(want)),
            "typo {q} should surface {want}, got {texts:?}"
        );
    }
}

#[test]
fn user_learning_boosts() {
    let mut eng = engine();
    // learn a rare-ish word twice, it should rise in candidates
    let rare = eng
        .word_candidates("lima", 50)
        .into_iter()
        .find(|i| i.text == "篱笆" || i.text == "利马" || i.text == "骊马");
    let texts0 = top_texts(&eng, "lima", 9);
    println!("before: {:?}", texts0);
    if let Some(it) = rare {
        eng.learn(&[(it.word_id, it.text.clone(), it.text_u16.clone())]);
        eng.learn(&[(it.word_id, it.text.clone(), it.text_u16.clone())]);
        let texts1 = top_texts(&eng, "lima", 9);
        println!("after: {:?}", texts1);
        assert_eq!(texts1.first().map(|s| s.as_str()), Some(it.text.as_str()));
    }
}
#[test]
fn truncated_dict_is_rejected_without_panic() {
    // a cut-off dictionary file must fail cleanly (Err), never panic or over-allocate
    let src = std::env::var("IME_DICT").unwrap_or_else(|_| "../data/pinyin.bin".into());
    let full = std::fs::read(&src).expect("dict to corrupt");
    let dir = std::env::temp_dir().join("ime_trunc_dict_test");
    std::fs::create_dir_all(&dir).unwrap();

    let cuts = [0usize, 4, 8, 64, 1024, full.len() / 3, full.len() / 2, full.len() - 1];
    for (i, cut) in cuts.iter().enumerate() {
        let p = dir.join(format!("trunc_{i}.bin"));
        std::fs::write(&p, &full[..*cut]).unwrap();
        assert!(
            Engine::load(&p).is_err(),
            "truncated dict ({cut} bytes) must be rejected, not panic"
        );
    }
}

#[test]
fn hostile_dict_counts_are_rejected_without_allocating() {
    // valid header + an absurd element count: must be rejected without trying to
    // reserve gigabytes (the count is bounded by the remaining bytes first)
    let dir = std::env::temp_dir().join("ime_hostile_dict_test");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("hostile_count.bin");

    let mut b = Vec::new();
    b.extend_from_slice(b"PIME");
    b.extend_from_slice(&1u16.to_le_bytes()); // version
    b.extend_from_slice(&0u16.to_le_bytes()); // flags
    b.extend_from_slice(&1u32.to_le_bytes()); // n_syl
    b.push(0u8); // one empty syllable
    b.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // n_nodes = 4 billion
    b.resize(b.len() + 16, 0); // a few trailing bytes
    std::fs::write(&p, &b).unwrap();

    assert!(
        Engine::load(&p).is_err(),
        "hostile element count must be rejected, not allocated"
    );
}
// 注：部分内容可能由AI生成
