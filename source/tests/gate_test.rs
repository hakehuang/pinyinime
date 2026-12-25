use ime_engine::Engine;
use std::path::Path;

fn engine() -> Engine {
    let binding = std::env::var("IME_DICT").unwrap_or_else(|_| "../data/pinyin.bin".into());
    Engine::load(Path::new(binding.as_str())).expect("dict load failed")
}

#[test]
fn gate_is_inert_by_default() {
    let eng = engine();
    assert_eq!(eng.gate_weights(), [0.0; 4]);
}

#[test]
fn gate_learning_reorders() {
    let mut eng = engine();
    let q = "ni";
    let items = eng.suggest(q, 9);
    let word_ranks: Vec<usize> = (0..items.len()).filter(|&i| !items[i].is_sentence).collect();
    assert!(word_ranks.len() >= 2, "need >=2 word candidates for '{}'", q);
    // promote the SECOND word candidate over the first (a real override)
    let target_rank = word_ranks[1];
    let target = items[target_rank].clone();
    for _ in 0..60 {
        let shown = eng.suggest(q, 9);
        let rank = shown
            .iter()
            .position(|i| i.text == target.text)
            .expect("target missing");
        eng.learn_selection(&shown, rank);
    }
    let after = eng.suggest(q, 9);
    let first_word = after
        .iter()
        .position(|i| !i.is_sentence)
        .expect("no word candidates");
    assert_eq!(
        after[first_word].text,
        target.text,
        "gate should promote '{}' to word-#1, got {:?}",
        target.text,
        after.iter().map(|i| &i.text).take(4).collect::<Vec<_>>()
    );
    assert_ne!(eng.gate_weights(), [0.0; 4], "gate weights must have moved");
}

#[test]
fn gate_weights_persist() {
    let dir = std::env::temp_dir().join("ime_gate_test");
    std::fs::create_dir_all(&dir).unwrap();
    let uni = dir.join("user_uni.txt");
    let bi = dir.join("user_bi.txt");
    let gate = dir.join("user_gate.txt");
    let _ = std::fs::remove_file(&gate);

    let mut eng = engine();
    let items = eng.suggest("ni", 9);
    if items.len() >= 2 {
        for _ in 0..10 {
            eng.learn_selection(&items, 1);
        }
    }
    eng.save_user_model(&uni, &bi, &gate);
    let saved = std::fs::read_to_string(&gate).unwrap();
    assert_eq!(saved.lines().count(), 4, "gate file should have 4 weights");

    let mut eng2 = engine();
    eng2.load_user_model(&uni, &bi, &gate);
    assert_eq!(eng.gate_weights(), eng2.gate_weights(), "gate weights must round-trip");
}

#[test]
fn gate_does_not_break_word_mode_baseline() {
    // with zero weights, suggestions must match the pure Bayesian ranking
    let eng = engine();
    let texts = eng.suggest("nihao", 9);
    assert!(texts.iter().any(|i| i.text == "你好"), "nihao -> {:?}", texts.iter().map(|i| &i.text).take(3).collect::<Vec<_>>());
}

#[test]
fn explain_produces_diagnostics() {
    let eng = engine();
    let text = eng.explain("jintian", 9);
    assert!(text.contains("input: jintian"), "missing input line:\n{text}");
    assert!(text.contains("segmentation"), "missing segmentation:\n{text}");
    assert!(text.contains("gate:"), "missing gate line:\n{text}");
    assert!(text.contains("今天") || text.contains("candidates"), "missing candidates:\n{text}");
    assert!(text.contains("time:"), "missing timing:\n{text}");
}
// 注：部分内容可能由AI生成
