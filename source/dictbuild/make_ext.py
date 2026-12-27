#!/usr/bin/env python3
# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
# Licensed under the Apache License, Version 2.0. See the LICENSE file.
"""Build a small extension word list: words from the extra lists that are NOT
already in the base jieba dict. Output: data/ext_words.txt"""
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
sys.path.insert(0, str(HERE / "python_deps"))

MAX_WORD_LEN = 8


def is_han(s: str) -> bool:
    return all("\u4e00" <= c <= "\u9fff" or c == "〇" for c in s)


def load(path: Path, words: dict):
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


def main():
    base = {}
    load(DATA / "dict.txt", base)

    extra = {}
    for p in sorted(DATA.glob("*.txt")):
        n = p.name
        if p.name == "dict.txt":
            continue
        if n.startswith("corpus_") or "说明" in n or "readme" in n.lower() or "note" in n.lower():
            continue
        load(p, extra)

    diff = {w: f for w, f in extra.items() if w not in base}
    out = DATA / "ext_words.txt"
    with open(out, "w", encoding="utf-8") as f:
        for w, freq in sorted(diff.items(), key=lambda kv: -kv[1]):
            f.write(f"{w} {freq}\n")

    print(f"base: {len(base)}  extra: {len(extra)}  diff(ext-only): {len(diff)}")
    print(f"wrote {out}")


if __name__ == "__main__":
    main()
