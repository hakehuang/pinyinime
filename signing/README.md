# 代码签名

> 想了解**通用的** Authenticode 自签名流程（OpenSSL 生成证书 + osslsigncode 签名 + 让本机信任，
> 不限于本项目），见 [authenticode-guide.md](authenticode-guide.md)。

`PinyinIME.exe` 用自签名证书做了 Authenticode 签名，避免 SmartScreen「未知发布者」和
Defender 的误报。签名用 **osslsigncode**（OpenSSL 实现），不依赖 Windows 加密 API，
所以在沙盒里也能签。

## 文件

```
signing/
├── PinyinIME.pfx         # 证书 + 私钥（PFX，密码 PinyinIME#2026，勿提交 git）
├── PinyinIME.cer         # 公钥证书（用于信任）
├── cert.pem / key.pem    # OpenSSL 生成的证书/私钥（源头）
├── openssl.cnf           # 生成证书用的配置（含 codeSigning EKU）
├── trust.ps1             # 信任证书（普通终端跑一次）
├── osslsigncode/         # osslsigncode 工具（OpenSSL 版签名）
└── osslsigncode.zip      # 工具压缩包（可删）
```

## 一次性：让 Windows 信任这个证书

在**普通 PowerShell**（非 DSH 沙盒）里运行：

```powershell
powershell -ExecutionPolicy Bypass -File "C:\Apps\dsh\PinyinIME\signing\trust.ps1"
```

它会把这个自签名证书装进当前用户的「受信任的根证书颁发机构」和「受信任的发布者」。
之后 SmartScreen 就不会再拦 `PinyinIME.exe`。

> 想对所有用户生效（机器级），把脚本里的 `CurrentUser` 改成 `LocalMachine`，并以管理员运行。

## 重新构建时自动签名

构建脚本已集成签名，直接跑：

```powershell
C:\Apps\dsh\_build.bat
```

它会在 `cargo build` 后自动复制 exe 并签名。

## 验证签名

```powershell
signtool verify /pa "C:\Apps\dsh\PinyinIME\PinyinIME.exe"
```

- 信任证书前：会提示「证书链终止于不受信任的根证书」（签名本身有效）；
- 信任证书后：显示 `Successfully verified`。

## 许可

本项目采用 **Apache License 2.0**（见仓库根目录 `LICENSE`）。
Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
