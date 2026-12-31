# PinyinIME 安装程序

`PinyinIME-Setup.exe` 是一个**自包含**的 Windows 安装程序：把要安装的文件全部嵌入自身，
复制到安装目录、把 `PinyinImeTsf.dll` 注册为系统输入法，并写入「添加或删除程序」条目；
带 `--uninstall` 就是卸载程序。

## 构建

```powershell
cd source\tsf        ; .\build.ps1      # 先产出 PinyinImeTsf.dll（安装程序内嵌它）
cd ..\installer      ; .\build.ps1      # 产出 source\installer\target\release\PinyinIME-Setup.exe
```

`build.ps1` 在 TSF DLL 不存在时会自动先构建它。内嵌的 payload（构建时存在才嵌入）：

| 文件 | 来源 |
|---|---|
| `PinyinImeTsf.dll` | `source/tsf/target/release/PinyinImeTsf.dll` |
| `dict/pinyin.bin` | `dict/pinyin.bin`（词库） |
| `data/pinyin.bin` | `data/pinyin.bin`（可选扩展词库） |
| `PinyinIME.exe` | 根目录钩子版（后备） |
| `PinyinIMETray.exe` | `source/target/release/PinyinIMETray.exe`（托盘图标+右键菜单） |
| `PinyinIME.ico` | 根目录图标 |

## 安装

双击 `PinyinIME-Setup.exe`（清单要求管理员：`requireAdministrator`，UAC 会提示）。

- 默认安装目录：`%LOCALAPPDATA%\Programs\PinyinIME`
  （放在用户可写目录，输入法运行时才能把 `user.db` / `user.tsf.db` 写在自己旁边；
  放 `Program Files` 会让普通用户运行时无法保存用户模型）
- 安装过程：写文件 → `LoadLibrary` + `DllRegisterServer` 注册 TSF（写 HKLM）
  → 写 `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PinyinIME`
  → 写 `HKCU\...\Run\PinyinIMETray`（托盘伴随程序登录自启）
- 托盘图标由 `PinyinIMETray.exe` 提供（右键：关于/版本、退出托盘），它不安装键盘钩子
- 可选参数：`--dir <目录>`（自定义安装目录）、`--silent`（无对话框）
- 安装后到 **设置 → 时间和语言 → 语言和区域 → 中文(简体) → 选项 → 添加键盘 → PinyinIME 拼音输入法**
  里启用，再用 `Win+空格` 切换

## 卸载

- 方式一：设置 → 应用 → 已安装的应用 → 找到「PinyinIME 拼音输入法」→ 卸载
- 方式二：`PinyinIME-Setup.exe --uninstall --dir <安装目录>`
- 方式三：`PinyinIME-Setup.exe --uninstall`（默认目录）

卸载会调用 `DllUnregisterServer` 注销输入法、删除卸载信息、删除安装目录。
若 DLL 被正在使用输入法的程序占用，目录可能删不干净，按提示关闭相关程序/重启后再删。

> 卸载命令指向最初的 `PinyinIME-Setup.exe`，请保留它；若删了，可用同版本重新生成后再卸载。

## 说明

- 安装程序本体约 67 MB（内嵌了词库 `dict/pinyin.bin` 约 34 MB 和扩展词库约 29 MB）
- 不联网、不写注册表以外的地方、不改系统设置；只做「复制文件 + 注册输入法 + 写卸载信息」
- TSF 版是主要输入法；`PinyinIME.exe`（钩子版）只是后备文件，不会被自动启动

> 注：部分内容可能由AI生成
