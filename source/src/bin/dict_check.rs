// dict_check.rs — load a pinyin.bin (or base+ext) and print suggestions (console bin).
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let t = std::time::Instant::now();
    let eng = match args.as_slice() {
        [base, ext] => {
            eprintln!("loading base={base} ext={ext}");
            ime_engine::Engine::load_with_ext(Path::new(base), Path::new(ext))
        }
        [single] => ime_engine::Engine::load(Path::new(single)),
        _ => {
            eprintln!("usage: dict_check <base.bin> [ext.bin]");
            std::process::exit(2);
        }
    };
    let eng = match eng {
        Ok(e) => e,
        Err(e) => {
            eprintln!("LOAD FAILED: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("loaded in {} ms", t.elapsed().as_millis());
    for q in ["nihao", "ceciyi", "celiangzi", "jintian"] {
        let items = eng.suggest(q, 10);
        let top: Vec<&str> = items.iter().take(5).map(|i| i.text.as_str()).collect();
        println!("{q:>12} -> {top:?}");
    }
}
