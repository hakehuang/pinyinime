# PinyinIME TSF —— 正规输入法版本（Text Services Framework）

这是 PinyinIME 的 **TSF 文本服务**版本，和根目录的钩子版（`PinyinIME.exe`，基于
`WH_KEYBOARD_LL` 全局低级键盘钩子）**独立共存**，两者共用同一套 `ime_engine`
词库与解码引擎。

## 为什么有这一版

钩子版本质上是个"旁门"：`WH_KEYBOARD_LL` 会被 UIPI 挡在提权窗口之外、进不了
UWP/现代应用，还经常被杀软/企业策略当成键盘记录器拦截。TSF 版是**正经的 Windows
输入法**——一个被系统输入法框架（Text Services Framework）加载的进程内 COM DLL，
通过系统注册的输入法配置出现，不再靠全局钩子抢按键，因此：

- 无需管理员权限即可日常使用（安装注册需要一次管理员，之后按普通输入法使用）
- 在 UWP、现代应用、部分受保护窗口里也能工作（注册时加了 `IMMERSIVESUPPORT` 等能力）
- 不会被当作键盘记录器；不拦截全局键盘
- 与系统输入法体系一致：用 `Win+空格` 切换，和其它输入法并列

## 构建

需要一个 MSVC 链接器（和主工程一致）。

```powershell
cd source\tsf
.\build.ps1          # 等价：在 vcvars64 环境里 cargo build --release
```

产物：`source\tsf\target\release\PinyinImeTsf.dll`

单元测试（验证 COM 类工厂 / QI / 引用计数）：

```powershell
# 在 vcvars64 环境里：
cargo test --release --manifest-path source\tsf\Cargo.toml
```

## 安装 / 卸载

以**管理员**身份运行：

```powershell
cd source\tsf
.\install.ps1              # 复制 DLL 到 PinyinIME.exe 同目录并注册
.\install.ps1 -Uninstall   # 注销并删除
```

安装脚本做的事：
1. 把 `PinyinImeTsf.dll` 复制到 `PinyinIME.exe` 同目录（它从自己所在目录找 `dict\pinyin.bin`）；
2. `regsvr32 /s PinyinImeTsf.dll` → 调用 `DllRegisterServer`，写入：
   - `HKLM\SOFTWARE\Classes\CLSID\{707A9E48-C812-407B-A957-D2C593F6A48C}\InprocServer32`
   - 通过 `ITfInputProcessorProfiles::RegisterProfiles` + `AddLanguageProfile` 注册语言配置
     （CLSID `707A9E48-…`，profile `B61715B4-…`，LANGID `0x0804` zh-CN，显示名"PinyinIME 拼音输入法"）
   - 通过 `ITfCategoryMgr::RegisterCategory` 注册 `TIP_KEYBOARD` 及
     `UIELEMENTENABLED / IMMERSIVESUPPORT / SYSTRAYSUPPORT / COMLESS` 能力

安装后在系统里启用：
**设置 → 时间和语言 → 语言和区域 → 中文(简体) → 选项 → 添加键盘 → PinyinIME 拼音输入法**，
之后 `Win+空格` 可切换到它。

## 运行时数据

- 词库：`dict\pinyin.bin`，可选扩展 `data\pinyin.bin`（与钩子版共用同一份词库文件）
- 用户模型：`user.tsf.db`（TSF 版专用，和钩子版的 `user.db` 分开存放，互不覆盖）
- 引擎按进程加载（TSF 会把 DLL 加载进你打字的应用进程），首次激活时加载词库

## 功能与限制（最小可用版本）

- 支持：字母打拼音、数字选候选、空格/回车上屏第一个、`-`/`=` 翻页、退格删字母、
  `Esc` 取消、`'` 强制切分音节、自动纠错（都复用 ime_engine 的能力）
- 候选窗：自绘的置顶小窗，跟随插入光标（`GetGUIThreadInfo`）
- 支持沉浸式/UWP 应用：实现了 `ITfTextInputProcessorEx::ActivateEx`（配合已注册的
  `IMMERSIVESUPPORT` 分类），任务栏搜索框等沉浸式输入框可用
- 托盘图标/右键菜单（关于/版本、退出）由伴随程序 `PinyinIMETray.exe` 提供
  （见 `source/src/tray_main.rs`；TSF DLL 本身没有进程，不持有托盘）
- **不做应用内预编辑/组合**（没有 TSF composition 的虚线下划线），拼音串显示在候选窗里；
  选定后通过 `ITfInsertAtSelection::InsertTextAtSelection` 在编辑会话中插入文本
- 中英切换：按 Windows 方式用 `Win+空格` 切到英文键盘（本版没有内置的 Shift 中英切换）
- 候选窗与模型状态是**按线程/按进程**的；在不跑消息循环的窗口里候选窗可能不刷新
- 本版没有做密码框特殊处理（TSF 本身对安全输入场景的行为由系统决定）

## 与钩子版的关系

- 两个版本**可以同时存在**（不同入口：`PinyinIME.exe` 钩子版 / 已注册的 TSF 输入法）
- 共享词库文件；用户模型分开（`user.db` vs `user.tsf.db`）
- 如果你只想要"哪都能用、不惹杀软"的那一个，用本 TSF 版；钩子版保留作后备

## 代码结构

| 文件 | 作用 |
|---|---|
| `src/lib.rs` | crate 根：DLL 导出（`DllMain`/`DllGetClassObject`/`DllCanUnloadNow`/`DllRegisterServer`/`DllUnregisterServer`）、类工厂、全局引擎 |
| `src/com.rs` | 手写 COM 调用层：GUID、按 `msctf.h` 的 vtable 槽位调用 TSF / 注册接口（无外部 crate） |
| `src/service.rs` | 文本服务对象：`ITfTextInputProcessorEx`（含 `ActivateEx`）+ `ITfKeyEventSink` + 每个上屏的 `ITfEditSession` |
| `src/cand.rs` | 候选窗（GDI 自绘，线程局部状态） |
| `src/reg.rs` | `DllRegisterServer` / `DllUnregisterServer` 的注册逻辑 |
| `build.ps1` / `install.ps1` | 构建与安装/卸载脚本 |

> 注：部分内容可能由AI生成
