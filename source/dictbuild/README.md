# 词库构建（Windows）

本目录用于在 Windows 上重新生成拼音词库，**不会覆盖**已发布的 `dict/pinyin.bin`。

## 目录结构

```
dictbuild/
├── build_dict.py          # 构建脚本（已改为 Windows 版，路径相对化）
├── fetch_deps.py          # 下载纯 Python 依赖 + jieba 词表
├── data/
│   ├── dict.txt           # 词表（jieba 格式：词 频率 [词性]），34.8 万词
│   ├── corpus_simple-199801.txt        # 可选：1998 人民日报分词语料（bigram）
│   ├── corpus_199801_clear_utf8.txt    # 可选：第二份语料（bigram）
│   └── pinyin.new.bin     # 构建产物（新词库，不与 dict/pinyin.bin 冲突）
└── python_deps/
    └── pypinyin/          # pypinyin 纯 Python 包（fetch_deps.py 自动下载）
```

## 一次性准备

```powershell
python fetch_deps.py
```

它会下载并解包 `pypinyin`（到 `python_deps/`），并下载 jieba 词表到 `data/dict.txt`。
已执行过则无需重复。

## 构建新词库

```powershell
python build_dict.py
```

产物：`data/pinyin.new.bin`（约 26–29 MB）。

## 添加你自己的词（两种用法）

### 用法一：生成"扩展词库"（推荐，自动合并，不碰原词库）

把你要加的词写进 `data/custom_words.txt`（每行 `词 频率`，去掉行首 `#`），例如：

```
薅羊毛 5000
我的自定义词组 3000
```

然后：

```powershell
python build_dict.py data/custom_words.txt data/pinyin.ext.bin
```

再把 `data/pinyin.ext.bin` 复制为 `PinyinIME\data\pinyin.bin` 并重启程序，扩展词会自动合并到缺省词库之上。

限制：纯汉字（或 `〇`）、长度 1~8 字。拼音由 pypinyin 自动标注，多音字取最常见读音。

### 用法二：全量重建（替换缺省词库，谨慎）

编辑 `data/dict.txt`（34.8 万词的全量表）后 `python build_dict.py`，再把 `pinyin.new.bin`
手动替换 `dict/pinyin.bin`（先备份）。一般只在需要大改主词库时才用。

## 关于 bigram（整句联想）

原发布词库带 bigram（来自 1998 人民日报语料，约 3 MB）。那两份语料在本机/现有沙盒里
没找到，所以当前 `fetch_deps.py` 不会自动下载它们。没有语料也能构建，只是**没有 bigram**，
整句解码质量会弱一些（单字/词输入不受影响）。

如果你有这两份语料，放到 `data/` 下（文件名见上），重新构建即可自动带上 bigram：

- `data/corpus_simple-199801.txt`（空格分词，可带 `词/POS` 标签）
- `data/corpus_199801_clear_utf8.txt`

## 应用新词库（扩展词库，自动合并）

构建产物是 `data/pinyin.new.bin`，**不会动** `PinyinIME/dict/pinyin.bin`。

程序现在会**同时加载两个词库**：

- `PinyinIME\dict\pinyin.bin` —— 缺省词库，总是加载；
- `PinyinIME\data\pinyin.bin` —— 可扩展词库，先检查、存在才加载，并自动合并到缺省词库之上。

想启用扩展词库时：

1. 把 `dictbuild\data\pinyin.new.bin` 复制为 `PinyinIME\data\pinyin.bin`；
2. 重启 PinyinIME（`dict/` 里的原词库保持不变）。

不想用扩展词库时，删掉 `PinyinIME\data\pinyin.bin` 即可，程序自动回退为只加载缺省词库。

## 验证

```powershell
# 用引擎实际加载（单库，或 基础库+扩展库 合并）并跑几条查询
cargo build --release --bin dict_check --manifest-path ..\Cargo.toml
..\target\release\dict_check.exe <base.bin> [ext.bin]
```
