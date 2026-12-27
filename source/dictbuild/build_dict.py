#!/usr/bin/env python3
# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
# Licensed under the Apache License, Version 2.0. See the LICENSE file.
"""Build the offline pinyin dictionary binary for the Rust IME engine (Windows edition).

Same logic and binary format as the original Linux script, but:
  * runs on Windows with no hard-coded Linux paths;
  * reads its inputs from ./data/ next to this script;
  * does NOT need the `jieba` package (dict.txt is bundled in ./data/);
  * needs `pypinyin` (auto-located in ./python_deps/, or pip install pypinyin);
  * writes to ./data/pinyin.new.bin and NEVER overwrites the shipped
    dict/pinyin.bin.

Inputs (auto-located in ./data/):
  - dict.txt                         : jieba word/freq list -> unigram words
  - pypinyin (python_deps)           : word -> syllable sequence -> trie keys
  - corpus_simple-199801.txt         : segmented corpus -> bigram counts (optional)
  - corpus_199801_clear_utf8.txt     : second segmented corpus (optional)

If the corpus files are absent the dictionary is still built, but with no
bigram data (sentence-level prediction is weaker). Drop the two corpus files
into ./data/ and re-run to include bigrams.

Output: ./data/pinyin.new.bin  (see format below)

Binary format (little endian):
  u32 magic "PIME" | u16 ver=1 | u16 flags=0
  syllables: u32 n; n * (u8 len, bytes utf8)
  trie CSR (BFS node ids, root=0):
    u32 n_nodes
    u32[n] child_first ; u16[n] child_count
    u32[n] post_first  ; u16[n] post_count
    u32[n] max_freq            (max posting freq in subtree, for DFS pruning)
    u32 total_children ; u16[C] child_syl ; u32[C] child_node
    u32 total_posts ; P * (u32 word_off, u16 word_len_chars, u32 freq, u32 word_id, u8 flags)
  word pool: u32 nbytes, utf16-le bytes
  unigram: u32 W; u32[W] freq (by word_id)
  bigram: u32 n_prev; for each (ascending prev_id): u32 prev_id, u32 total, u32 npairs, npairs*(u32 next_id, u32 cnt)
"""
import os
import struct
import sys
from collections import defaultdict
from pathlib import Path

# --- Windows console: keep Chinese logs readable ---
if hasattr(sys.stdout, "reconfigure"):
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
DEPS = HERE / "python_deps"
if DEPS.is_dir():
    sys.path.insert(0, str(DEPS))

from pypinyin import lazy_pinyin            # noqa: E402
from pypinyin import pinyin as pinyin_fn    # noqa: E402
from pypinyin import Style                  # noqa: E402

OUT = DATA / "pinyin.new.bin"               # never overwrite the shipped dict/pinyin.bin


def discover_word_lists(data_dir: Path) -> list:
    """All *.txt in data_dir treated as word lists, except corpus/notes.

    Conventions:
      - corpus_*.txt                 -> bigram corpus (handled separately)
      - name contains 说明/readme/note -> skipped (documentation)
      - every other *.txt            -> word list (词 频率, space or tab)
    """
    out = []
    for p in sorted(data_dir.glob("*.txt")):
        n = p.name
        low = n.lower()
        if n.startswith("corpus_") or "说明" in n or "readme" in low or "note" in low:
            continue
        out.append(p)
    return out


def discover_corpora(data_dir: Path) -> list:
    return sorted(data_dir.glob("corpus_*.txt"))


def load_words_file(path: Path, words: dict) -> int:
    """Merge one word-list file into `words`. Returns how many words it added.

    Tolerant of space/tab separators, integer/float frequencies, and `#`
    comment lines; only pure-Han words of 1..MAX_WORD_LEN chars are kept.
    """
    n = 0
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split()
            if len(parts) < 2:
                continue
            w = parts[0]
            if not is_han(w) or not (1 <= len(w) <= MAX_WORD_LEN):
                continue
            try:
                freq = int(float(parts[1]))
            except ValueError:
                continue
            if freq <= 0:
                freq = 1
            if w in words:
                words[w] = max(words[w], freq)
            else:
                words[w] = freq
                n += 1
    return n

# fuzzy initial/final maps
FZ_INIT = {
    "zh": ["z"], "ch": ["c"], "sh": ["s"],
    "z": ["zh"], "c": ["ch"], "s": ["sh"],
    "n": ["l"], "l": ["n", "r"], "r": ["l"],
    "f": ["h"], "h": ["f"],
}
FZ_FINAL = {
    "an": ["ang"], "ang": ["an"],
    "en": ["eng"], "eng": ["en"],
    "in": ["ing"], "ing": ["in"],
}

FLAG_EXACT = 1
FLAG_FUZZY = 2

MAX_WORD_LEN = 8
MAX_VARIANTS = 8
FUZZY_MIN_FREQ = 5  # fuzzy variants only for reasonably common words


def is_han(s: str) -> bool:
    return all("\u4e00" <= c <= "\u9fff" or c == "〇" for c in s)


def split_syll(syl: str):
    """Split a syllable into (initial, final)."""
    for ini in ("zh", "ch", "sh", "z", "c", "s", "n", "l", "r", "f", "h",
                "b", "p", "m", "d", "t", "g", "k", "j", "q", "x", "y", "w"):
        if syl.startswith(ini):
            return ini, syl[len(ini):]
    return "", syl


def fuzzy_variants_of_syll(syl: str) -> list:
    """All fuzzy-transformed spellings of one syllable (excluding itself).

    Covers initial-only, final-only and combined initial+final variants, so
    e.g. "zhang" yields zang, zhan and zan.
    """
    head, rest = split_syll(syl)
    inits = [head] + FZ_INIT.get(head, [])
    finals = [rest]
    for fin, alts in FZ_FINAL.items():
        if rest.endswith(fin):
            base_part = rest[: -len(fin)]
            finals.extend(base_part + a for a in alts)
    out = set()
    for h in inits:
        for f in finals:
            out.add(h + f)
    out.discard(syl)
    return sorted(out)


def variants_of_seq(seq) -> list:
    """Fuzzy variants of a syllable sequence, capped at MAX_VARIANTS.

    Single-syllable changes come first (the most likely typo), then multi-
    syllable combinations, so the cap never starves the later syllables.
    """
    from itertools import combinations, product
    per_pos = [fuzzy_variants_of_syll(s) for s in seq]
    positions = [i for i, alts in enumerate(per_pos) if alts]
    if not positions:
        return []
    out = []
    seen = {tuple(seq)}
    for k in range(1, len(positions) + 1):
        for combo in combinations(positions, k):
            for alts in product(*(per_pos[i] for i in combo)):
                v = list(seq)
                for i, a in zip(combo, alts):
                    v[i] = a
                v = tuple(v)
                if v not in seen:
                    seen.add(v)
                    out.append(v)
                    if len(out) >= MAX_VARIANTS:
                        return out
    return out


class TrieNode:
    __slots__ = ("children", "posts")
    def __init__(self):
        self.children = {}  # syl_str -> TrieNode
        self.posts = []     # (freq, word_id, flags)


def main():
    # Optional args:  python build_dict.py [words_file] [output_file]
    # Without words_file, auto-merge every word-list *.txt under data/.
    if len(sys.argv) > 1:
        word_files = [Path(sys.argv[1])]
    else:
        word_files = discover_word_lists(DATA)
        if not word_files:
            sys.exit(f"no word-list *.txt found under {DATA} (run fetch_deps.py first)")
    out_file = Path(sys.argv[2]) if len(sys.argv) > 2 else OUT
    out_file.parent.mkdir(parents=True, exist_ok=True)
    print(f"word lists ({len(word_files)}):")
    for wf in word_files:
        print(f"  - {wf.name}")
    print(f"output: {out_file}")

    # ---------- 1. words & freq (merge all word lists) ----------
    words = {}  # word -> freq
    for wf in word_files:
        if not wf.exists():
            sys.exit(f"missing word list: {wf}")
        added = load_words_file(wf, words)
        print(f"  {wf.name}: +{added} words (total {len(words)})")
    print(f"words: {len(words)}")

    # ---------- 2. pinyin per word ----------
    word_ids = {}
    id_word = []
    id_freq = []
    id_sylls = []      # canonical tuple
    id_extra = []      # other exact readings (single chars), list of tuples

    def char_readings(c):
        r = pinyin_fn(c, style=Style.NORMAL, heteronym=True)
        return tuple(dict.fromkeys(x[0] for x in r if x and x[0]))

    n_multi = 0
    for w, freq in words.items():
        wid = len(id_word)
        word_ids[w] = wid
        id_word.append(w)
        id_freq.append(freq)
        if len(w) == 1:
            rs = char_readings(w)
            if not rs:
                id_sylls.append(None)
                id_extra.append([])
                continue
            id_sylls.append((rs[0],))          # NOTE: 1-tuple, not bare string!
            id_extra.append([(r,) for r in rs[1:]])
        else:
            py = lazy_pinyin(w, errors="skip")
            if len(py) != len(w) or any(not s for s in py):
                id_sylls.append(None)
                id_extra.append([])
                continue
            id_sylls.append(tuple(py))
            id_extra.append([])
            n_multi += 1
        if wid % 50000 == 0:
            print(f"  pinyin {wid}/{len(words)}")

    n_nopin = sum(1 for s in id_sylls if s is None)
    print(f"multi-char with phrase pinyin ok: {n_multi}, no-pinyin skipped: {n_nopin}")

    # ---------- 3. trie ----------
    root = TrieNode()
    n_posts = 0

    def insert(seq, freq, wid, flags):
        nonlocal n_posts
        node = root
        for s in seq:
            node = node.children.setdefault(s, TrieNode())
        node.posts.append((freq, wid, flags))
        n_posts += 1

    for wid, seq in enumerate(id_sylls):
        if seq is None:
            continue
        insert(seq, id_freq[wid], wid, FLAG_EXACT)
        for r in id_extra[wid]:
            insert(r, max(1, id_freq[wid] // 2), wid, FLAG_EXACT)
        if id_freq[wid] >= FUZZY_MIN_FREQ:
            for v in variants_of_seq(seq):
                insert(v, id_freq[wid], wid, FLAG_FUZZY)

    # syllable table = all node edge strings (BFS order later); collect set
    syl_set = sorted(root_children_all(root))
    syl_ids = {s: i for i, s in enumerate(syl_set)}
    print(f"syllables: {len(syl_set)}, postings before CSR: {n_posts}")

    # ---------- 4. CSR ----------
    nodes = []          # BFS list of (node, depth)
    node_index = {}     # id(node) -> index

    def bfs():
        from collections import deque
        dq = deque([root])
        while dq:
            node = dq.popleft()
            idx = len(nodes)
            node_index[id(node)] = idx
            nodes.append(node)
            for s in sorted(node.children.keys()):
                dq.append(node.children[s])

    bfs()
    n_nodes = len(nodes)
    print(f"nodes: {n_nodes}")

    child_first = [0] * n_nodes
    child_count = [0] * n_nodes
    post_first = [0] * n_nodes
    post_count = [0] * n_nodes
    max_freq = [0] * n_nodes

    total_children = 0
    total_posts = 0
    for i, node in enumerate(nodes):
        child_first[i] = total_children
        child_count[i] = len(node.children)
        total_children += len(node.children)
        posts = sorted(node.posts, key=lambda x: -x[0])
        post_first[i] = total_posts
        post_count[i] = len(posts)
        total_posts += len(posts)

    child_syl = [0] * total_children
    child_node = [0] * total_children
    for i, node in enumerate(nodes):
        j = child_first[i]
        for s in sorted(node.children.keys()):
            child_syl[j] = syl_ids[s]
            child_node[j] = node_index[id(node.children[s])]
            j += 1

    posts = [0] * total_posts
    for i, node in enumerate(nodes):
        j = post_first[i]
        for (freq, wid, flags) in sorted(node.posts, key=lambda x: -x[0]):
            posts[j] = (freq, wid, flags)
            j += 1

    # max_freq: post-order over BFS reversed
    for i in range(n_nodes - 1, -1, -1):
        node = nodes[i]
        m = max((p[0] for p in node.posts), default=0)
        j = child_first[i]
        for _ in range(child_count[i]):
            m = max(m, max_freq[child_node[j]])
            j += 1
        max_freq[i] = m

    # ---------- 5. word pool ----------
    pool = bytearray()
    word_off = [0] * len(id_word)
    word_len = [0] * len(id_word)
    for i, w in enumerate(id_word):
        b = w.encode("utf-16-le")
        word_off[i] = len(pool)
        word_len[i] = len(w)
        pool.extend(b)
    pool = bytes(pool)
    print(f"word pool bytes: {len(pool)}, total posts: {total_posts}")

    # ---------- 6. bigram (optional corpora) ----------
    uni_total = sum(max(f, 1) for f in id_freq)
    big = defaultdict(lambda: defaultdict(int))
    prev = None
    n_tokens = 0
    corpora = discover_corpora(DATA)
    print(f"corpora ({len(corpora)}): {[p.name for p in corpora]}")
    for corpus_path in corpora:
        with open(corpus_path, encoding="utf-8", errors="ignore") as f:
            for line in f:
                for tok in line.split():
                    n_tokens += 1
                    tok = tok.split("/", 1)[0]  # strip POS tag if present
                    wid = word_ids.get(tok)
                    if wid is None:
                        prev = None
                        continue
                    if prev is not None:
                        big[prev][wid] += 1
                    prev = wid
    print(f"corpus tokens: {n_tokens}, bigram prevs: {len(big)}")

    bi_prev_first = []
    kept_pairs = 0
    for p in sorted(big.keys()):
        pairs = [(nxt, c) for nxt, c in big[p].items() if c >= 2]
        if not pairs:
            continue
        pairs.sort(key=lambda x: -x[1])
        total = sum(c for _, c in big[p].items())
        bi_prev_first.append((p, total, pairs))
        kept_pairs += len(pairs)
    print(f"bigram pairs kept (cnt>=2): {kept_pairs}, prevs: {len(bi_prev_first)}")

    # ---------- 7. serialize ----------
    buf = bytearray()
    u32 = lambda v: buf.extend(struct.pack("<I", v))
    u16 = lambda v: buf.extend(struct.pack("<H", v))
    u8 = lambda v: buf.append(v)

    buf.extend(b"PIME")
    u16(1)   # version
    u16(0)   # flags

    u32(len(syl_set))
    for s in syl_set:
        b = s.encode("utf-8")
        u8(len(b))
        buf.extend(b)

    u32(n_nodes)
    for v in child_first: u32(v)
    for v in child_count: u16(v)
    for v in post_first: u32(v)
    for v in post_count: u16(v)
    for v in max_freq: u32(v)
    u32(total_children)
    for v in child_syl: u16(v)
    for v in child_node: u32(v)
    u32(total_posts)
    for (freq, wid, flags) in posts:
        u32(word_off[wid]); u16(word_len[wid]); u32(freq); u32(wid); u8(flags)

    # word pool
    u32(len(pool))
    buf.extend(pool)

    # unigram freq by word_id
    u32(len(id_freq))
    for v in id_freq: u32(v)

    # bigram
    u32(len(bi_prev_first))
    for (p, total, pairs) in bi_prev_first:
        u32(p); u32(total); u32(len(pairs))
        for (nxt, c) in pairs:
            u32(nxt); u32(c)

    out_file.write_bytes(buf)
    size_mb = len(buf) / 1e6
    print(f"wrote {out_file} ({size_mb:.1f} MB)")
    print(f"stats: words={len(id_word)} nodes={n_nodes} posts={total_posts} "
          f"syllables={len(syl_set)} bigram_prevs={len(bi_prev_first)} bigram_pairs={kept_pairs}")
    print(f"\nNOTE: wrote {out_file.name} — it does NOT overwrite dict/pinyin.bin.")
    print("To use as an extension dictionary, copy it to PinyinIME/data/pinyin.bin and restart.")


def root_children_all(root):
    out = set()
    stack = [root]
    while stack:
        n = stack.pop()
        for s, c in n.children.items():
            out.add(s)
            stack.append(c)
    return out


if __name__ == "__main__":
    main()
