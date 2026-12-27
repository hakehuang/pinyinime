# 第三方组件与数据许可声明（THIRD PARTY NOTICES）

本项目自身代码与文档采用 **Apache License 2.0**（见根目录 `LICENSE`）。本节列出随仓库、构建产物或
发布包一起分发/使用的第三方组件与数据，及其来源与许可。**部分数据条款在分发给第三方前仍需逐条核对
原发布方**；凡标注「需核对」的，以其官方页面/仓库的当前条款为准。

> Apache-2.0 要求：分发时保留 NOTICE 与修改声明。本文件即 NOTICE；对本项目有修改的，请在各源文件
> 头部的版权/SPDX 说明里保留原始归属。

## 1. 代码 / 库

| 组件 | 来源 | 许可 | 本项目使用方式 |
|---|---|---|---|
| windows-sys 0.52 | https://github.com/microsoft/windows-rs | MIT / Apache-2.0 双许可 | 构建期依赖（Windows API 绑定），已 vendor 到 `source/vendor/`，不随发布包分发源码 |
| pypinyin | https://github.com/mozillazg/python-pinyin | MIT | 词库构建期（拼音标注），已打包在 `source/dictbuild/python_deps/`，不出现在运行时 exe |

## 2. 词表 / 语料数据

| 数据 | 文件 | 来源 | 许可 / 条款 | 处理与注意 |
|---|---|---|---|---|
| jieba 词频表 | `source/dictbuild/data/dict.txt` | https://github.com/fxsjy/jieba | MIT（jieba 项目） | **不入库**（`.gitignore`），构建时本地使用 |
| THUOCL 清华大学开放中文词库（11 个领域） | `THUOCL_*.txt` | http://thuocl.thunlp.org / https://github.com/thunlp/THUOCL | **需逐条核对官方条款** | 随仓库分发；发布前请核对并在此补充具体条款 |
| wordfreq 中文高频词表 | `wordfreq_中文高频词表.txt` | https://pypi.org/project/wordfreq/ | 词频数据部分源为 **CC BY-SA**（署名 + 相同方式共享）**需核对** | 随仓库分发；若属 CC BY-SA，需保留署名并按相同许可共享派生数据 |
| OpenSubtitles 字幕词频 zh_cn 50k | `OpenSubtitles_字幕词频_zh_cn_50k.txt` | https://github.com/hermitdave/FrequencyWords（OpenSubtitles 2018） | **条款模糊，需标注来源与限制** | 随仓库分发；发布前请确认是否允许再分发 |
| 1998 人民日报标注语料 | `corpus_*.txt`（`corpus_simple-199801.txt` / `corpus_199801_clear_utf8.txt`） | 北京大学计算语言学研究所等发布的公开标注语料 | 研究用途；**不得扩散** | **不入库、不随发布包分发**；仅本地构建 bigram 用（见 `source/dictbuild/data/语料说明.txt`） |
| 缺省词库的 bigram 段 | `dict/pinyin.bin` 的 bigram 数据 | 由上述人民日报语料统计派生 | 灰色地带 | **发布包若含 bigram 段，视为派生受限语料，应标注「仅供研究/自用」，或改用无 bigram / 纯开放语料版** |

## 3. 发布包（Release）合规要点

1. 发布包默认含 `dict/pinyin.bin`，其中 **bigram 段派生自人民日报语料**——公开再分发前建议：
   - 在发布说明里明示「bigram 段派生自 1998 人民日报标注语料，仅供研究/自用」；或
   - 发布包改用**无 bigram 版**词典（`build_dict.py` 不加载 `corpus_*.txt` 即可），人民日报版仅自用。
2. 若发布包/仓库继续包含 THUOCL / wordfreq / OpenSubtitles 词表，请在发布说明中保留本 NOTICE，并按
   各数据条款补足署名与相同方式共享要求。

## 4. 如何核对与更新

- 每次新增第三方数据时，在本表登记「来源 + 许可 + 处理方式」；
- 对「需核对」项，去官方页面确认后，把具体条款写回本表，去掉「需核对」标记。
