# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
#
# install.ps1 — install/uninstall PinyinImeTsf.dll (TSF text service).
# Must run elevated: registration writes HKEY_LOCAL_MACHINE.
#
#   .\install.ps1                 # install + register
#   .\install.ps1 -Uninstall      # unregister + remove
#
# The DLL is copied next to PinyinIME.exe (repo root), so it finds dict/ and data/.

param(
  [string]$InstallDir = (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)),
  [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($id)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  throw 'please run this script from an elevated PowerShell (管理员身份)'
}

$dllName = 'PinyinImeTsf.dll'
$dst = Join-Path $InstallDir $dllName

if ($Uninstall) {
  if (Test-Path $dst) {
    & regsvr32.exe /s /u $dst
    Remove-Item $dst -Force -ErrorAction SilentlyContinue
  }
  Write-Host "已卸载并注销：$dst"
  exit 0
}

$src = Join-Path $PSScriptRoot 'target\release\PinyinImeTsf.dll'
if (-not (Test-Path $src)) {
  throw "找不到 $src，请先运行 .\build.ps1（或在 vcvars64 环境下 cargo build --release）"
}
if (-not (Test-Path (Join-Path $InstallDir 'dict\pinyin.bin'))) {
  Write-Warning "未找到 $InstallDir\dict\pinyin.bin —— 词库缺失时输入法能选中但不出候选"
}

Copy-Item $src $dst -Force
& regsvr32.exe /s $dst
if ($LASTEXITCODE -ne 0) {
  throw "regsvr32 注册失败 (exit $LASTEXITCODE)"
}
Write-Host "已安装并注册：$dst"
Write-Host ''
Write-Host '下一步（让输入法出现在系统里）：'
Write-Host '  设置 → 时间和语言 → 语言和区域 → 中文(简体) → 选项 → 添加键盘 → PinyinIME 拼音输入法'
Write-Host '  然后用 Win+空格 切换到它即可（不再依赖 WH_KEYBOARD_LL 钩子）。'
Write-Host '提示：卸载时若某应用仍加载着 DLL，请关掉这些应用，或重启后再卸载。'
