# 拼音IME —— 本地离线拼音输入法

一个为你自己定制的 Windows 拼音输入法。**完全离线运行，无任何网络请求，无网络延时**。

## 特性

- **快**：查询延迟 0.4~4ms（目标击键级 <10ms）；启动时一次性加载词典（约 200ms），此后查询纯内存遍历
- **准**：贝叶斯 MAP 整句解码（Viterbi）+ bigram 语言模型 + 用户词自学习（Dirichlet 伪计数融合）
- **单文件绿色程序**：全部依赖为 Windows 系统库，无需安装、无需管理员权限

## 安装运行

1. 把整个 `PinyinIME` 文件夹放到固定位置（如 `D:\PinyinIME\`）——exe 按相对路径加载 `dict\pinyin.bin`
2. 双击 `PinyinIME.exe`（托盘出现图标）
3. （可选）开机自启：`Win+R` 输入 `shell:startup`，把 exe 的快捷方式放进去

> **另一个版本：TSF 文本服务版**（正规 Windows 输入法，不用 `WH_KEYBOARD_LL` 全局钩子）。
> 在很多设备上比钩子版更"合规"——不会被安全软件当键盘记录器、能进 UWP/现代应用与
> 部分受限窗口。与钩子版独立共存、共用词库，详见 [`source/tsf/README.md`](source/tsf/README.md)；
> 构建后以管理员身份运行 `source/tsf/install.ps1` 注册，再在「设置 → 语言 → 中文 → 选项 → 添加键盘」里启用。
>
> **安装程序**：`source/installer` 可构建出**自包含**的 `PinyinIME-Setup.exe`（内嵌 TSF DLL + 词库 +
> 钩子后备程序）：安装到 `%LOCALAPPDATA%\Programs\PinyinIME`、注册 TSF 输入法、写入「添加或删除程序」条目，
> `--uninstall` 即卸载。构建/说明见 [`source/installer/README.md`](source/installer/README.md)。

## 使用方法

| 按键 | 功能 |
|---|---|
| 字母键 | 输入拼音（支持整句连打，如 `jintiantianqibucuo` → 今天天气不错） |
| `空格` | 上屏第一候选 |
| `1`~`9` | 选择对应候选 |
| `-` / `=` | 上一页 / 下一页 |
| `回车` | 上屏原始英文 |
| `Esc` | 取消本次输入 |
| `退格` | 删一个拼音字母 |
| `Ctrl+Alt+Shift` | 中/英切换（Ctrl+空格 也可以） |
| `,` `.` `;` `:` `？` `！` `‘’ “”` | 中文模式下输出全角标点 |

- 候选窗跟随插入光标位置显示（部分窗口不提供光标位置时，显示在鼠标附近）
- 撇号可强制切分音节：`xi'an` 直达"西安"
- 模糊音已内置：zh/z、ch/c、sh/s、n/l/r、f/h、an/ang、en/eng、in/ing；单字与多字词都支持，且声母+韵母可同时模糊（`zang`/`zan`/`zhan` 都能出"张"）
- 打错的拼音会自动纠正（漏字母 / 多字母 / 按错键 / 相邻字母颠倒，按键盘距离加权）：`nihso`→你好、`zhnag`→张、`beijign`→北京、`zhonggu`→中国。纠正项永远排在精确匹配之后（`IME_EDIT_BUDGET=0` 可关闭，`IME_EDIT_PENALTY` 调代价）

## 切换语言

引擎的语言能力由 `LanguagePack` trait 抽象（音节表 / 切分规则 / 模糊表）。托盘图标右键 →
**切换语言** 可在线切换：

| 语言 | 词库文件 | 说明 |
|---|---|---|
| 中文拼音 | `dict/pinyin.bin`（随包发布） | 默认语言 |
| 粤语拼音 (Jyutping) | `dict/jyutping.bin`（需自备） | 参考实现，词库不在发布包内 |

- 菜单里的可选语言来自扫描 `dict/*.bin` 中能被语言包解析的文件名：放一份 `dict/jyutping.bin`
  进去，菜单就会出现「粤语拼音 (Jyutping)」，点一下即热切换（无需改代码、无需重启）。
- 选择持久化在 exe 同目录的 `lang.txt`，下次启动沿用；找不到对应词库时自动回退到拼音。
- 每种语言有独立的用户模型文件：拼音用 `user.db`，其它语言用 `user.<lang>.db`
  （不同词库的词 id 互不兼容，必须分开）。

## 自学习

你每次上屏都在训练两套在线模型（数据存于 exe 同目录的 `user.db` 单文件二进制库，删除即重置）：

> `user.db` 用 **Windows DPAPI（`CryptProtectData`）加密**，密钥绑定**当前 Windows 用户**——文件被别的用户或别的机器读到也无法解密。因此"拷贝即迁移"只在**同一用户、同一台机器**上成立；换机/换用户后程序会忽略旧库并重新开始（旧文件会被改名为 `user.db.unreadable` 保留，不会被覆盖）。

1. **用户词频**：选过的词以伪计数并入语料先验，低频词快速上位；
2. **门控打分器**：MoE 式的"专家 + 门"——语料频率、bigram 上下文、用户历史、重复使用四个打分专家的加权由在线成对学习调整。**只有当你越过第一名手动选词时权重才更新**（RankNet 式偏好学习），平时候选顺序完全由贝叶斯 MAP 决定，越用越顺手但不会越用越怪。

## 跨机器迁移用户数据

`user.db` 绑定本机本用户，不能直接拷贝到别的机器。要换机器，用**导出/导入**（迁移文件自带**隐藏数字签名**）：

- 托盘右键 → **导出用户数据…**：把当前语言的用户模型写到 exe 同目录的 `user.migrate.db`
- 托盘右键 → **导入用户数据…**：校验签名 → 用本机 DPAPI 重新加密 → 重新加载引擎
- 命令行（与托盘等价）：
  - `PinyinIME --export-user [文件]`（默认 exe 同目录 `user.migrate.db`）
  - `PinyinIME --import-user [文件]`
  - 可选 `--lang <语言>`（默认 `pinyin`）用于非拼音的 `user.<lang>.db`

迁移文件是**单个文件**（不需要单独管理 `.sig`），结构固定为：

```
[magic "PUMG"][ver u16][flags u16][len u32][payload: user.db 明文][HMAC-SHA256 32B]
```

- 「隐藏的数字签名」= 文件**尾部**的 32 字节 HMAC，对 `头 || 载荷` 做 `HMAC-SHA256(内嵌密钥, …)`，
  导入时用常量时间比较校验；被篡改或损坏（包括截断、改长度、改魔数）都会被拒绝。
  （实现自持：`engine.rs` 里自带 SHA-256/HMAC，无外部加密库；见 `parse_migrate_file` / `export_user_db` / `import_user_db`。）
- 密钥是**内嵌在程序里**的对称常量：能防**意外损坏与随手篡改**，但可被逆向者提取，**不是**对定向伪造者的密码学保证——如实说明。
- 载荷是用户数据明文（词 id / 词频 / 门控权重），不含按键原文；需要保密的场景请在导入后删除迁移文件。
- CLI 导入时若输入法正在运行会拒绝并提示先退出（避免内存里的旧模型覆盖导入结果）；托盘内导入会自动重载模型。

## 工作原理（给未来的自己）

```
拼音键流 → 音节切分(硬边界+前缀树) → 词格(Lattice)
        → Viterbi MAP 解码 argmax P(词串)·P(键流|词串)
        → 候选窗 → SendInput 上屏
```

- 词典：34.8 万词（jieba 词频语料）+ 拼音（pypinyin）+ 模糊音变体，构建期压成约 34MB 紧凑二进制（音节前缀树 CSR 扁平化，含子树最大词频用于查询剪枝）
- bigram：从 1998 年人民日报分词语料（约 224 万词）统计（语料体积大，不随仓库分发，说明见 `source/dictbuild/data/语料说明.txt`）
- 打分：`P(w2|w1) = λ·c12/c1 + (1−λ)·P_eff(w2)`（λ 插值），用户数据以自适应伪计数并入 `P_eff`
- 预留升级接口：候选带分数输出，将来可插入小模型重排器（rerank top-K，不影响击键延迟）
- 语言包抽象（`LanguagePack` trait，`source/src/engine.rs`）：把「音节表 / 切分规则 / 模糊表」三个接口从引擎剥离，中文拼音是默认实现；`source/tests/language_pack_test.rs` 用**粤语 Jyutping** 作为第二个实现做集成测试（`nei5 hou2` → 你好、`hoeng1 gong2` → 香港），证明**算法层完全自持**——换语言只需换一个 trait 实现，词格与 Viterbi 解码一行不改

## 调试模式

按 **Ctrl+Alt+D** 或在托盘菜单勾选"调试模式"，打开调试窗格（同时写 `debug.log`）。

**隐私约定：只记事件类型 / 耗时 / 候选编号，不落原文键值。**

- 按键事件：只记事件类型（letter / digit / space / enter / esc / backspace / paging / symbol）与处理结果（吞掉/放行）、当前中英状态、buffer 长度、该次处理耗时；
- 查询：候选数量 + 耗时 + 每个候选的**编号与分数**（`#1:12.34`），不记拼音原文、不记候选文本；
- 选词：只记选中的**候选编号**与门控权重变化前后，不记词 id、不记词文本；
- **密码框一律不记**：焦点落在密码输入框（`ES_PASSWORD` / `EM_GETPASSWORDCHAR` / 类名含 password）时 `debug_log` 直接不输出，连事件、耗时、候选都不写。（浏览器/UWP 的密码框没有 `ES_PASSWORD` 标记，需 UI Automation 才能识别，当前未覆盖。）

调试数据全部本地，不联网；关闭调试模式即停止记录。`debug.log` 可随时删除。

## 已知限制

- 以键盘钩子方式实现，在管理员权限窗口输入需以管理员身份运行本程序
- 不支持声调键、双拼、大小写混输联想等高级功能
- 词库没有的生僻词请逐字选择，选过的词会自动进入用户词库

## 源码

`source/` 目录：Rust 工程（engine 引擎 + win 前端）；`source/dictbuild/` 是词库构建工具
（Windows 版 `build_dict.py`，见其 README）。重新构建词库：`python build_dict.py`（需 pypinyin，已打包在 `dictbuild/python_deps/`）。

签名相关：本项目用自签名证书做 Authenticode 签名（`signing/README.md`）；
**通用的自己动手签名流程**（OpenSSL 生成证书 → osslsigncode 签名 → 让本机信任）见
[`signing/authenticode-guide.md`](signing/authenticode-guide.md)。

图标：exe 的应用图标（资源 ID 1）由 `source/app.rc` + `source/build.rs` 把
`source/PinyinIME.ico` 嵌入；托盘图标在运行时优先读 exe 同目录的 `PinyinIME.ico`
（`_build.bat` 会自动复制，想换托盘图标直接替换该文件即可），读不到就回退系统默认。
图标源文件与生成脚本在 `source/icon/`（`make_icon.py`，需 pillow + numpy）。

> 注：部分内容可能由AI生成

## 许可

本项目采用 **Apache License 2.0**，完整条款见仓库根目录 [LICENSE](LICENSE)。

Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.

第三方数据（jieba 词表、THUOCL、wordfreq、OpenSubtitles 词频、人民日报标注语料、pypinyin）的版权与许可归各自发布方所有，不在本项目许可范围内。
