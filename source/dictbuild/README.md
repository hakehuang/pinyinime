# 词库构建（Windows）

本目录用于在 Windows 上重新生成拼音词库，**不会覆盖**已发布的 `dict/pinyin.bin`。

## 目录结构

```
dictbuild/
├── build_dict.py          # 构建脚本（Windows 版，自动发现 data/*.txt）
├── fetch_deps.py          # 下载 pypinyin + jieba 词表
├── data/                  # 词表与语料，构建时自动扫描
│   ├── *.txt              # 词表（自动合并；见下方约定）
│   ├── corpus_*.txt       # 分词语料（bigram 用，自动识别）
│   └── pinyin.new.bin     # 构建产物（不与 dict/pinyin.bin 冲突）
└── python_deps/
    └── pypinyin/          # pypinyin 纯 Python 包（fetch_deps.py 自动下载）
```

## data/ 里的 .txt 自动识别约定

构建时脚本会扫描 `data/` 下的所有 `.txt`，按文件名自动分类：

| 文件名模式 | 作用 |
|---|---|
| `corpus_*.txt` | 分词语料 → bigram（整句联想） |
| 名字含 `说明` / `readme` / `note` | 跳过（说明文档） |
| 其它 `*.txt` | 词表 → 合并进词典 |

词表文件格式很宽松：每行 `词 频率`（空格或 Tab 分隔均可，频率支持整数/小数，`#` 开头是注释）。
只保留纯汉字（含 `〇`）、长度 1~8 的词。同名重复词取最高频率。

> 语料（`corpus_*.txt`，1998 人民日报标注语料，约 16 MB）体积大且属第三方数据，
> **不纳入版本库**（`.gitignore` 已忽略）。来源、格式与用途详见
> `data/语料说明.txt`；需要整句联想时自行把 `corpus_*.txt` 放回本目录即可。
> 缺少语料时词库仍可构建，只是没有 bigram 数据、整句解码质量下降。

## 一次性准备

```powershell
python fetch_deps.py
```

下载 `pypinyin`（到 `python_deps/`）和 jieba 词表 `data/dict.txt`。已执行过则无需重复。

## 构建

```powershell
python build_dict.py
```

自动合并 `data/` 下所有词表 + 语料，输出 `data/pinyin.new.bin`。

也可指定单个词表 + 输出路径：

```powershell
python build_dict.py data/custom_words.txt data/pinyin.ext.bin
```

## 添加你自己的词

往 `data/` 里丢一个 `.txt`（或直接编辑 `custom_words.txt`），每行 `词 频率`，例如：

```
薅羊毛 5000
我的自定义词组 3000
```

重新 `python build_dict.py` 即自动包含。拼音由 pypinyin 自动标注。

## 应用新词库（扩展词库，自动合并）

程序会**同时加载两个词库**：

- `PinyinIME\dict\pinyin.bin` —— 缺省词库，总是加载；
- `PinyinIME\data\pinyin.bin` —— 可扩展词库，先检查、存在才加载，并自动合并到缺省词库之上。

想启用新词库时：

1. 把 `dictbuild\data\pinyin.new.bin` 复制为 `PinyinIME\data\pinyin.bin`；
2. 重启 PinyinIME（`dict/` 里的原词库保持不变）。

不想用扩展词库时，删掉 `PinyinIME\data\pinyin.bin` 即可，自动回退为只加载缺省词库。

## 验证

```powershell
cargo build --release --bin dict_check --manifest-path ..\Cargo.toml
..\target\release\dict_check.exe <base.bin> [ext.bin] [查询词...]
```

## 许可

本项目采用 **Apache License 2.0**（见仓库根目录 `LICENSE`）。
Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
