#!/usr/bin/env python3
# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
# Licensed under the Apache License, Version 2.0. See the LICENSE file.
"""Download the pure-Python dependencies needed by build_dict.py.

Fetches:
  - pypinyin (wheel)      -> extracted into ./python_deps/pypinyin
  - jieba dict.txt (word list) -> ./data/dict.txt

The big People's Daily 1998 corpus files are NOT auto-downloaded (large);
drop them into ./data/ manually if you want bigram support:
  - data/corpus_simple-199801.txt
  - data/corpus_199801_clear_utf8.txt
"""
import io
import os
import sys
import zipfile
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
DEPS = os.path.join(HERE, "python_deps")
DATA = os.path.join(HERE, "data")

UA = {"User-Agent": "dsh-dictbuild/1.0"}


def download(url, timeout=60):
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.read()


def pypinyin_wheel_url():
    # Try PyPI JSON API first; fall back to Tsinghua mirror HTML.
    try:
        import json
        d = json.loads(download("https://pypi.org/pypi/pypinyin/json", 30).decode("utf-8"))
        for f in d["urls"]:
            if f["filename"].endswith("py3-none-any.whl"):
                return f["url"], f["filename"]
    except Exception as e:
        print(f"pypi json failed ({e}), trying mirror", file=sys.stderr)
    html = download("https://pypi.tuna.tsinghua.edu.cn/simple/pypinyin/", 30).decode("utf-8")
    for tok in html.split('href="')[1:]:
        href = tok.split('"', 1)[0]
        if href.endswith("py3-none-any.whl"):
            name = href.rsplit("/", 1)[-1]
            base = href.rsplit("/", 1)[0]
            return f"https://pypi.tuna.tsinghua.edu.cn{base}/{name}", name
    raise RuntimeError("could not locate pypinyin wheel")


def main():
    os.makedirs(DEPS, exist_ok=True)
    os.makedirs(DATA, exist_ok=True)

    # 1. pypinyin
    if os.path.isdir(os.path.join(DEPS, "pypinyin")):
        print("pypinyin already present, skip")
    else:
        url, name = pypinyin_wheel_url()
        print(f"downloading {name}")
        buf = download(url)
        print(f"  {len(buf)} bytes, extracting")
        zf = zipfile.ZipFile(io.BytesIO(buf))
        members = [m for m in zf.namelist() if m.startswith("pypinyin/") or m.startswith("pypinyin-")]
        zf.extractall(DEPS, members=members)
        # wheel layout: pypinyin-0.56.0.dist-info/ + pypinyin/ (and maybe pypinyin-0.56.0.data/)
        print("  pypinyin extracted")

    # 2. jieba dict.txt (word/freq list)
    dst = os.path.join(DATA, "dict.txt")
    if os.path.exists(dst):
        print("data/dict.txt already present, skip")
    else:
        print("downloading jieba dict.txt")
        buf = download("https://raw.githubusercontent.com/fxsjy/jieba/master/jieba/dict.txt")
        with open(dst, "wb") as f:
            f.write(buf)
        print(f"  {len(buf)} bytes -> data/dict.txt")

    print("\nDone. Now run:  python build_dict.py")
    print("Output will be written to data/pinyin.new.bin (original dict untouched).")


if __name__ == "__main__":
    main()
