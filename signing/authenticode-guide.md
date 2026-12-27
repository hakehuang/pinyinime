# 自己动手做 Authenticode 签名（通用指南）

适用对象：任何 Windows `.exe` / `.dll` / `.msi`，不限于本项目。
工具全部离线、免费：OpenSSL 生成证书 + osslsigncode 签名。

## 0. 先明确边界（很重要）

| 场景 | 自签名证书行不行 |
|---|---|
| 自己机器 / 自己公司内部分发，并让每台机器信任这张证书 | ✅ 可以 |
| 发给**别人**，他的机器没装你的证书 | ❌ 仍会显示「未知发布者」/ SmartScreen 警告 |
| 从网上下载的 exe（带 Mark-of-the-Web） | ⚠️ SmartScreen 的「未知应用」是**下载信誉**机制，签名不能保证第一天不弹 |

所以：**自签名解决的是"你自己的机器别烦你"**；要让陌生人不警告，必须用公开受信任 CA 签发的证书（§7）。

## 1. 准备工具

| 工具 | 从哪来 | 用途 |
|---|---|---|
| OpenSSL | Git for Windows 自带：`C:\Program Files\Git\mingw64\bin\openssl.exe` | 生成自签名证书 |
| osslsigncode 2.16+ | 单文件/压缩包，解压即用 | 做 Authenticode 签名 |
| PowerShell | 系统自带 | `Import-Certificate` / `Get-AuthenticodeSignature` |
| signtool（可选） | Windows SDK | `signtool verify /pa` |

> 用 OpenSSL 而不是 Windows 自带的 `New-SelfSignedCertificate`：后者在受限环境常报
> `0x80090010 (NTE_PERM)` / `E_ACCESSDENIED`（证书存储/密钥容器权限）。OpenSSL 不走那条路。
> 注意用 Git 的 **mingw64** 版 openssl；cygwin 版可能报 `couldn't create signal pipe`。

## 2. 生成自签名代码签名证书

### 2.1 写配置文件 `code-sign.cnf`

```ini
[req]
distinguished_name = dn
x509_extensions = v3_ext
prompt = no

[dn]
CN = MyApp          # 显示给用户的发布者名字（改成你的名字/公司名）
O  = Your Name      # 可选
C  = CN             # 可选

[v3_ext]
basicConstraints = CA:FALSE
keyUsage = digitalSignature
extendedKeyUsage = codeSigning
```

`extendedKeyUsage = codeSigning` 是**必须**的：没有它，Windows 不会把这张证书当作代码签名证书。

### 2.2 生成私钥 + 自签证书（10 年）

```powershell
$o = "C:\Program Files\Git\mingw64\bin\openssl.exe"
$dir = "C:\my-sign"
New-Item -ItemType Directory -Force -Path $dir | Out-Null

& $o req -x509 -newkey rsa:3072 -sha256 -days 3650 -nodes `
    -keyout "$dir\code-sign.key" -out "$dir\code-sign.crt" `
    -config "$dir\code-sign.cnf"
```

- `-nodes` 表示私钥不加口令；想加密就去掉它，并在下面加 `-passout pass:****`。
- 输出：`code-sign.key`（私钥，**绝对不要外泄/入库**）和 `code-sign.crt`（公钥证书）。

### 2.3 打包成 PFX（签名工具要这个）

```powershell
& $o pkcs12 -export -out "$dir\code-sign.pfx" `
    -inkey "$dir\code-sign.key" -in "$dir\code-sign.crt" `
    -passout pass:你的密码
```

### 2.4 看看生成结果

```powershell
& $o x509 -in "$dir\code-sign.crt" -noout -subject -dates -ext extendedKeyUsage
# subject=CN=MyApp, O=Your Name, C=CN
# notBefore=... notAfter=...
# X509v3 Extended Key Usage: Code Signing
```

## 3. 给 exe 签名

```powershell
$sign = "C:\tools\osslsigncode\osslsigncode.exe"
$exe  = "C:\path\to\MyApp.exe"
$out  = "C:\path\to\MyApp.signed.exe"
$dir  = "C:\my-sign"

Remove-Item $out -Force -ErrorAction SilentlyContinue   # osslsigncode 不允许覆盖已存在的输出文件

& $sign sign `
    -pkcs12 "$dir\code-sign.pfx" -pass "你的密码" `
    -h sha256 `
    -ts http://timestamp.digicert.com `
    -n "MyApp" `
    -in $exe -out $out

Move-Item $out $exe -Force
```

参数说明：

| 参数 | 作用 |
|---|---|
| `-pkcs12 <pfx> -pass <pw>` | 证书+私钥（PFX）与口令 |
| `-h sha256` | 摘要算法，用 SHA-256（不要用默认 SHA-1） |
| `-ts <url>` | **RFC3161 时间戳**；`-t <url>` 是旧式 Authenticode 时间戳 |
| `-n "名称"` / `-i "https://..."` | 写入文件描述 / 网址（可选） |
| `-in` / `-out` | 输入 / 输出文件 |

关于时间戳：加了 `-ts`，签名在**证书过期后仍然有效**（时间戳证明"签名发生在证书有效期内"），
推荐加。常用服务器：`http://timestamp.digicert.com`、`http://timestamp.sectigo.com`、
`http://timestamp.acs.microsoft.com`。**需要网络**；离线构建就不加 `-ts`，代价是证书一过期签名就失效。

## 4. 验证签名

```powershell
Get-AuthenticodeSignature .\MyApp.exe |
    Format-List Status, StatusMessage, SignerCertificate, TimeStamperCertificate
```

- 装了证书的机器上应为 `Status = Valid`；
- 没装的机器上是 `UnknownError`，`StatusMessage` 类似
  「已处理证书链，但是在不受信任提供程序信任的根证书中终止」——这就是 §0 说的"别人的机器仍会警告"。

其它验证方式：

```powershell
signtool verify /pa .\MyApp.exe                      # Windows SDK
osslsigncode verify -in .\MyApp.exe -CAfile .\code-sign.crt   # 要显式给 -CAfile，否则报 CAfile null
```

## 5. 让自己机器信任这张证书（只对自己的机器有意义）

```powershell
Import-Certificate -FilePath .\code-sign.crt -CertStoreLocation Cert:\CurrentUser\Root
Import-Certificate -FilePath .\code-sign.crt -CertStoreLocation Cert:\CurrentUser\TrustedPublisher
```

- 第一条放进「受信任的根证书颁发机构」，第二条放进「受信任的发布者」；
- 只对当前用户生效；要对所有用户生效把 `CurrentUser` 改成 `LocalMachine` 并以管理员运行；
- 撤销：

```powershell
Get-ChildItem Cert:\CurrentUser\Root | Where-Object { $_.Subject -like "*MyApp*" } | Remove-Item
Get-ChildItem Cert:\CurrentUser\TrustedPublisher | Where-Object { $_.Subject -like "*MyApp*" } | Remove-Item
```

> ⚠️ 不要要求普通用户为了用你的软件去信任你的自签证书 —— 那等于让他的机器信任"你的 CA"。
> 自签名只适合你自己的机器/内部环境。

## 6. 常见坑

- **没有 codeSigning EKU** → 签了也不算有效的代码签名证书。
- **没有时间戳** → 证书过期后签名失效（`osslsigncode verify` 会显示 `Timestamp is not available`）。
- **输出文件已存在** → `osslsigncode` 报 `Overwriting an existing file is not supported`，先删掉 `-out`。
- **PowerShell 脚本乱码** → Windows PowerShell 5.1 按 GBK 读无 BOM 的 UTF-8 脚本，
  脚本要么纯 ASCII，要么存成 UTF-8 **带 BOM**。
- **路径含空格/中文** → 参数一律加引号。
- **私钥泄露** → `*.pfx`、`*.key` 必须写进 `.gitignore`，不要进版本库。
- **SHA-1 已过时** → 用 `-h sha256`。

## 7. 想对"别人"也不警告怎么办

自签名做不到，必须换成公开受信任 CA 签发的证书：

| 路线 | 发布者显示 | 费用 | 备注 |
|---|---|---|---|
| **SignPath Foundation** | SignPath Foundation（不是你自己） | 免费 | 面向开源；每次发布要人工 Approve；需公开 code signing policy |
| **Certum Open Source** | "Open Source Developer" | ≈ €49–69/年 | 最便宜的合法 OV 级；无官方无人值守签名 |
| **SSL.com OV + eSigner** | 你的法定名 | ≈ $309/年 | 支持 CI（需 secret + TOTP） |
| **DigiCert OV + KeyLocker** | 你的法定名 | ≈ $996/年 | 支持 CI |
| **Azure Artifact Signing**（原 Trusted Signing） | 你的法定名 | $9.99/月起（Basic，5000 次/月） | 有地区限制（个人仅美/加，组织名单不含中国大陆）；不支持免费/试用订阅 |

注意：**EV 证书自 2024 年起不再绕过 SmartScreen**；任何签名方案都不给新软件"第一天就完全不弹"的待遇，
SmartScreen 的「未知应用」要靠下载量积累信誉（数周、数百次干净安装）。

## 8. 本仓库里的现成文件

| 通用步骤 | 本项目对应文件 |
|---|---|
| 2.1 证书配置 | `signing/openssl.cnf` |
| 2.2 生成证书 | （一次性手工执行，见本文档） |
| 2.3 PFX | `signing/PinyinIME.pfx`（**不入库**，密码见 `signing/README.md`） |
| 3 签名 | `_build.bat` 里的 `osslsigncode` 那行 |
| 5 信任 | `signing/trust.ps1` |
| 4 验证 | `signing/README.md` 的「验证签名」一节 |

## 许可

本指南采用 **Apache License 2.0**（见仓库根目录 `LICENSE`）。
Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
