// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// language_pack_test.rs — prove the engine is language-agnostic by plugging in a
// second romanization (Cantonese Jyutping) as an integration test. The whole
// dictionary / lattice / Viterbi / correction stack is reused unchanged; only
// the LanguagePack trait impl differs.

use ime_engine::{engine_from_words, Engine, LanguagePack, PinyinPack};

/// Cantonese Jyutping: input alphabet = a-z + tone digits 1-6; segmentation
/// drops the tone digits; fuzzy table = n/l and -n/-ng.
struct JyutpingPack;

impl LanguagePack for JyutpingPack {
    fn name(&self) -> &'static str {
        "cantonese-jyutping"
    }

    fn is_input_byte(&self, b: u8) -> bool {
        matches!(b, b'a'..=b'z' | b'1'..=b'6')
    }

    fn segment(&self, input: &str) -> (Vec<u8>, Vec<usize>) {
        let mut out = Vec::new();
        let mut bounds = Vec::new();
        for b in input.bytes() {
            match b {
                b'a'..=b'z' => out.push(b),
                b'1'..=b'6' => {} // tone digits are not part of the spelling
                b'\'' => {
                    if !out.is_empty() {
                        bounds.push(out.len());
                    }
                }
                _ => {}
            }
        }
        (out, bounds)
    }

    fn fuzzy_variants(&self, syllable: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(rest) = syllable.strip_prefix('n') {
            out.push(format!("l{rest}"));
        }
        if let Some(rest) = syllable.strip_prefix('l') {
            out.push(format!("n{rest}"));
        }
        if syllable.ends_with('n') {
            let base = &syllable[..syllable.len() - 1];
            out.push(format!("{base}ng"));
        } else if syllable.ends_with("ng") {
            let base = &syllable[..syllable.len() - 2];
            out.push(format!("{base}n"));
        }
        out
    }
}

fn best(eng: &Engine, input: &str) -> String {
    eng.decode_best(input)
        .map(|s| s.words.iter().map(|w| w.1.as_str()).collect())
        .unwrap_or_default()
}

#[test]
fn jyutping_segment_strips_tone_digits() {
    let pack = JyutpingPack;
    assert_eq!(pack.segment("nei5 hou2"), (b"neihou".to_vec(), vec![]));
    assert_eq!(pack.segment("hoeng1'gong2"), (b"hoenggong".to_vec(), vec![5]));
}

#[test]
fn jyutping_fuzzy_table_is_its_own() {
    let pack = JyutpingPack;
    assert!(pack.fuzzy_variants("nei").contains(&"lei".to_string()), "n->l");
    assert!(pack.fuzzy_variants("hoeng").contains(&"hoen".to_string()), "-ng -> -n");
}

#[test]
fn jyutping_engine_decodes_sentence() {
    let eng = engine_from_words(
        &[
            ("你", &["nei"], 100),
            ("好", &["hou"], 100),
            ("香港", &["hoeng", "gong"], 90),
        ],
        &[(0, 1, 1000)], // 你 -> 好 bigram
        Box::new(JyutpingPack),
    );
    assert_eq!(best(&eng, "nei5 hou2"), "你好");
    assert_eq!(best(&eng, "hoeng1 gong2"), "香港");
}

#[test]
fn pinyin_pack_is_the_shipped_default() {
    let p = PinyinPack;
    assert_eq!(p.name(), "mandarin-pinyin");
    let v = p.fuzzy_variants("zhang");
    assert!(v.contains(&"zang".to_string()), "{v:?}");
    assert!(v.contains(&"zhan".to_string()), "{v:?}");
    assert!(v.contains(&"zan".to_string()), "{v:?}");
    assert_eq!(p.segment("xi'an"), (b"xian".to_vec(), vec![2]));
}
// 注：部分内容可能由AI生成
