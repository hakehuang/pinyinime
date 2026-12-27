# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
# Licensed under the Apache License, Version 2.0. See the LICENSE file.

"""Build the sentence-accuracy eval set from the 1998 People's Daily corpus.

Reads source/dictbuild/data/corpus_199801_clear_utf8.txt (word/POS per token),
keeps Han-only words, joins them into a sentence, converts to tone-less pinyin
with pypinyin, and emits <pinyin>TAB<hanzi> lines. Skips sentences where any
character has no pinyin (so pinyin and hanzi stay 1:1).

Usage: python docs/eval/make_eval.py [N=100] [seed=42]
Note: the corpus is NOT in the repo (gitignored); obtain it first if missing.
"""
import os
import random
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", ".."))
CORPUS = os.path.join(ROOT, "source", "dictbuild", "data", "corpus_199801_clear_utf8.txt")
PYDEPS = os.path.join(ROOT, "source", "dictbuild", "python_deps")
sys.path.insert(0, PYDEPS)
from pypinyin import lazy_pinyin  # noqa: E402

OUT = os.path.join(HERE, "eval_set.tsv")


def is_han(s: str) -> bool:
    return all("\u4e00" <= c <= "\u9fff" for c in s)


def to_pinyin(text: str):
    out = []
    for ch in text:
        p = lazy_pinyin(ch)
        if not p or not p[0] or not all("a" <= c <= "z" for c in p[0]):
            return None
        out.append(p[0])
    return "".join(out)


def main() -> None:
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 100
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 42
    sentences = []
    with open(CORPUS, encoding="utf-8") as f:
        for line in f:
            words = []
            for tok in line.split():
                w = tok.rsplit("/", 1)[0] if "/" in tok else tok
                if w and is_han(w):
                    words.append(w)
            if not words:
                continue
            text = "".join(words)
            if 6 <= len(text) <= 24:
                sentences.append(text)
    random.seed(seed)
    random.shuffle(sentences)
    sentences = sentences[:n]

    kept = 0
    with open(OUT, "w", encoding="utf-8") as f:
        for text in sentences:
            py = to_pinyin(text)
            if py:
                f.write(f"{py}\t{text}\n")
                kept += 1
    print(f"wrote {OUT}: {kept} sentences (requested {n})")


if __name__ == "__main__":
    main()
