# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
#
# build.ps1 — build PinyinImeTsf.dll (the TSF text service).
# Needs the MSVC linker: the script enters vcvars64 first, then runs cargo.

$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot

function Find-Cargo {
  foreach ($c in @(
      (Join-Path $env:CARGO_HOME 'bin\cargo.exe'),
      (Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'),
      'C:\Apps\dsh\.cargo\bin\cargo.exe'
    )) {
    if ($c -and (Test-Path $c)) { return $c }
  }
  return 'cargo.exe'
}

$vcvars = @(
  'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat',
  'C:\Program Files (x86)\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat',
  'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat',
  'C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat'
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $vcvars) {
  throw 'vcvars64.bat not found; install VS Build Tools or run from a Developer PowerShell'
}

$cargo = Find-Cargo
$manifest = Join-Path $here 'Cargo.toml'
$cmd = "`"$vcvars`" >nul && `"$cargo`" build --release --manifest-path `"$manifest`""
Write-Host "build: $cmd"
cmd /c $cmd
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }
Write-Host "built: $(Join-Path $here 'target\release\PinyinImeTsf.dll')"
