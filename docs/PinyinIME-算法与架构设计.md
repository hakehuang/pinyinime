# PinyinIME：一个完全离线、单文件的 Windows 拼音输入法 —— 算法与架构设计

> 作者：Hake Huang <hakehuang@gmail.com>（zephyrrtos.cn working group）
> 许可：Apache License 2.0（见仓库根目录 `LICENSE`）
> 代码：`source/`（Rust）；词库构建：`source/dictbuild/`

## 摘要

本文描述 PinyinIME 的算法与系统架构：一个**零网络、零运行时依赖**的 Windows 拼音输入法
（**主程序单文件绿色运行，词库外置、可选**）。核心链路为「拼音键流 → 音节前缀树（CSR 压缩）→ 词格（word
lattice）→ 贝叶斯 MAP 整句解码（Viterbi + 束剪枝）」；语言模型采用 **λ 插值 bigram**
（替代硬 backoff）与**自适应伪计数的用户模型融合**；拼音纠错采用**有界编辑距离 +
QWERTY 键盘邻接代价**在词库前缀树内直接搜索；个性化采用**在线成对偏好学习（RankNet
式）的门控专家**。系统还针对隐私与安全做了专门设计：本地 DPAPI 加密用户词典、调试日志
脱敏与密码框不落盘、以及对不可信词库/用户库文件的解析加固。最后，本文将其与 Rime、
libpinyin/sunpinyin、主流商业输入法及纯净向小众输入法逐类对照，并给出可复现的评测
指标与定位结论。

---

## 1. 引言

拼音输入法（pinyin IME）把用户的**字母键流**转换为**汉字**。现代拼音输入法的核心
是一个统计自然语言处理问题：给定拼音串 $x$，求使后验最大的汉字串

$$
\hat w = \arg\max_{w} P(w \mid x) = \arg\max_w P(w)\,P(x \mid w).
$$

对确定性的拼音转写，$P(x \mid w)$ 可视为硬匹配（或带编辑距离的软匹配），于是问题退化为
语言模型下的**加权最短路径 / MAP 解码**问题，这正是 PinyinIME 与 libpinyin/sunpinyin
共用的数学底座。

PinyinIME 的设计目标与主流产品相反：

| 目标 | 主流商业 IME | Rime | **PinyinIME** |
|---|---|---|---|
| 网络依赖 | 云词库/云联想，断网退化 | 零 | **零** |
| 部署 | 安装包（几百 MB） | 需安装 + YAML 配置 | **单 exe 绿色运行** |
| 算法可控性 | 闭源黑箱 | 引擎开源但配置门槛高 | **完全自持，可改代码（LanguagePack 可换语言）** |
| 隐私 | 按键上云 + 行为统计 | 本地 | **本地 + DPAPI + 日志脱敏** |

---

## 2. 系统架构

整体管线（一次击键）：

```
键盘钩子(WH_KEYBOARD_LL)
   → 状态机（中/英、缓冲、分页、引号）
   → 音节切分 + 词格构造（前缀树）
   → Viterbi MAP 整句解码 + 词级候选（含模糊音/纠错）
   → 候选窗（置顶、可拖动、跟随光标）
   → SendInput(KEYEVENTF_UNICODE) 上屏
   → 在线学习（用户词频 + 门控专家）
```

模块划分（`source/src/`）：

- `engine.rs`：纯逻辑、平台无关的引擎（词典、语言模型、解码、纠错、用户模型）。同时
  编译为库 `ime_engine`，供 CLI/测试复用；
- `win.rs`：Windows 前端（键盘钩子、候选窗、托盘、IME 状态控制、日志）；
- `dictbuild/`：Windows 版词库构建工具（Python + pypinyin）；
- `signing/`：Authenticode 自签名与通用签名指南。

![PinyinIME 架构图](architecture.png)

### 2.1 前端与系统的耦合方式（关键取舍）

PinyinIME 不是传统意义上的 TSF（Text Services Framework）输入法，而是：

- **全局低级键盘钩子** `WH_KEYBOARD_LL` 拦截击键；
- 通过 **`SendInput` 的 `KEYEVENTF_UNICODE`** 合成 Unicode 字符上屏；
- 用 **IMM32**（`ImmSetOpenStatus`/`ImmSetConversionStatus`）把前台其它输入法压到英文态，
  避免双输入法同时响应同一组按键。

这样做的代价与收益：收益是**跨应用一致、实现简单、完全可控、单文件**；代价是无法完全
融入系统输入法框架（无系统级候选位置协商、对 UAC 高完整性窗口与纯 TSF 输入法的控制有
边界）。§8 讨论这些边界。

---

## 3. 词典与索引

### 3.1 词典构成

词库是**构建期离线生成**的单一二进制文件：

- 词表来源：jieba 词频表（348,436 词）作为缺省词库；THUOCL / wordfreq /
  OpenSubtitles 等作为可扩展词库（134,153 词，diff 后合并）；
- 拼音标注：pypinyin；
- bigram：1998 年《人民日报》标注语料（约 224 万词元）统计相邻词对。

### 3.2 索引结构：音节前缀树的 CSR 压缩

词条按「音节序列」组织成前缀树（trie），再扁平化为 CSR（Compressed Sparse Row）：

```
magic "PIME" | 音节表 | 节点 CSR(child_first/count, post_first/count, max_freq)
            | 边表(child_syl, child_node) | 候选记录(postings) | 词池(UTF-16)
            | 一元词频 | bigram(prev_id, total, first, pairs)
```

- 每个节点存**子树最大词频** `max_freq`，查询时做 DFS 剪枝（子树上界不足则跳过）；
- 每个节点同时挂「精确候选」与「模糊候选」两类 posting，评分时分别惩罚；
- 模糊音（zh/z、ch/c、sh/s、n/l/r、f/h、an/ang、en/eng、in/ing 及其**声韵组合**）在
  **构建期展开**为额外 posting 并打 `FLAG_FUZZY`，查询期只做精确音节匹配——把模糊匹配的
  代价从在线搬到离线。

### 3.3 双词库分层加载

- `dict/pinyin.bin`：缺省词库，启动时**同步**加载；
- `data/pinyin.bin`：可扩展词库，若存在则**后台线程**加载并热合并（扩展词 id 接在基础
  id 之后，用户模型按位置兼容）。

---

## 4. 语言模型与解码

### 4.1 词格 + Viterbi MAP

对输入串的每个起止位置枚举词典词弧，构造**词格**；用按 `(位置, 末词)` 建键的 Viterbi
求最高后验路径。为控制长句状态爆炸，引入**束剪枝**：每个位置只展开分数最高的
$B$（默认 32）个状态，被剪掉的状态不会产生后继，因此不会悬空回溯指针。

### 4.2 bigram：λ 插值替代硬 backoff

二元语言模型采用 Jelinek–Mercer 线性插值（libpinyin 同款思路，一个参数）：

$$
P(w_2 \mid w_1) =
\begin{cases}
\lambda\,\dfrac{c_{12}}{c_1} + (1-\lambda)\,P_{\text{uni}}(w_2), & c_1 > 0,\\[2mm]
P_{\text{uni}}(w_2), & c_1 = 0,
\end{cases}
$$

默认 $\lambda=0.7$，可用环境变量 `IME_LAMBDA` 做 A/B。相比硬 backoff（未见词对直接回退
一元），插值让「低频/未见词对」得到平滑的负偏置，且门控专家能拿到连续的上下文信号。

### 4.3 用户模型融合：自适应伪计数（CICHistory 式）

用户数据以**伪计数**并入语料先验，权重 $K(t)$ 随用户历史总量 $t$ 饱和上升（而非从第一天
起就固定一个 K）：

$$
c_{\text{eff}}(w) = \text{freq}(w) + K_{\text{uni}}(t)\cdot u(w),
\qquad
K(t) = K_{\text{base}} + (K_{\text{max}}-K_{\text{base}})\cdot\frac{t}{t+t_{1/2}}.
$$

bigram 同理用 $K_{\text{bi}}(t)$ 融合用户 bigram。这样冷启动阶段用户模型权重低、不
污染排序，历史越多越可信。

### 4.4 门控专家（MoE）+ 在线成对学习

词级候选最终分数为：

$$
\text{score}(w) = \text{base}(w) + \sum_{i} g_i\, x_i(w)
$$

四个专家：$x_0$ 上下文（bigram 增益）、$x_1$ 长度（更具体的词）、$x_2$ 用户历史
（对数强度）、$x_3$ 重复使用。门控权重 $g$ 初始为 0（默认即纯贝叶斯排序），仅当用户
**越过第一名手动选词**时做一步 RankNet 式成对梯度更新（`learn_selection`），保证
「越用越顺手但不会越用越怪」。

---

## 5. 错误输入纠正

与模糊音（音位混淆）不同，纠正处理**字母层面**的打错（漏/多/错/相邻颠倒）。实现是
**有界编辑距离的词典前缀树遍历**，而不是「生成所有编辑变体再重跑解码」：

- 每个音节边允许一次插入/删除/替换/**相邻换位**（Damerau），
- 替换代价按 **QWERTY 键位距离**加权（相邻键 0.5、次近 0.8、其他 1.0），
- 搜索用**最佳优先（Dijkstra 式，按累计编辑代价的最小堆）** + `(节点,位置)` 去重，
- 纠正候选打**基础惩罚 + 单位编辑代价惩罚**，保证精确匹配永远排在纠正项之前，
- 仅当精确候选不足且输入为词长时才启用纠错 pass。

效果（`dict_check` 实测）：`nihso→你好`、`zhnag→张`、`beijign→北京`、`zhonggu→中国`、
`womne→我们`。

---

## 6. 用户词典与持久化

- 单文件 `user.db`：快照 + 增量日志（WAL 风格），增量过大时压缩为全新快照；
- 落盘用 **Windows DPAPI**（`CryptProtectData`，current-user 作用域）整体加密，文件头
  `PUDE`，密钥绑定当前用户；旧明文 `PUDB` 兼容读入、下次保存自动升级；
- 主/备份都读不出时把主文件改名 `user.db.unreadable` 保留，避免覆盖丢数据；
- 写入用「同目录临时文件 + fsync + rename」的原子替换，崩溃回滚到 `.bak`。

---

## 7. 前端细节与安全

- **候选窗**：无边框置顶（`HWND_TOPMOST`），周期重申置顶以压过其它 topmost 弹窗；跟随
  光标（`GetGUIThreadInfo` 取 caret），工作区夹紧（不被任务栏遮挡），任务栏搜索框场景
  停靠到工作区左上角；支持左键拖动；
- **托盘与中英切换**：`Ctrl+Alt+Shift`（或 `Ctrl+Space`）；切换时强制前台输入法英文；
- **调试日志隐私**：只记事件类型/耗时/候选编号，不落原文键值；密码框（`ES_PASSWORD` /
  `EM_GETPASSWORDCHAR` / 类名含 password）直接不记录；
- **解析加固**：词库/用户库解析器全量边界检查 + 计数上限 + 交叉引用校验，恶意/损坏文件
  返回错误而非 panic（`Cur` 带检查读法，`validate_dict` 校验下标），杜绝巨型分配；
- **代码签名**：Authenticode（自签名 + osslsigncode），另附通用签名指南。

---

## 8. 技术关注点与已知边界（诚实清单）

1. **不是真正的 TSF 输入法**：钩子 + Unicode 上屏对 `WH_KEYBOARD_LL` 的依赖意味着——
   无法在 UAC 高完整性（管理员）窗口输入（需同样以管理员运行）；对纯 TSF 输入法的强制
   英文依赖 IMM32，个别只暴露 TSF 的输入法可能压不住。
2. **密码框识别是启发式**：浏览器/UWP 的密码框没有 `ES_PASSWORD`，需 UI Automation 才能
   识别（未引入，因为要 COM 接口）。
3. **整句质量上限**：bigram 来自约 224 万词元的 1998 语料，规模远小于商业云端 N-gram +
   神经网络重排；遇到语料未见搭配时靠插值回退一元。
4. **在线学习是线性门控**，不是端到端重排器；保留「插入小模型重排 top-K」的扩展接口。
5. **分发**：自签名证书在他人机器仍会「未知发布者」，公开可信需要 CA（见仓库
   `signing/authenticode-guide.md`）。

---

## 9. 评测指标（本机实测）

环境：Windows 11 x64，Rust release（`opt-level=3, lto, codegen-units=1`），Intel 桌面机；
词库为「缺省 348,436 词 + 扩展 134,153 词」双库合并。

| 指标 | 数值 | 测量方式 |
|---|---|---|
| 缺省词库规模 | 348,436 词 / 469 音节 / 769,396 节点 / 826,871 posting | `build_dict.py` 统计 |
| 扩展词库规模 | 134,153 词 / 458 音节 / 956,214 节点 / 520,093 posting | `build_dict.py` 统计 |
| bigram | 33,894 prev、334,895 pair（cnt≥2） | `build_dict.py` 统计 |
| 词库二进制 | 缺省 ≈34 MiB，扩展 ≈29 MiB | 文件大小 |
| 冷启动加载 | 缺省 ≈50 ms；双库合并 ≈340 ms（扩展后台线程） | `dict_check`（release） |
| 词级查询延迟 | 常规 <5 ms；含纠错路径最坏 ≈12 ms（断言 <25 ms） | `cargo test --release query_speed` |
| 整句解码 | `jintiantianqibucuo` ≈1–1.5 ms | `dict_check`/测试计时 |
| 可执行文件 | ≈0.4 MiB（静态链接，零运行时依赖） | `PinyinIME.exe` |
| 发布包 | ≈11.4 MiB（zip 内：exe 0.42 MiB + 图标 0.01 MiB + 缺省词库 34.17 MiB；CSR 压缩后 11.4 MiB） | v1.0.0 release 文件清单 |
| 网络请求数 | **0**（可复现：`Cargo.lock` 仅 windows-sys 系；源码 grep `WSAStartup/connect/WinHttp/InternetOpen/std::net` 均 0 命中） | grep + Cargo.lock |
| 内存（估算） | 双库驻留 ≈50–60 MiB | CSR+ln_eff+posting+bigram 累加 |

### 9.1 质量样例

- 整句：`jintiantianqibucuo→今天天气不错`、`womingtianqubeijing→我明天去北京`、
  `nihaoshijie→你好世界`、`zhongguorenmin→中国人民`；
- 模糊音：`zang→长/占/张/站/葬`、`zan→咱/长/占/张/站`、`zen→怎/正/真/镇/争`、
  `nin→您/另/令/林`、`liang→两/年/量/亮/粮`；
- 纠错：`nihso→你好`、`zhnag→张`、`beijign→北京`、`zhonggu→中国`、`womne→我们`。

### 9.2 整句准确率基准（top-1 / top-3）

方法：从 1998《人民日报》标注语料按固定随机种子（42）抽取 100 句（6–24 字、纯汉字、标点
剥离），用 pypinyin 转为无调拼音，输入 `bench_acc`（`decode_kbest(pinyin, 3)`）与原文比较
「整句精确命中率」与「字符级 LCS 准确率」。脚本见 `docs/eval/`。

| 词库 | 整句 top-1 | 整句 top-3 | 字符准确率（top-1, LCS） |
|---|---|---|---|
| 缺省词库（348,436 词） | 50.0% | 57.0% | 88.2% |
| 缺省 + 扩展（482,589 词） | 51.0% | 59.0% | 87.6% |

> 说明：评测句与 bigram 训练语料**同源**，故该数字是**域内上界**；跨域（口语/网络语）会
> 低于此值。字符准确率（LCS）比整句精确命中更宽容，也更接近「逐字可用性」感知。微软拼音
> 同集对比为手工测试，无法自动化键入，未纳入上表。

---

## 10. 与其它输入法的逐类对照

### 10.1 最接近的同类：Rime（中州韵引擎，小狼毫/鼠须管）

理念几乎一致：完全离线、无广告、数据本地、词库与逻辑用户可控。

| 维度 | PinyinIME | Rime |
|---|---|---|
| 网络依赖 | 零 | 零 |
| 部署 | 单 exe 绿色运行 | 需安装，配置靠 YAML |
| 词库/算法 | 词格 + Viterbi MAP，可改代码 | 引擎成熟，核心代码门槛高 |
| 自学习 | 伪计数 + 门控在线学习 | 用户词典 + 八股文语言模型 |
| 上手成本 | 低 | 陡峭（“配置劝退”） |

结论：产品级对手是 Rime；「能用就好」Rime 生态更强，PinyinIME 的价值在「完全自己写、
想改哪就改哪」的实验平台属性。

### 10.2 算法同源：libpinyin / sunpinyin

fcitx 生态下的两个开源拼音引擎，学术出身。libpinyin 内部是概率图模型 + 整句 MAP 解码 +
分词歧义处理——与本文词格 Viterbi 是同一套数学，工程形态不同。本文的 λ 插值 bigram、
束剪枝（sunpinyin 式）、回退指针缓存等都可在此找到对应物；验证算法路线看 libpinyin
源码最有价值。

### 10.3 主流商业输入法：搜狗 / 百度 / QQ / 微软 / 讯飞

功能远超（云词库、皮肤、语音、整句联想质量），但核心诉求不同：

- **云依赖**：候选质量依赖网络，断网明显退化——正是本项目要解决的「网络延时」；
- **隐私**：按键上云 + 行为统计是常态；
- **体积/捆绑**：几百 MB 起步，弹窗与广告。

微软拼音例外：系统自带、基本本地、无广告，但不可定制、自学习很弱。

### 10.4 纯净向小众：手心输入法

主打无广告、无捆绑，本地功能，介于 Rime 与商业输入法之间；但闭源、多年停更。

### 10.5 市场空白与定位

PinyinIME 占据的空白：**单文件、零网络、零依赖、算法层完全自持的 Windows 拼音输入法**。
「算法层完全自持」不是口号而是可验证的接口边界：引擎把「音节表 / 切分规则 / 模糊表」
收进 `LanguagePack` trait，中文拼音只是它的默认实现；集成测试
`source/tests/language_pack_test.rs` 用**粤语 Jyutping** 作为第二个实现，在不改动词格与
Viterbi 解码代码的前提下解码整句（`nei5 hou2` → 你好、`hoeng1 gong2` → 香港），
即「换语言只需换一个 trait 实现」的第二语言实证。运行时同样落地为**托盘菜单的「切换语言」**
选项：扫描 `dict/<lang>.bin` 中可被语言包解析的词库并热切换（选择存入 `lang.txt`，各语言
用户模型分开存放），放一份粤拼词库即可在线切换、无需改代码。
国内商业产品不做（无商业价值）；开源界的 Rime 是「配置驱动的通用引擎」而非「一个可以直接
跑的输入法」。MoE 门控、自动纠错这些，正是 Rime 没做、商业输入法靠云端黑箱做的事。

一句话定位：**产品级对手是 Rime，算法级同行是 libpinyin，功能级标杆是搜狗——本项目是
三者交集里那块没人的地。**

---

## 11. 结论与展望

PinyinIME 用可控规模（数万行 Rust）实现了从词典构建、概率解码、纠错、在线学习到 Windows
前端与安全加固的完整链路，并证明「离线单文件」与「可接受的整句质量」可以兼得。后续方向：

1. **整句重排**：在保留 top-K 候选的前提下接入小模型/神经网络重排器；
2. **真 TSF 集成**：升级为 Text Services Framework 输入法，获得系统级光标/候选位置协商；
3. **更大语料**：换用更大规模 n-gram 语料与更细的平滑策略，逼近云端质量上限；
4. **密码框识别**：引入 UI Automation 以覆盖浏览器/UWP 密码框；
5. **公开可信签名**：从自签名迁移到公开受信任 CA（见 `signing/authenticode-guide.md`）。

## 参考文献（相关项目）

- Rime / 中州韵输入法引擎：https://rime.im
- libpinyin：https://github.com/libpinyin/libpinyin
- sunpinyin：https://github.com/sunpinyin/sunpinyin
- 微软拼音 / Windows Text Services Framework（TSF）：Microsoft Learn
- Jelinek F., Mercer R. *Interpolated estimation of Markov source parameters* (1980)
