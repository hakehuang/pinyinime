# Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
# author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
# SPDX-License-Identifier: Apache-2.0
# Licensed under the Apache License, Version 2.0. See the LICENSE file.

# Trust the PinyinIME self-signed code-signing certificate (one-time).
# Run this in a NORMAL PowerShell (the DSH sandbox blocks cert store access).
$cer = "C:\Apps\dsh\PinyinIME\signing\PinyinIME.cer"
Import-Certificate -FilePath $cer -CertStoreLocation Cert:\CurrentUser\Root | Out-Null
Import-Certificate -FilePath $cer -CertStoreLocation Cert:\CurrentUser\TrustedPublisher | Out-Null
Write-Host "OK: PinyinIME code-signing certificate trusted. SmartScreen/Defender warnings should stop now."
