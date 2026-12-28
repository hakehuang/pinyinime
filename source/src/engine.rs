// Copyright (c) 2026 Hake Huang <hakehuang@gmail.com>
// author : Hake Huang <hakehuang@gmail.com> zephyrrtos.cn working group. all rights reserved.
// SPDX-License-Identifier: Apache-2.0
// Licensed under the Apache License, Version 2.0. See the LICENSE file.

// engine.rs — offline pinyin IME engine (pure logic, platform independent)
//
// Architecture:
//   * Dictionary: syllable-prefix trie flattened to CSR arrays at build time.
//     Every node stores the max posting freq of its subtree for DFS pruning.
//   * Word candidates: DFS collecting postings (freq-desc sorted per node).
//   * Sentence decoding: word lattice over keystroke positions + Bayesian MAP
//     decoding (Viterbi, beam-pruned) with a bigram language model using
//     Jelinek-Mercer (λ) interpolation instead of hard backoff:
//         P(w2|w1) = λ * c12/c1 + (1-λ) * P_eff(w2)      (c1 > 0)
//         P(w2|w1) = P_eff(w2)                            (c1 == 0)
//     Unigram prior with an adaptive (CICHistory-style) pseudo-count weight
//     that grows with the volume of user history:
//         count_eff(w) = freq(w) + K(t) * user_count(w)
//   * Fuzzy pinyin (zh/z, ch/c, sh/s, n/l, f/h, an/ang, ...) is expanded at
//     build time into extra trie postings flagged FUZZY and penalized at query.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

pub const FLAG_EXACT: u8 = 1;
pub const FLAG_FUZZY: u8 = 2;

const FUZZY_PENALTY: f64 = 2.0; // nats subtracted from fuzzy postings

// Bigram λ interpolation (libpinyin-style): one parameter, A/B-able with
// IME_LAMBDA=<0..1> in debug runs.
const BIGRAM_LAMBDA: f64 = 0.7;

/// Jelinek-Mercer interpolation weight for the bigram model.
fn bigram_lambda() -> f64 {
    static L: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *L.get_or_init(|| {
        std::env::var("IME_LAMBDA")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .map(|v| v.clamp(0.0, 1.0))
            .unwrap_or(BIGRAM_LAMBDA)
    })
}

// Viterbi beam width (sunpinyin-style heap pruning): only the strongest states
// at each keystroke position are expanded. A/B with IME_BEAM=<n>.
const BEAM_WIDTH: usize = 32;

fn beam_width() -> usize {
    static B: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *B.get_or_init(|| {
        std::env::var("IME_BEAM")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&v| v >= 2)
            .unwrap_or(BEAM_WIDTH)
    })
}

// Typo / error-input correction: a bounded edit-distance match of one syllable
// against the typed prefix, with QWERTY-adjacency-weighted substitution costs.
// A/B with IME_EDIT_BUDGET=<n> (0 disables) and IME_EDIT_PENALTY=<nats/unit>.
const EDIT_INS: f64 = 1.0; // extra typed letter inside a syllable
const EDIT_DEL: f64 = 1.0; // missed letter inside a syllable
const EDIT_TRANS: f64 = 0.6; // two adjacent letters swapped (very common typo)
const EDIT_EXTRA: usize = 2; // extra typed letters considered per syllable
const EDIT_TOTAL_BUDGET: f64 = 3.0; // max edit cost over a whole word
const EDIT_PENALTY: f64 = 5.0; // nats subtracted per unit of edit cost
// Flat penalty for any edit-derived candidate, so exact matches always rank
// above corrections; corrections only surface when exact candidates run out.
const EDIT_BASE_PENALTY: f64 = 5.0;
// The edit pass only runs when the exact pass found few solid candidates and
// the input is word-length (sentence-level correction is out of scope).
const EDIT_MIN_EXACT: usize = 8;
const EDIT_MAX_LEN: usize = 16;
const EDIT_MAX_POPS: usize = 800; // hard bound on edit-pass node expansions

fn edit_total_budget() -> f64 {
    static B: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *B.get_or_init(|| {
        std::env::var("IME_EDIT_BUDGET")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(EDIT_TOTAL_BUDGET)
    })
}

fn edit_penalty() -> f64 {
    static P: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *P.get_or_init(|| {
        std::env::var("IME_EDIT_PENALTY")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(EDIT_PENALTY)
    })
}

/// QWERTY key coordinates (column, row) for adjacency-based substitution cost.
fn key_xy(c: u8) -> (f64, f64) {
    match c {
        b'q' => (0.0, 0.0), b'w' => (1.0, 0.0), b'e' => (2.0, 0.0), b'r' => (3.0, 0.0),
        b't' => (4.0, 0.0), b'y' => (5.0, 0.0), b'u' => (6.0, 0.0), b'i' => (7.0, 0.0),
        b'o' => (8.0, 0.0), b'p' => (9.0, 0.0),
        b'a' => (0.5, 1.0), b's' => (1.5, 1.0), b'd' => (2.5, 1.0), b'f' => (3.5, 1.0),
        b'g' => (4.5, 1.0), b'h' => (5.5, 1.0), b'j' => (6.5, 1.0), b'k' => (7.5, 1.0),
        b'l' => (8.5, 1.0),
        b'z' => (0.75, 2.0), b'x' => (1.75, 2.0), b'c' => (2.75, 2.0), b'v' => (3.75, 2.0),
        b'b' => (4.75, 2.0), b'n' => (5.75, 2.0), b'm' => (6.75, 2.0),
        _ => (-10.0, -10.0),
    }
}

/// Substitution cost between two letters: physically adjacent keys are the most
/// likely mistypes and cost less than an arbitrary key.
fn subst_cost(a: u8, b: u8) -> f64 {
    if a == b {
        return 0.0;
    }
    let (ax, ay) = key_xy(a);
    let (bx, by) = key_xy(b);
    let d = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
    if d <= 1.15 {
        0.5
    } else if d <= 2.0 {
        0.8
    } else {
        1.0
    }
}

/// Best alignment of the whole syllable `syl` against a bounded prefix of
/// `typed`, allowing insert/delete/substitute within the edit budget.
/// Returns (edit_cost, consumed_typed_letters) or None if no alignment within
/// `budget`.
fn syllable_edit_match(typed: &[u8], syl: &[u8], budget: f64) -> Option<(f64, usize)> {
    let m = syl.len();
    if m == 0 || m > 7 || typed.is_empty() || budget <= 0.0 {
        return None;
    }
    // only a small window of the typed text can align to one syllable
    let n = typed.len().min(m + EDIT_EXTRA);
    let t = &typed[..n];
    // cheap necessary condition: syl[0] must align to one of the first few typed
    // letters within budget (inserting skipped letters costs EDIT_INS each)
    let max_skip = ((budget / EDIT_INS).floor() as usize).min(n - 1);
    let mut ok = false;
    for i in 0..=max_skip {
        if i as f64 * EDIT_INS + subst_cost(t[i], syl[0]) <= budget {
            ok = true;
            break;
        }
    }
    if !ok {
        return None;
    }
    let mut dp = [[f64::INFINITY; 10]; 10];
    for j in 0..=m {
        dp[0][j] = j as f64 * EDIT_DEL; // typed empty -> delete every syllable letter
    }
    for i in 0..=n {
        dp[i][0] = i as f64 * EDIT_INS;
    }
    let mut best_cost = f64::INFINITY;
    let mut best_consumed = 0usize;
    for i in 1..=n {
        for j in 1..=m {
            let sub = if t[i - 1] == syl[j - 1] {
                0.0
            } else {
                subst_cost(t[i - 1], syl[j - 1])
            };
            let mut v = (dp[i - 1][j] + EDIT_DEL)
                .min(dp[i][j - 1] + EDIT_INS)
                .min(dp[i - 1][j - 1] + sub);
            // adjacent transposition (Damerau): t[i-2]t[i-1] == syl[j-1]syl[j-2]
            if i >= 2 && j >= 2 && t[i - 1] == syl[j - 2] && t[i - 2] == syl[j - 1] {
                v = v.min(dp[i - 2][j - 2] + EDIT_TRANS);
            }
            dp[i][j] = v;
        }
        if dp[i][m] < best_cost {
            best_cost = dp[i][m];
            best_consumed = i;
        }
    }
    if best_cost <= budget && best_consumed >= 1 {
        Some((best_cost, best_consumed))
    } else {
        None
    }
}

/// Best-first trie-walk state ordered by accumulated edit cost (min-heap).
#[derive(Clone, Copy)]
struct WState {
    edits: f64,
    node: u32,
    i: usize,
    aligned: usize,
}
impl PartialEq for WState {
    fn eq(&self, other: &Self) -> bool {
        self.edits == other.edits
    }
}
impl Eq for WState {}
impl PartialOrd for WState {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for WState {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // reversed: BinaryHeap pops the smallest edit cost first
        other
            .edits
            .partial_cmp(&self.edits)
            .unwrap_or(std::cmp::Ordering::Equal)
    }
}

// Adaptive user-model pseudo-count weights: trust the user's own history more
// as it accumulates instead of a fixed K from day one. K ramps from BASE to
// MAX with a saturating n/(n+HALF) curve.
const USER_K_UNI_BASE: f64 = 200.0;
const USER_K_UNI_MAX: f64 = 4000.0;
const USER_K_BI_BASE: f64 = 20.0;
const USER_K_BI_MAX: f64 = 400.0;
const USER_K_HALF: f64 = 2000.0; // history volume at the ramp midpoint

// user-model database (single binary file, replaces user_uni.txt/user_bi.txt/user_gate.txt)
//
// Plaintext layout (version 2, still accepted on load for migration):
//   [magic "PUDB"][u16 ver=2][u16 flags][u32 snapshot_len]
//   [snapshot: gate + unigram + bigram]        (snapshot_len bytes)
//   [optional delta records ...]               (legacy append-only log; see LOG_*)
//
// On-disk layout written today: the whole plaintext above is encrypted with
// Windows DPAPI (bound to the current user) and stored as
//   [magic "PUDE"][DPAPI blob]
// so the file cannot be read by another user or on another machine. Saves
// rewrite the full snapshot (a DPAPI blob cannot be appended to).
const USER_DB_MAGIC: &[u8; 4] = b"PUDB";
const USER_DB_ENC_MAGIC: &[u8; 4] = b"PUDE"; // DPAPI-protected wrapper
const USER_DB_VERSION: u16 = 2;
const USER_DB_HEADER: usize = 12; // magic(4) + ver(2) + flags(2) + snapshot_len(4)

const LOG_UNI: u8 = 1;   // + u32 word_id            -> user_uni[word_id] += 1
const LOG_BI: u8 = 2;    // + u32 prev, u32 next     -> user_bi[(prev,next)] += 1
const LOG_GATE: u8 = 3;  // + 4*f64                 -> set gate_w

/// Encrypt the plaintext user-model bytes for the current Windows user (DPAPI,
/// no UI prompt). Falls back to plaintext if DPAPI is unavailable.
fn encode_user_db(plain: &[u8]) -> Vec<u8> {
    match dpapi::protect(plain) {
        Some(blob) => {
            let mut buf = Vec::with_capacity(4 + blob.len());
            buf.extend_from_slice(USER_DB_ENC_MAGIC);
            buf.extend_from_slice(&blob);
            buf
        }
        None => plain.to_vec(),
    }
}

/// Undo `encode_user_db`: PUDE -> DPAPI decrypt, PUDB (legacy) -> as-is.
fn decode_user_db(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() >= 4 && &data[..4] == USER_DB_ENC_MAGIC {
        dpapi::unprotect(&data[4..])
    } else {
        Some(data.to_vec())
    }
}

/// Windows DPAPI (CryptProtectData / CryptUnprotectData), default scope =
/// current user on this machine. Off-Windows it degrades to identity.
#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB {
                cbData: data.len() as u32,
                pbData: data.as_ptr() as *mut u8,
            };
            let mut out: CRYPT_INTEGER_BLOB = std::mem::zeroed();
            let ok = CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 || out.pbData.is_null() {
                return None;
            }
            let blob = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(blob)
        }
    }

    pub fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB {
                cbData: blob.len() as u32,
                pbData: blob.as_ptr() as *mut u8,
            };
            let mut out: CRYPT_INTEGER_BLOB = std::mem::zeroed();
            let ok = CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 || out.pbData.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(data)
        }
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }
    pub fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
        Some(blob.to_vec())
    }
}

/// Atomically replace `path` with `data`:
///   1. write to a pid-unique temp file in the SAME directory;
///   2. fsync it so the bytes are on disk before we expose them;
///   3. rename over the target (atomic within a directory).
/// The pid-unique name avoids colliding with a concurrent instance or with a
/// stale temp file left behind by a crashed run. Returns true on success.
fn atomic_write(path: &Path, data: &[u8]) -> bool {
    use std::io::Write as _;

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("user.db");
    let tmp = path.with_file_name(format!("{}.{}.tmp", file_name, std::process::id()));

    let mut f = match fs::File::create(&tmp) {
        Ok(f) => f,
        Err(_) => return false,
    };
    if f.write_all(data).is_err() || f.sync_all().is_err() {
        drop(f);
        let _ = fs::remove_file(&tmp);
        return false;
    }
    drop(f);

    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

// ---------------------------------------------------------------------------
// user-model migration (cross-machine) with a hidden digital signature
//
// user.db is DPAPI-bound to the current Windows user/machine, so it cannot be
// copied to another machine directly. `export_user_db` decrypts it into a
// portable, self-verifying file; `import_user_db` verifies the embedded
// signature and re-encrypts it for the local user. The signature is "hidden"
// in the sense that it is a fixed trailing field of the same single file (no
// separate .sig to manage): the user only ever sees one file.
//
// Signature = HMAC-SHA256(key, header || payload), key embedded in this binary.
// This gives tamper/corruption detection across machines. Because the key is a
// symmetric constant in the binary it can be extracted by reverse engineering,
// so this is integrity against accidental corruption and casual tampering, not
// a defense against a determined forger. (Documented in README.)

const USER_MIGRATE_MAGIC: &[u8; 4] = b"PUMG";
const USER_MIGRATE_VERSION: u16 = 1;
const USER_MIGRATE_HEADER: usize = 12; // magic(4)+ver(2)+flags(2)+len(4)
const USER_MIGRATE_SIG: usize = 32; // trailing hidden HMAC-SHA256
const USER_MIGRATE_KEY: [u8; 32] = [
    0xde, 0xd7, 0xec, 0xc0, 0xb0, 0x70, 0x2a, 0xf0, 0xbf, 0x99, 0xad, 0xde, 0xea, 0x91, 0xd7, 0xd1,
    0xf8, 0xa2, 0xf2, 0x68, 0x1a, 0xd7, 0x64, 0x03, 0xc5, 0xa7, 0x1d, 0xad, 0x9e, 0xc5, 0x19, 0xf5,
];

/// Self-contained SHA-256 (no external crate).
mod sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    pub fn digest(data: &[u8]) -> [u8; 32] {
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
        ];
        let mut msg = data.to_vec();
        let bit_len = (data.len() as u64) * 8;
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        let mut w = [0u32; 64];
        for chunk in msg.chunks_exact(64) {
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
                (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
            h[5] = h[5].wrapping_add(f);
            h[6] = h[6].wrapping_add(g);
            h[7] = h[7].wrapping_add(hh);
        }
        let mut out = [0u8; 32];
        for (i, v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

/// HMAC-SHA256.
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k.iter() {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let ih = sha256::digest(&inner);
    let mut outer = Vec::with_capacity(64 + 32);
    for b in k.iter() {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&ih);
    sha256::digest(&outer)
}

/// Constant-time byte comparison (avoid leaking signature match position).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Build a signed migration file from plaintext user.db bytes.
fn build_migrate_file(plain: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(USER_MIGRATE_HEADER + plain.len() + USER_MIGRATE_SIG);
    buf.extend_from_slice(USER_MIGRATE_MAGIC);
    buf.extend_from_slice(&USER_MIGRATE_VERSION.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&(plain.len() as u32).to_le_bytes());
    buf.extend_from_slice(plain);
    let sig = hmac_sha256(&USER_MIGRATE_KEY, &buf);
    buf.extend_from_slice(&sig);
    buf
}

/// Verify a migration file's hidden signature and return its payload.
fn parse_migrate_file(raw: &[u8]) -> Result<Vec<u8>, String> {
    if raw.len() < USER_MIGRATE_HEADER + USER_MIGRATE_SIG || &raw[..4] != USER_MIGRATE_MAGIC {
        return Err("迁移文件格式无效（缺少 PUMG 头）".into());
    }
    let ver = u16::from_le_bytes([raw[4], raw[5]]);
    if ver != USER_MIGRATE_VERSION {
        return Err(format!("不支持的迁移文件版本: {ver}"));
    }
    let payload_len = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
    let sig_start = USER_MIGRATE_HEADER
        .checked_add(payload_len)
        .ok_or_else(|| "迁移文件长度溢出".to_string())?;
    let end = sig_start
        .checked_add(USER_MIGRATE_SIG)
        .ok_or_else(|| "迁移文件长度溢出".to_string())?;
    if end != raw.len() {
        return Err("迁移文件长度与声明不符".into());
    }
    let stored = &raw[sig_start..end];
    let calc = hmac_sha256(&USER_MIGRATE_KEY, &raw[..sig_start]);
    if !ct_eq(stored, &calc) {
        return Err("数字签名校验失败：文件已损坏或被篡改".into());
    }
    let payload = &raw[USER_MIGRATE_HEADER..sig_start];
    if payload.len() < 8 || &payload[..4] != USER_DB_MAGIC {
        return Err("迁移文件载荷不是有效的用户数据".into());
    }
    Ok(payload.to_vec())
}

/// Export the local user db (DPAPI-wrapped) to a portable, signed migration file.
pub fn export_user_db(src: &Path, out: &Path) -> Result<(), String> {
    let raw = fs::read(src).map_err(|e| format!("read {:?}: {e}", src))?;
    let plain = decode_user_db(&raw)
        .ok_or_else(|| "user.db 无法解密（可能属于其他 Windows 用户或机器）".to_string())?;
    if plain.len() < 8 || &plain[..4] != USER_DB_MAGIC {
        return Err("user.db 内容无效，不是本程序的用户数据".into());
    }
    let bytes = build_migrate_file(&plain);
    if atomic_write(out, &bytes) {
        Ok(())
    } else {
        Err(format!("写入 {:?} 失败", out))
    }
}

/// Import a signed migration file: verify the hidden signature, then re-encrypt
/// the user model for the current Windows user/machine and write it to `dst`.
pub fn import_user_db(src: &Path, dst: &Path) -> Result<(), String> {
    let raw = fs::read(src).map_err(|e| format!("read {:?}: {e}", src))?;
    let plain = parse_migrate_file(&raw)?;
    // Rollback: keep the previous db as `*.db.bak` before overwriting.
    if dst.exists() {
        let bak = dst.with_extension("db.bak");
        let _ = fs::copy(dst, &bak);
    }
    let enc = encode_user_db(&plain);
    if atomic_write(dst, &enc) {
        Ok(())
    } else {
        Err(format!("写入 {:?} 失败", dst))
    }
}
// beam: classic keyed Viterbi keeps one best state per (position, word_id)

#[derive(Clone, Copy, Debug)]
pub struct Posting {
    pub word_off: u32,
    pub word_len: u16, // in utf16 code units
    pub freq: u32,
    pub word_id: u32,
    pub flags: u8,
}

pub struct Dict {
    pub syll: Vec<String>,
    child_first: Vec<u32>,
    child_count: Vec<u16>,
    post_first: Vec<u32>,
    post_count: Vec<u16>,
    #[allow(dead_code)]
    max_freq: Vec<u32>,
    child_syl: Vec<u16>,
    child_node: Vec<u32>,
    posts: Vec<Posting>,
    pool: Vec<u8>, // utf-16le words
    word_freq: Vec<u32>,
    // bigram: parallel arrays, prev ids ascending
    bi_prev_id: Vec<u32>,
    bi_prev_total: Vec<u32>,
    bi_first: Vec<u32>, // index into bi_pairs
    bi_pairs: Vec<(u32, u32)>, // (next_id, count)
}

const PRUNE_WORD_MODE: f32 = 1.61; // ln(5): skip subtree if max eff-freq < 5
const PRUNE_SENTENCE: f32 = 3.91; // ln(50): stricter pruning for sentence lattice
const PARTIAL_SENT_PEN: f64 = 3.0; // nats: predictive last-word completion

/// A language's syllable table, segmentation rules and fuzzy table.
///
/// The engine itself is language-agnostic: the dictionary, word lattice, Viterbi
/// decoding, edit-distance correction and user model are all keyed by abstract
/// syllable strings. Everything that is specific to one romanization lives here:
///
///   1. 音节表 (`is_input_byte`) — which raw bytes belong to the input alphabet;
///   2. 切分规则 (`segment`)      — how a raw keystroke stream is split into
///                                  syllable letters + hard boundaries;
///   3. 模糊表 (`fuzzy_variants`) — which syllables are "fuzzy" variants of
///                                  each other.
///
/// Mandarin pinyin is the shipped default (`PinyinPack`). A second language only
/// needs its own impl to reuse the whole stack — see `tests/language_pack_test.rs`
/// for Cantonese Jyutping as an integration test.
pub trait LanguagePack: Send + Sync {
    fn name(&self) -> &'static str;

    /// 音节表（输入字母表）。
    fn is_input_byte(&self, b: u8) -> bool;

    /// 切分规则：`(letters, bounds)`。`letters` 只含 `is_input_byte` 认可的
    /// 音节字母；`bounds` 是必须成词的硬边界（拼音里的撇号）在字母串里的位置。
    fn segment(&self, input: &str) -> (Vec<u8>, Vec<usize>);

    /// 模糊表：一个音节的所有模糊写法（不含自身）。
    fn fuzzy_variants(&self, syllable: &str) -> Vec<String>;
}

/// Mandarin pinyin — the default language pack.
pub struct PinyinPack;

fn split_syllable(s: &str) -> (&str, &str) {
    for ini in [
        "zh", "ch", "sh", "z", "c", "s", "n", "l", "r", "f", "h", "b", "p", "m", "d", "t", "g",
        "k", "j", "q", "x", "y", "w",
    ] {
        if s.starts_with(ini) {
            return (&s[..ini.len()], &s[ini.len()..]);
        }
    }
    ("", s)
}

impl LanguagePack for PinyinPack {
    fn name(&self) -> &'static str {
        "mandarin-pinyin"
    }

    fn is_input_byte(&self, b: u8) -> bool {
        matches!(b, b'a'..=b'z')
    }

    fn segment(&self, input: &str) -> (Vec<u8>, Vec<usize>) {
        let mut out = Vec::new();
        let mut bounds = Vec::new();
        for b in input.bytes() {
            match b {
                b'a'..=b'z' => out.push(b),
                b'\'' => {
                    if !out.is_empty() {
                        bounds.push(out.len());
                    }
                }
                _ => {}
            }
        }
        (out, bounds)
    }

    fn fuzzy_variants(&self, syllable: &str) -> Vec<String> {
        // 与 source/dictbuild/build_dict.py 的 FZ_INIT / FZ_FINAL 一致（构建期把
        // 这张表烘焙进词库；这里暴露同一张表的运行时版本）。
        let (head, rest) = split_syllable(syllable);
        let mut inits = vec![head.to_string()];
        match head {
            "zh" => inits.push("z".into()),
            "ch" => inits.push("c".into()),
            "sh" => inits.push("s".into()),
            "z" => inits.push("zh".into()),
            "c" => inits.push("ch".into()),
            "s" => inits.push("sh".into()),
            "n" => inits.push("l".into()),
            "l" => {
                inits.push("n".into());
                inits.push("r".into());
            }
            "r" => inits.push("l".into()),
            "f" => inits.push("h".into()),
            "h" => inits.push("f".into()),
            _ => {}
        }
        let mut finals = vec![rest.to_string()];
        let final_pairs: [(&str, &[&str]); 6] = [
            ("an", &["ang"]),
            ("ang", &["an"]),
            ("en", &["eng"]),
            ("eng", &["en"]),
            ("in", &["ing"]),
            ("ing", &["in"]),
        ];
        for (fin, alts) in final_pairs {
            if rest.ends_with(fin) {
                let base = &rest[..rest.len() - fin.len()];
                for a in alts {
                    finals.push(format!("{base}{a}"));
                }
            }
        }
        let mut out = Vec::new();
        for h in &inits {
            for f in &finals {
                let v = format!("{h}{f}");
                if v != syllable {
                    out.push(v);
                }
            }
        }
        out
    }
}

/// Cantonese Jyutping — a second language pack shipped as the reference
/// second-language implementation. Input alphabet = a-z plus tone digits 1-6;
/// segmentation drops the tone digits; fuzzy table = n/l and -n/-ng.
pub struct JyutpingPack;

impl LanguagePack for JyutpingPack {
    fn name(&self) -> &'static str {
        "cantonese-jyutping"
    }

    fn is_input_byte(&self, b: u8) -> bool {
        matches!(b, b'a'..=b'z' | b'1'..=b'6')
    }

    fn segment(&self, input: &str) -> (Vec<u8>, Vec<usize>) {
        let mut out = Vec::new();
        let mut bounds = Vec::new();
        for b in input.bytes() {
            match b {
                b'a'..=b'z' => out.push(b),
                b'1'..=b'6' => {} // tone digits are not part of the spelling
                b'\'' => {
                    if !out.is_empty() {
                        bounds.push(out.len());
                    }
                }
                _ => {}
            }
        }
        (out, bounds)
    }

    fn fuzzy_variants(&self, syllable: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(rest) = syllable.strip_prefix('n') {
            out.push(format!("l{rest}"));
        }
        if let Some(rest) = syllable.strip_prefix('l') {
            out.push(format!("n{rest}"));
        }
        if syllable.ends_with('n') {
            let base = &syllable[..syllable.len() - 1];
            out.push(format!("{base}ng"));
        } else if syllable.ends_with("ng") {
            let base = &syllable[..syllable.len() - 2];
            out.push(format!("{base}n"));
        }
        out
    }
}

/// Resolve a language name (a dict file stem, e.g. `pinyin` / `jyutping`) to its
/// language pack. A few friendly aliases are accepted. Returns `None` when the
/// name is not a language this build knows how to decode.
pub fn language_pack_by_name(name: &str) -> Option<Box<dyn LanguagePack + Send + Sync>> {
    match name.trim().to_ascii_lowercase().as_str() {
        "pinyin" | "mandarin" | "mandarin-pinyin" | "zh" => Some(Box::new(PinyinPack)),
        "jyutping" | "cantonese" | "cantonese-jyutping" | "yue" => Some(Box::new(JyutpingPack)),
        _ => None,
    }
}

pub struct Engine {
    dict: Dict,
    pack: Box<dyn LanguagePack + Send + Sync>,
    uni_total: f64,
    ln_eff: Vec<f32>, // ln(freq + K*n_user) per word_id
    max_ln: Vec<f32>, // per trie node: max ln_eff in subtree (computed)
    user_uni: Vec<u64>, // per word_id
    user_bi: std::collections::HashMap<(u32, u32), u64>,
    user_uni_total: u64,
    user_bi_total: std::collections::HashMap<u32, u64>,
    // --- MoE-style gating layer ---
    // score(w) = base(w) + Σ w_i * x_i(w); weights start at 0 so the Bayesian
    // MAP semantics is the default. Weights move only when the user overrides
    // the top candidate (pairwise preference learning).
    gate_w: [f64; N_GATE],
    last_wid: Option<u32>,
    // backoff pointer cache: (prev word id, bigram prev index or -1). Lets the
    // hot bigram lookups reuse one binary search across all successors of the
    // same context (sunpinyin-style "backoff pointer").
    bi_prev_cache: std::cell::Cell<(u32, i64)>,
}

pub const N_GATE: usize = 4;
const GATE_LR: f64 = 0.05;
const GATE_CLIP: f64 = 4.0;

#[derive(Clone, Debug)]
pub struct Item {
    pub text: String,
    pub text_u16: Vec<u16>,
    pub word_id: u32,
    pub partial: bool,
    pub score: f64,
    pub freq: u32,
    pub fuzzy: bool,
    pub is_sentence: bool,
}

#[derive(Clone, Debug)]
pub struct Sentence {
    pub words: Vec<(u32, String, Vec<u16>)>, // (word_id, text, utf16)
    pub score: f64,
}

impl Engine {
    // ---------------- loading ----------------

    pub fn load(bin_path: &Path) -> Result<Self, String> {
        Self::load_with_pack(bin_path, Box::new(PinyinPack))
    }

    /// Load a dictionary with an explicit language pack (e.g. a custom
    /// romanization other than Mandarin pinyin).
    pub fn load_with_pack(
        bin_path: &Path,
        pack: Box<dyn LanguagePack + Send + Sync>,
    ) -> Result<Self, String> {
        let data = fs::read(bin_path).map_err(|e| format!("read {:?}: {e}", bin_path))?;
        let dict = parse_dict(&data)?;
        Ok(Self::with_pack(dict, pack))
    }

    /// Load the base dictionary, then (if present) merge an extension
    /// dictionary on top of it. Extension word ids continue after the base
    /// ids, so base ids are unchanged and the user model stays compatible.
    /// A missing or unreadable extension is ignored (base still loads).
    pub fn load_with_ext(base_path: &Path, ext_path: &Path) -> Result<Self, String> {
        Self::load_with_ext_pack(base_path, ext_path, Box::new(PinyinPack))
    }

    /// Same as `load_with_ext`, but decode with an explicit language pack.
    pub fn load_with_ext_pack(
        base_path: &Path,
        ext_path: &Path,
        pack: Box<dyn LanguagePack + Send + Sync>,
    ) -> Result<Self, String> {
        let base_data = fs::read(base_path).map_err(|e| format!("read {:?}: {e}", base_path))?;
        let base = parse_dict(&base_data)?;
        let dict = if ext_path.exists() {
            let ext = fs::read(ext_path)
                .map_err(|e| format!("read {:?}: {e}", ext_path))
                .and_then(|data| parse_dict(&data));
            match ext {
                Ok(ext) => Dict::merge(base, ext),
                Err(e) => {
                    eprintln!("warning: ignoring extension dict {:?}: {}", ext_path, e);
                    base
                }
            }
        } else {
            base
        };
        Ok(Self::with_pack(dict, pack))
    }

    fn from_dict(dict: Dict) -> Self {
        Self::with_pack(dict, Box::new(PinyinPack))
    }

    fn with_pack(dict: Dict, pack: Box<dyn LanguagePack + Send + Sync>) -> Self {
        let uni_total: f64 = dict.word_freq.iter().map(|&f| f as f64).sum();
        let n = dict.word_freq.len();
        let mut eng = Engine {
            dict,
            pack,
            uni_total,
            ln_eff: vec![0.0; n],
            max_ln: Vec::new(),
            user_uni: vec![0; n],
            user_bi: Default::default(),
            user_uni_total: 0,
            user_bi_total: Default::default(),
            gate_w: [0.0; N_GATE],
            last_wid: None,
            bi_prev_cache: std::cell::Cell::new((0, -2)),
        };
        eng.recompute_ln_eff();
        eng.compute_max_ln();
        eng
    }

    /// Copy the user-model state (word counts, bigrams, gate weights, pending
    /// log) from `other` into self. Used by the two-stage dict load: `other` is
    /// the already-running base engine, `self` is the newly merged engine whose
    /// word ids are a superset (base ids unchanged), so the copy is positional.
    pub fn transfer_user_model_from(&mut self, other: &Engine) {
        let n = other.user_uni.len().min(self.user_uni.len());
        self.user_uni[..n].copy_from_slice(&other.user_uni[..n]);
        self.user_uni_total = other.user_uni_total;
        self.user_bi = other.user_bi.clone();
        self.user_bi_total = other.user_bi_total.clone();
        self.gate_w = other.gate_w;
        self.last_wid = other.last_wid;
        self.recompute_ln_eff();
        self.compute_max_ln();
    }

    /// Clear in-memory user-model state (used before reloading an imported model).
    pub fn clear_user_model(&mut self) {
        for v in self.user_uni.iter_mut() {
            *v = 0;
        }
        self.user_bi.clear();
        self.user_uni_total = 0;
        self.user_bi_total.clear();
        self.gate_w = [0.0; N_GATE];
        self.last_wid = None;
    }

    /// Reload the user model from disk, replacing the in-memory state.
    pub fn reload_user_model(&mut self, db_path: &Path) {
        self.clear_user_model();
        self.load_user_model(db_path);
    }

    pub fn load_user_model(&mut self, db_path: &Path) {
        if self.load_user_db(db_path) {
            self.recompute_ln_eff();
            return;
        }
        // Rollback: the primary file is corrupt/unreadable — recover from the
        // last good copy, then drop the corrupt primary so the next save
        // rewrites a fresh snapshot.
        let bak = db_path.with_extension("db.bak");
        if bak.exists() && self.load_user_db(&bak) {
            let _ = fs::remove_file(db_path);
            self.recompute_ln_eff();
            return;
        }
        // Neither primary nor backup is readable. Keep the primary aside as
        // `user.db.unreadable` so a fresh save cannot clobber it — a DPAPI blob
        // copied from another Windows user/machine can never be decrypted here,
        // and overwriting it would lose that data for good.
        if db_path.exists() {
            let _ = fs::rename(db_path, db_path.with_extension("db.unreadable"));
        }
        // One-time migration from the legacy three text files, then persist
        // in the new binary format and remove the legacy files.
        let dir = db_path.parent().unwrap_or_else(|| Path::new("."));
        self.load_user_model_legacy(
            &dir.join("user_uni.txt"),
            &dir.join("user_bi.txt"),
            &dir.join("user_gate.txt"),
        );
        self.recompute_ln_eff();
        if self.save_user_model(db_path) {
            let _ = fs::remove_file(dir.join("user_uni.txt"));
            let _ = fs::remove_file(dir.join("user_bi.txt"));
            let _ = fs::remove_file(dir.join("user_gate.txt"));
        }
    }

    /// Load the single binary user-model database. Returns false if absent or
    /// unreadable, so the caller can fall back to legacy files. A DPAPI-wrapped
    /// file ("PUDE") is decrypted first; plaintext "PUDB" files still load.
    fn load_user_db(&mut self, db_path: &Path) -> bool {
        let raw = match fs::read(db_path) {
            Ok(d) => d,
            Err(_) => return false,
        };
        // decrypt (PUDE -> PUDB); unknown/undecryptable content fails here
        let data = match decode_user_db(&raw) {
            Some(d) => d,
            None => return false,
        };
        if data.len() < 8 || &data[..4] != USER_DB_MAGIC {
            return false;
        }
        let mut c = Cur { b: &data, p: 4 };
        let Ok(ver) = c.u16() else { return false };
        let _flags = match c.u16() {
            Ok(v) => v,
            Err(_) => return false,
        };
        let (snapshot, deltas): (&[u8], &[u8]) = match ver {
            // v1: legacy snapshot-only (no delta log)
            1 => (&data[8..], &[]),
            // v2: [snapshot_len][snapshot][delta records]
            2 => {
                if data.len() < USER_DB_HEADER {
                    return false;
                }
                let Ok(snap_len_u32) = c.u32() else {
                    return false;
                };
                let snap_len = snap_len_u32 as usize;
                let Some(snap_end) = USER_DB_HEADER.checked_add(snap_len) else {
                    return false;
                };
                if snap_end > data.len() {
                    return false;
                }
                (&data[USER_DB_HEADER..snap_end], &data[snap_end..])
            }
            _ => return false,
        };
        if !self.parse_snapshot(snapshot) {
            return false;
        }
        self.replay_deltas(deltas);
        true
    }

    /// Parse a snapshot section (gate weights + unigram + bigram) into self.
    /// Returns false on any truncation instead of panicking.
    fn parse_snapshot(&mut self, bytes: &[u8]) -> bool {
        let mut c = Cur { b: bytes, p: 0 };
        match c.u32() {
            Ok(v) if v as usize == N_GATE => {}
            _ => return false,
        }
        let mut gate = [0.0f64; N_GATE];
        for g in gate.iter_mut() {
            let Ok(b8) = c.bytes(8) else { return false };
            *g = f64::from_le_bytes(b8.try_into().unwrap());
        }
        self.gate_w = gate;

        let Ok(n_uni_u32) = c.u32() else { return false };
        let n_uni = n_uni_u32 as usize;
        if n_uni > c.rem() / 12 {
            return false;
        }
        for _ in 0..n_uni {
            let (Ok(id), Ok(b8)) = (c.u32(), c.bytes(8)) else {
                return false;
            };
            let cnt = u64::from_le_bytes(b8.try_into().unwrap());
            if (id as usize) < self.user_uni.len() {
                self.user_uni_total += cnt;
                self.user_uni[id as usize] = cnt;
            }
        }
        let Ok(n_bi_u32) = c.u32() else { return false };
        let n_bi = n_bi_u32 as usize;
        if n_bi > c.rem() / 16 {
            return false;
        }
        for _ in 0..n_bi {
            let (Ok(a), Ok(b), Ok(b8)) = (c.u32(), c.u32(), c.bytes(8)) else {
                return false;
            };
            let cnt = u64::from_le_bytes(b8.try_into().unwrap());
            *self.user_bi.entry((a, b)).or_insert(0) += cnt;
            *self.user_bi_total.entry(a).or_insert(0) += cnt;
        }
        true
    }

    /// Replay appended delta records; a truncated trailing record (from a
    /// crash mid-append) is ignored.
    fn replay_deltas(&mut self, bytes: &[u8]) {
        let mut p = 0usize;
        while p < bytes.len() {
            let tag = bytes[p];
            p += 1;
            match tag {
                LOG_UNI => {
                    if p + 4 > bytes.len() {
                        break;
                    }
                    let id = u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap());
                    p += 4;
                    if (id as usize) < self.user_uni.len() {
                        self.user_uni_total += 1;
                        self.user_uni[id as usize] += 1;
                    }
                }
                LOG_BI => {
                    if p + 8 > bytes.len() {
                        break;
                    }
                    let a = u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap());
                    let b = u32::from_le_bytes(bytes[p + 4..p + 8].try_into().unwrap());
                    p += 8;
                    *self.user_bi.entry((a, b)).or_insert(0) += 1;
                    *self.user_bi_total.entry(a).or_insert(0) += 1;
                }
                LOG_GATE => {
                    if p + 8 * N_GATE > bytes.len() {
                        break;
                    }
                    let mut gate = [0.0f64; N_GATE];
                    for (i, g) in gate.iter_mut().enumerate() {
                        *g = f64::from_le_bytes(
                            bytes[p + i * 8..p + i * 8 + 8].try_into().unwrap(),
                        );
                    }
                    p += 8 * N_GATE;
                    self.gate_w = gate;
                }
                _ => break, // unknown tag / partial record
            }
        }
    }

    fn load_user_model_legacy(&mut self, uni_path: &Path, bi_path: &Path, gate_path: &Path) {
        if let Ok(s) = fs::read_to_string(uni_path) {
            for line in s.lines() {
                let mut it = line.split('\t');
                if let (Some(id), Some(cnt)) = (it.next(), it.next()) {
                    if let (Ok(id), Ok(cnt)) = (id.parse::<u32>(), cnt.parse::<u64>()) {
                        if (id as usize) < self.user_uni.len() {
                            self.user_uni_total += cnt;
                            self.user_uni[id as usize] = cnt;
                        }
                    }
                }
            }
        }
        if let Ok(s) = fs::read_to_string(bi_path) {
            for line in s.lines() {
                let mut it = line.split('\t');
                if let (Some(a), Some(b), Some(c)) = (it.next(), it.next(), it.next()) {
                    if let (Ok(a), Ok(b), Ok(c)) =
                        (a.parse::<u32>(), b.parse::<u32>(), c.parse::<u64>())
                    {
                        *self.user_bi.entry((a, b)).or_insert(0) += c;
                        *self.user_bi_total.entry(a).or_insert(0) += c;
                    }
                }
            }
        }
        if let Ok(s) = fs::read_to_string(gate_path) {
            for (i, line) in s.lines().take(N_GATE).enumerate() {
                if let Ok(v) = line.trim().parse::<f64>() {
                    self.gate_w[i] = v;
                }
            }
        }
    }

    /// Read-only view of gate weights (for tests/telemetry).
    pub fn gate_weights(&self) -> [f64; N_GATE] {
        self.gate_w
    }

    /// Full diagnostic dump for one query: segmentation, candidate score
    /// breakdown (base + gate contribution + flags), gate weights, timing.
    pub fn explain(&self, letters: &str, max_items: usize) -> String {
        let t0 = std::time::Instant::now();
        let mut out = String::new();
        out.push_str(&format!("input: {}\n", letters));

        // segmentation of the best sentence
        if let Some(sent) = self.decode_best(letters) {
            let segs: Vec<&str> = sent.words.iter().map(|w| w.1.as_str()).collect();
            out.push_str(&format!("segmentation: {}\n", segs.join(" | ")));
        } else {
            out.push_str("segmentation: (none)\n");
        }

        let w = self.gate_w;
        out.push_str(&format!(
            "gate: ctx={:.3} len={:.3} user={:.3} repeat={:.3}\n",
            w[0], w[1], w[2], w[3]
        ));
        out.push_str(&format!(
            "lm: lambda={:.2} beam={} k_uni={:.1} k_bi={:.1} (user_uni_total={})\n",
            bigram_lambda(),
            beam_width(),
            self.k_uni(),
            self.k_bi(),
            self.user_uni_total
        ));

        let items = self.suggest(letters, max_items);
        out.push_str(&format!("candidates ({}):\n", items.len()));
        let lnz = self.ln_z();
        for (i, it) in items.iter().enumerate() {
            let kind = if it.is_sentence {
                "sentence"
            } else if it.partial {
                "partial"
            } else {
                "word"
            };
            out.push_str(&format!(
                "  {}. {} [score {:.2} freq {} fuzzy {} kind {} wid {}]\n",
                i + 1,
                it.text,
                it.score,
                it.freq,
                it.fuzzy,
                kind,
                it.word_id
            ));
            if i < 5 && !it.is_sentence {
                let x = self.gate_features(it.word_id, it.text_u16.len());
                let uni = self.ln_eff[it.word_id as usize] as f64 - lnz;
                out.push_str(&format!(
                    "     uni={:.2} gate=[ctx {:.2} | len {:.2} | user {:.2} | repeat {:.2}] dot={:.2}\n",
                    uni,
                    w[0] * x[0],
                    w[1] * x[1],
                    w[2] * x[2],
                    w[3] * x[3],
                    self.gate_dot(&x)
                ));
            }
        }
        out.push_str(&format!("time: {} us\n", t0.elapsed().as_micros()));
        out
    }

    pub fn save_user_model(&mut self, db_path: &Path) -> bool {
        // Rollback: keep the previous good version before mutating the file.
        if db_path.exists() {
            let bak = db_path.with_extension("db.bak");
            let _ = fs::copy(db_path, &bak);
        }
        // DPAPI blobs cannot be appended to, so every save writes a fresh
        // snapshot (the current state) and encrypts the whole file.
        let snapshot = self.serialize_snapshot();
        let plain = self.build_file(&snapshot, &[]);
        let bytes = encode_user_db(&plain);
        atomic_write(db_path, &bytes)
    }

    fn serialize_snapshot(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(1024);
        buf.extend_from_slice(&(N_GATE as u32).to_le_bytes());
        for w in self.gate_w.iter() {
            buf.extend_from_slice(&w.to_le_bytes());
        }

        let uni: Vec<(u32, u64)> = self
            .user_uni
            .iter()
            .enumerate()
            .filter(|(_, &c)| c > 0)
            .map(|(id, &c)| (id as u32, c))
            .collect();
        buf.extend_from_slice(&(uni.len() as u32).to_le_bytes());
        for (id, c) in uni {
            buf.extend_from_slice(&id.to_le_bytes());
            buf.extend_from_slice(&c.to_le_bytes());
        }

        let mut pairs: Vec<(&(u32, u32), &u64)> = self.user_bi.iter().collect();
        pairs.sort_by_key(|(k, _)| **k);
        buf.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
        for ((a, b), c) in pairs {
            buf.extend_from_slice(&a.to_le_bytes());
            buf.extend_from_slice(&b.to_le_bytes());
            buf.extend_from_slice(&c.to_le_bytes());
        }
        buf
    }

    fn build_file(&self, snapshot: &[u8], deltas: &[u8]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(USER_DB_HEADER + snapshot.len() + deltas.len());
        buf.extend_from_slice(USER_DB_MAGIC);
        buf.extend_from_slice(&USER_DB_VERSION.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(snapshot.len() as u32).to_le_bytes());
        buf.extend_from_slice(snapshot);
        buf.extend_from_slice(deltas);
        buf
    }

    pub fn learn(&mut self, words: &[(u32, String, Vec<u16>)]) {
        for i in 0..words.len() {
            let wid = words[i].0;
            self.user_uni_total += 1;
            self.user_uni[wid as usize] += 1;
            if i + 1 < words.len() {
                let wid2 = words[i + 1].0;
                *self.user_bi.entry((wid, wid2)).or_insert(0) += 1;
                *self.user_bi_total.entry(wid).or_insert(0) += 1;
            }
        }
        self.recompute_ln_eff();
        self.compute_max_ln();
    }

    fn compute_max_ln(&mut self) {
        // BFS order guarantees child index > parent index; reverse pass works.
        let n_nodes = self.dict.child_first.len();
        let mut max_ln = vec![f32::NEG_INFINITY; n_nodes];
        for i in (0..n_nodes).rev() {
            let mut m = f32::NEG_INFINITY;
            let a = self.dict.post_first[i] as usize;
            let n = self.dict.post_count[i] as usize;
            for k in a..a + n {
                let v = self.ln_eff[self.dict.posts[k].word_id as usize];
                if v > m {
                    m = v;
                }
            }
            let ca = self.dict.child_first[i] as usize;
            let cn = self.dict.child_count[i] as usize;
            for k in ca..ca + cn {
                let v = max_ln[self.dict.child_node[k] as usize];
                if v > m {
                    m = v;
                }
            }
            max_ln[i] = m;
        }
        self.max_ln = max_ln;
    }

    /// MoE-style gate: features for one candidate.
    /// x0 context-expert : bigram gain over unigram given last committed word
    /// x1 length-expert  : longer (more specific) words
    /// x2 user-expert    : pure user-history strength (log scale)
    /// x3 repeat-expert  : same word as last commit
    fn gate_features(&self, wid: u32, len: usize) -> [f64; N_GATE] {
        let lnz = self.ln_z();
        let uni = self.ln_eff[wid as usize] as f64 - lnz;
        let mut x = [0.0; N_GATE];
        x[0] = match self.last_wid {
            Some(w1) => {
                // soft signal from the λ-interpolated bigram (no hard backoff):
                // unseen pairs fall back smoothly toward the unigram prior
                self.bigram_logp(w1, wid, lnz) - uni
            }
            None => 0.0,
        };
        x[1] = (len as f64 - 1.0) * 0.2;
        x[2] = (1.0 + self.user_uni[wid as usize] as f64).ln();
        x[3] = if self.last_wid == Some(wid) { 1.0 } else { 0.0 };
        x
    }

    fn gate_dot(&self, x: &[f64; N_GATE]) -> f64 {
        let mut acc = 0.0;
        for i in 0..N_GATE {
            acc += self.gate_w[i] * x[i];
        }
        acc
    }

    /// Online pairwise preference learning (RankNet-style).
    /// Called with the candidate list AS SHOWN and the index the user picked.
    /// Moving weights only when the user overrides the model's #1 keeps the
    /// Bayesian ranking stable by default.
    /// Returns Some((before, after, chosen_wid, top_wid)) when a pairwise gate
    /// update was applied; None when the commit agreed with the model.
    pub fn learn_selection(
        &mut self,
        items: &[Item],
        chosen: usize,
    ) -> Option<([f64; N_GATE], [f64; N_GATE], u32, u32)> {
        if chosen >= items.len() {
            return None;
        }
        // unigram pseudo-count for the chosen word
        let chosen_item = &items[chosen];
        self.learn(&[(chosen_item.word_id, chosen_item.text.clone(), chosen_item.text_u16.clone())]);

        // Pairwise update against the model's top WORD candidate.
        // Sentence posteriors live on a different scale than word scores, so
        // comparisons are word-vs-word only; committing the sentence itself
        // carries no correction signal (it agreed with the model).
        if !chosen_item.is_sentence {
            if let Some(t) = items.iter().position(|i| !i.is_sentence) {
                if chosen != t {
                    let before = self.gate_w;
                    let top_item = &items[t];
                    let (xc, xt) = (
                        self.gate_features(chosen_item.word_id, chosen_item.text_u16.len()),
                        self.gate_features(top_item.word_id, top_item.text_u16.len()),
                    );
                    // consistent base on both sides: corpus+user prior in nats
                    let lnz = self.ln_z();
                    let base_c = self.ln_eff[chosen_item.word_id as usize] as f64 - lnz;
                    let base_t = self.ln_eff[top_item.word_id as usize] as f64 - lnz;
                    let sc = base_c + self.gate_dot(&xc);
                    let stt = base_t + self.gate_dot(&xt);
                    let p = 1.0 / (1.0 + (-(sc - stt)).exp());
                    let grad = 1.0 - p; // want sc > stt
                    for i in 0..N_GATE {
                        let d = xc[i] - xt[i];
                        self.gate_w[i] =
                            (self.gate_w[i] + GATE_LR * grad * d).clamp(-GATE_CLIP, GATE_CLIP);
                    }
                    let after = self.gate_w;
                    return Some((before, after, chosen_item.word_id, top_item.word_id));
                }
            }
        }
        self.last_wid = Some(chosen_item.word_id);
        None
    }

    /// Adaptive unigram pseudo-count weight (CICHistory-style): the user model
    /// earns more weight as the user's history volume grows.
    fn k_uni(&self) -> f64 {
        let n = self.user_uni_total as f64;
        USER_K_UNI_BASE + (USER_K_UNI_MAX - USER_K_UNI_BASE) * (n / (n + USER_K_HALF))
    }

    /// Adaptive bigram pseudo-count weight.
    fn k_bi(&self) -> f64 {
        let n = self.user_uni_total as f64;
        USER_K_BI_BASE + (USER_K_BI_MAX - USER_K_BI_BASE) * (n / (n + USER_K_HALF))
    }

    fn recompute_ln_eff(&mut self) {
        let k = self.k_uni();
        for w in 0..self.ln_eff.len() {
            let eff = self.dict.word_freq[w] as f64 + k * self.user_uni[w] as f64;
            self.ln_eff[w] = eff.max(1e-9).ln() as f32;
        }
    }

    fn ln_z(&self) -> f64 {
        (self.uni_total + self.k_uni() * self.user_uni_total as f64).ln()
    }

    // ---------------- text helpers ----------------

    pub fn word_utf16(&self, p: &Posting) -> Vec<u16> {
        let off = p.word_off as usize; // byte offset into pool
        let n = p.word_len as usize * 2; // utf-16le: 2 bytes per code unit
        let bytes = &self.dict.pool[off..off + n];
        bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect()
    }

    pub fn word_string(&self, p: &Posting) -> String {
        let u = self.word_utf16(p);
        String::from_utf16_lossy(&u)
    }

    fn item_from_post(&self, p: &Posting, partial: bool, fuzzy_pen: f64) -> Item {
        let u16s = self.word_utf16(p);
        let score = self.ln_eff[p.word_id as usize] as f64
            - if p.flags & FLAG_FUZZY != 0 { fuzzy_pen } else { 0.0 };
        Item {
            text: String::from_utf16_lossy(&u16s),
            text_u16: u16s,
            word_id: p.word_id,
            partial,
            score,
            freq: p.freq,
            fuzzy: p.flags & FLAG_FUZZY != 0,
            is_sentence: false,
        }
    }

    // ---------------- trie queries ----------------

    fn children_pruned(
        &self,
        node: u32,
        min_ln: f32,
    ) -> impl Iterator<Item = (u16, u32)> + '_ {
        let a = self.dict.child_first[node as usize] as usize;
        let n = self.dict.child_count[node as usize] as usize;
        (a..a + n)
            .map(move |i| (self.dict.child_syl[i], self.dict.child_node[i]))
            .filter(move |&(_, ch)| self.max_ln[ch as usize] >= min_ln)
    }

    fn node_posts_dual(
        &self,
        node: u32,
        cap_exact: usize,
        cap_fuzzy: usize,
    ) -> Vec<Posting> {
        // posts are freq-desc sorted; keep the strongest exact and fuzzy ones
        // separately so high-freq fuzzy variants cannot crowd out exact words.
        let mut ex = Vec::new();
        let mut fz = Vec::new();
        for &p in self.node_posts(node) {
            if p.flags & FLAG_FUZZY != 0 {
                if fz.len() < cap_fuzzy {
                    fz.push(p);
                }
            } else if ex.len() < cap_exact {
                ex.push(p);
            }
        }
        ex.extend(fz);
        ex
    }

    fn node_posts(&self, node: u32) -> &[Posting] {
        let a = self.dict.post_first[node as usize] as usize;
        let n = self.dict.post_count[node as usize] as usize;
        &self.dict.posts[a..a + n]
    }

    fn syl_bytes(&self, syl_id: u16) -> &[u8] {
        self.dict.syll[syl_id as usize].as_bytes()
    }

    fn crosses_boundary(bounds: &[usize], start: usize, end: usize) -> bool {
        // strict interior boundary
        bounds.iter().any(|&b| b > start && b < end)
    }

    /// Word-mode candidates: words matching the keystroke prefix from position 0.
    /// Collects scored posting refs first, materializes strings only for top-k.
    pub fn word_candidates(&self, letters: &str, k: usize) -> Vec<Item> {
        let (letters, bounds) = self.pack.segment(letters);
        if letters.is_empty() {
            return vec![];
        }
        let mut raw: Vec<(f64, bool, Posting)> = Vec::new();
        let mut seen_wid: std::collections::HashMap<u32, usize> = Default::default();
        // 1) exact pass: exact syllables, fuzzy postings and partial completions
        self.walk_word_candidates(&letters, &bounds, false, 0, &mut raw, &mut seen_wid);
        // 2) typo-correction pass: only when the exact pass found few solid
        //    candidates and the input is word-length (sentence-level correction
        //    is a separate, later feature).
        let exact_full = raw.iter().filter(|(_, partial, _)| !*partial).count();
        if exact_full < EDIT_MIN_EXACT
            && letters.len() >= 2
            && letters.len() <= EDIT_MAX_LEN
            && edit_total_budget() > 0.0
        {
            self.walk_word_candidates(
                &letters,
                &bounds,
                true,
                EDIT_MAX_POPS,
                &mut raw,
                &mut seen_wid,
            );
        }
        raw.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        if std::env::var("IME_DEBUG").is_ok() {
            for (sc, pt, pp) in raw.iter().take(5) {
                eprintln!("RAW top: {:.2} partial={} {} (wid {})", sc, pt, self.word_string(pp), pp.word_id);
            }
        }
        let mut out = Vec::with_capacity(k);
        let mut seen_text = std::collections::HashSet::new();
        for (score, partial, p) in raw.into_iter().take(k * 2) {
            let mut it = self.item_from_post(&p, partial, 0.0);
            it.score = score;
            if seen_text.insert(it.text.clone()) {
                out.push(it);
            }
            if out.len() >= k {
                break;
            }
        }
        out
    }

    /// Trie walk collecting word candidates. `allow_edit` turns on the bounded
    /// edit-distance (typo) arcs; `max_pops` (0 = unlimited) hard-bounds the
    /// number of expanded nodes.
    #[allow(clippy::too_many_arguments)]
    fn walk_word_candidates(
        &self,
        letters: &[u8],
        bounds: &[usize],
        allow_edit: bool,
        max_pops: usize,
        raw: &mut Vec<(f64, bool, Posting)>,
        seen_wid: &mut std::collections::HashMap<u32, usize>,
    ) {
        const PER_NODE_CAP: usize = 48;
        const PARTIAL_PENALTY: f64 = 6.0; // predictive completions rank below exact
        const FUZZY_CROSS_PENALTY: f64 = 1.5; // fuzzy reading likely crosses a stated boundary
        let align_bonus = if bounds.is_empty() { 0.0 } else { 4.0 };
        let has_bounds = !bounds.is_empty();
        let n_bounds_in = |a: usize, b: usize| bounds.iter().filter(|&&x| x > a && x < b).count();
        let edit_budget_total = edit_total_budget();
        let edit_pen = edit_penalty();
        // Best-first (Dijkstra-like) over accumulated edit cost, so the exact
        // paths and cheap corrections are explored before expensive guesses.
        let mut stack: std::collections::BinaryHeap<WState> =
            std::collections::BinaryHeap::new();
        stack.push(WState { edits: 0.0, node: 0, i: 0, aligned: 0 });
        // best (lowest) edit cost per (node, position): never re-expand the same
        // trie node through a costlier edit path
        let mut seen_state: std::collections::HashMap<(u32, usize), f64> = Default::default();
        seen_state.insert((0, 0), 0.0);
        let mut pops = 0usize;
        while let Some(WState { edits, node, i, aligned }) = stack.pop() {
            pops += 1;
            if max_pops != 0 && pops > max_pops {
                break; // safety bound; the heap pops the least useful states last
            }
            let edit_pen_here = edit_pen * edits;
            let edit_base_here = if edits > 0.0 { EDIT_BASE_PENALTY } else { 0.0 };
            if i == letters.len() {
                let aligned_full = aligned == n_bounds_in(0, i);
                for p in self.node_posts_dual(node, PER_NODE_CAP, PER_NODE_CAP / 2) {
                    let fuzzy = p.flags & FLAG_FUZZY != 0;
                    let mut d = 0.0;
                    if fuzzy {
                        d -= FUZZY_PENALTY;
                        if has_bounds {
                            d -= FUZZY_CROSS_PENALTY;
                        }
                    } else if aligned_full {
                        d += align_bonus;
                    }
                    d -= edit_pen_here + edit_base_here;
                    let x = self.gate_features(p.word_id, p.word_len as usize);
                    let score = self.ln_eff[p.word_id as usize] as f64 + d + self.gate_dot(&x);
                    self.push_post(raw, seen_wid, p, false, score);
                }
                // one-level lookahead: words extending the typed prefix
                for (_s, ch) in self.children_pruned(node, PRUNE_WORD_MODE) {
                    for p in self.node_posts_dual(ch, PER_NODE_CAP / 2, PER_NODE_CAP / 4) {
                        let fuzzy = p.flags & FLAG_FUZZY != 0;
                        let mut d = -PARTIAL_PENALTY - edit_pen_here - edit_base_here;
                        if fuzzy {
                            d -= FUZZY_PENALTY;
                        }
                        let x = self.gate_features(p.word_id, p.word_len as usize);
                        let score = self.ln_eff[p.word_id as usize] as f64 + d + self.gate_dot(&x);
                        self.push_post(raw, seen_wid, p, true, score);
                    }
                }
            } else {
                let rem = &letters[i..];
                for (syl_id, ch) in self.children_pruned(node, PRUNE_WORD_MODE) {
                    let sb = self.syl_bytes(syl_id);
                    if sb.len() <= rem.len() && &rem[..sb.len()] == sb {
                        let j = i + sb.len();
                        if !Self::crosses_boundary(bounds, i, j) {
                            let key = (ch, j);
                            if seen_state.get(&key).map_or(true, |&b| edits < b) {
                                seen_state.insert(key, edits);
                                let al = aligned + bounds.iter().filter(|&&b| b == j).count();
                                stack.push(WState { edits, node: ch, i: j, aligned: al });
                            }
                        }
                    } else if rem.len() < sb.len() && sb.starts_with(rem) {
                        // partial last syllable; must not cross a boundary either
                        if !Self::crosses_boundary(bounds, i, letters.len()) {
                            let aligned_full = aligned == n_bounds_in(0, i);
                            for p in self.node_posts_dual(ch, PER_NODE_CAP / 2, PER_NODE_CAP / 4) {
                                let fuzzy = p.flags & FLAG_FUZZY != 0;
                                let mut d = -PARTIAL_PENALTY - edit_pen_here - edit_base_here;
                                if fuzzy {
                                    d -= FUZZY_PENALTY;
                                    if has_bounds {
                                        d -= FUZZY_CROSS_PENALTY;
                                    }
                                } else if aligned_full {
                                    d += align_bonus;
                                }
                                let x = self.gate_features(p.word_id, p.word_len as usize);
                                let score =
                                    self.ln_eff[p.word_id as usize] as f64 + d + self.gate_dot(&x);
                                self.push_post(raw, seen_wid, p, true, score);
                            }
                        }
                    } else if allow_edit && edit_budget_total - edits > 0.0 {
                        // typo correction: bounded edit-distance match of this
                        // syllable against the typed prefix (adjacency-weighted)
                        if let Some((cost, consumed)) =
                            syllable_edit_match(rem, sb, edit_budget_total - edits)
                        {
                            let j = i + consumed;
                            if !Self::crosses_boundary(bounds, i, j) {
                                let ne = edits + cost;
                                let key = (ch, j);
                                if seen_state.get(&key).map_or(true, |&b| ne < b) {
                                    seen_state.insert(key, ne);
                                    let al = aligned + bounds.iter().filter(|&&b| b == j).count();
                                    stack.push(WState { edits: ne, node: ch, i: j, aligned: al });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn push_post(
        &self,
        raw: &mut Vec<(f64, bool, Posting)>,
        seen_wid: &mut std::collections::HashMap<u32, usize>,
        p: Posting,
        partial: bool,
        score: f64,
    ) {
        let _ = partial;
        match seen_wid.get(&p.word_id) {
            Some(&i) => {
                if score > raw[i].0 {
                    raw[i] = (score, partial, p);
                }
            }
            None => {
                seen_wid.insert(p.word_id, raw.len());
                raw.push((score, partial, p));
            }
        }
    }

    /// Build the word lattice: arcs[start] = list of (end, posting, partial)
    fn build_lattice(
        &self,
        letters: &[u8],
        bounds: &[usize],
    ) -> Vec<Vec<(usize, Posting, bool, bool)>> {
        let l = letters.len();
        const ARC_CAP: usize = 384;
        const LOOKAHEAD_CAP: usize = 64;
        let n_bounds_in = |a: usize, b: usize| bounds.iter().filter(|&&x| x > a && x < b).count();
        let mut arcs: Vec<Vec<(usize, Posting, bool, bool)>> = vec![Vec::new(); l + 1]; // (end, post, partial, aligned)
        for start in 0..l {
            let mut stack: Vec<(u32, usize, usize)> = vec![(0, start, 0)]; // (node, i, aligned)
            while let Some((node, i, aligned)) = stack.pop() {
                let rem = &letters[i..];
                for (syl_id, ch) in self.children_pruned(node, PRUNE_SENTENCE) {
                    let sb = self.syl_bytes(syl_id);
                    if sb.len() <= rem.len() && &rem[..sb.len()] == sb {
                        let j = i + sb.len();
                        if Self::crosses_boundary(bounds, i, j) {
                            continue; // hard boundary inside a word: forbidden
                        }
                        let al = aligned + bounds.iter().filter(|&&b| b == j).count();
                        let full_align = al == n_bounds_in(start, j);
                        for p in self.node_posts_dual(ch, ARC_CAP, ARC_CAP / 5) {
                            arcs[start].push((j, p, false, full_align));
                        }
                        stack.push((ch, j, al));
                    } else if rem.len() < sb.len() && sb.starts_with(rem) {
                        // partial syllable: only valid when it ends the input,
                        // and must not cross a hard boundary
                        if i + rem.len() == l && !Self::crosses_boundary(bounds, i, l) {
                            let full_align = aligned == n_bounds_in(start, l);
                            for p in self.node_posts_dual(ch, LOOKAHEAD_CAP, LOOKAHEAD_CAP / 4) {
                                arcs[start].push((l, p, true, full_align));
                            }
                        }
                    }
                }
            }
            if arcs[start].len() > ARC_CAP {
                arcs[start].sort_by(|a, b| b.1.freq.cmp(&a.1.freq));
                arcs[start].truncate(ARC_CAP);
            }
        }
        arcs
    }

    /// Bayesian MAP sentence decoding (Viterbi).
    pub fn decode_best(&self, letters: &str) -> Option<Sentence> {
        self.decode_kbest(letters, 1).into_iter().next()
    }

    pub fn decode_kbest(&self, letters: &str, kbest: usize) -> Vec<Sentence> {
        let (letters, bounds) = self.pack.segment(letters);
        if letters.is_empty() {
            return vec![];
        }
        let l = letters.len();
        let arcs = self.build_lattice(&letters, &bounds);

        // Classic keyed Viterbi: one best state per (position, last_word_id).
        // Backpointers reference keys, not mutable slot indices, so they can
        // never go stale.
        #[derive(Clone)]
        struct VState {
            score: f64,
            back: (usize, i64), // (prev position, prev last_wid, -1 = start)
            arc: usize,
        }
        let mut states: std::collections::HashMap<(usize, i64), VState> = Default::default();
        states.insert((0, -1), VState { score: 0.0, back: (0, -1), arc: 0 });

        // positions to process in ascending order
        let mut pos_states: Vec<Vec<i64>> = vec![Vec::new(); l + 1];
        pos_states[0].push(-1);

        let ln_z = self.ln_z();
        let beam = beam_width();
        for pos in 0..l {
            let mut wids = std::mem::take(&mut pos_states[pos]);
            // Beam pruning: expand only the strongest states at each position.
            // A pruned state never generated a successor, so dropping it cannot
            // dangle any backpointer.
            if wids.len() > beam {
                wids.sort_by(|a, b| {
                    let sa = states.get(&(pos, *a)).map_or(f64::NEG_INFINITY, |s| s.score);
                    let sb = states.get(&(pos, *b)).map_or(f64::NEG_INFINITY, |s| s.score);
                    sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
                });
                for &dead in wids.iter().skip(beam) {
                    states.remove(&(pos, dead));
                }
                wids.truncate(beam);
            }
            for last_wid in wids {
                let key = (pos, last_wid);
                let st = match states.get(&key) {
                    Some(s) => s.clone(),
                    None => continue,
                };
                for (ai, &(end, ref p, partial, _aligned)) in arcs[pos].iter().enumerate() {
                    let w2 = p.word_id;
                    let logp = if last_wid < 0 {
                        self.ln_eff[w2 as usize] as f64 - ln_z
                    } else {
                        self.bigram_logp(last_wid as u32, w2, ln_z)
                    };
                    let fuzzy_pen = if p.flags & FLAG_FUZZY != 0 { FUZZY_PENALTY } else { 0.0 };
                    // predictive completion of an unfinished last syllable must
                    // lose to exact matches unless it is far more probable
                    let partial_pen = if partial { PARTIAL_SENT_PEN } else { 0.0 };
                    let score = st.score + logp - fuzzy_pen - partial_pen;
                    let nkey = (end, w2 as i64);
                    let better = match states.get(&nkey) {
                        Some(old) => score > old.score,
                        None => true,
                    };
                    if better {
                        let is_new = !states.contains_key(&nkey);
                        states.insert(
                            nkey,
                            VState { score, back: (pos, last_wid), arc: ai },
                        );
                        if is_new {
                            pos_states[end].push(w2 as i64);
                        }
                    }
                }
            }
        }

        // collect best states at position l, sort by score
        let finals: Vec<(i64, f64)> = states
            .iter()
            .filter(|((p, _), _)| *p == l)
            .map(|((_, w), s)| (*w, s.score))
            .collect();
        let mut finals = finals;
        finals.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());

        let mut out = Vec::new();
        for &(wid, score) in finals.iter().take(kbest) {
            let mut words_rev = Vec::new();
            let mut pos = l;
            let mut cur_wid = wid;
            loop {
                let st = match states.get(&(pos, cur_wid)) {
                    Some(s) => s.clone(),
                    None => break,
                };
                let p = arcs[st.back.0][st.arc].1.clone();
                let text_u16 = self.word_utf16(&p);
                let text = String::from_utf16_lossy(&text_u16);
                words_rev.push((p.word_id, text, text_u16));
                if st.back.1 < 0 {
                    break;
                }
                pos = st.back.0;
                cur_wid = st.back.1;
            }
            words_rev.reverse();
            out.push(Sentence { words: words_rev, score });
        }
        out
    }

    /// λ-interpolated bigram log-probability (Jelinek-Mercer, no hard backoff):
    ///   P(w2|w1) = λ·c12/c1 + (1-λ)·P_uni(w2)   when the context has mass,
    ///   P(w2|w1) = P_uni(w2)                     otherwise.
    fn bigram_logp(&self, w1: u32, w2: u32, ln_z: f64) -> f64 {
        let (c12_corpus, c1_corpus) = self.bigram_pair_and_total(w1, w2);
        let kbi = self.k_bi();
        let c12_user = *self.user_bi.get(&(w1, w2)).unwrap_or(&0) as f64;
        let c1_user = *self.user_bi_total.get(&w1).unwrap_or(&0) as f64;
        let c12 = c12_corpus as f64 + kbi * c12_user;
        let c1 = c1_corpus as f64 + kbi * c1_user;
        let p_uni2 = (self.ln_eff[w2 as usize] as f64 - ln_z).exp();
        if c1 > 0.0 {
            let lambda = bigram_lambda();
            let p = lambda * (c12 / c1) + (1.0 - lambda) * p_uni2;
            p.max(1e-12).ln()
        } else {
            p_uni2.max(1e-12).ln()
        }
    }

    /// One prev-index lookup yields both the pair count and the context total,
    /// saving one binary search per bigram evaluation.
    fn bigram_pair_and_total(&self, w1: u32, w2: u32) -> (u32, u32) {
        if let Some(i) = self.bigram_prev_index(w1) {
            let total = self.dict.bi_prev_total[i];
            let a = self.dict.bi_first[i] as usize;
            let b = if i + 1 < self.dict.bi_first.len() {
                self.dict.bi_first[i + 1] as usize
            } else {
                self.dict.bi_pairs.len()
            };
            for &(nid, cnt) in &self.dict.bi_pairs[a..b] {
                if nid == w2 {
                    return (cnt, total);
                }
            }
            return (0, total);
        }
        (0, 0)
    }

    fn bigram_prev_index(&self, w1: u32) -> Option<usize> {
        let (cw, ci) = self.bi_prev_cache.get();
        if ci != -2 && cw == w1 {
            return if ci >= 0 { Some(ci as usize) } else { None };
        }
        let idx = self.dict.bi_prev_id.binary_search(&w1).ok();
        self.bi_prev_cache
            .set((w1, match idx { Some(i) => i as i64, None => -1 }));
        idx
    }

    // ---------------- suggestion ----------------

    /// Unified suggestion: [0] best sentence, then word candidates (deduped).
    pub fn suggest(&self, letters: &str, max_items: usize) -> Vec<Item> {
        let mut out: Vec<Item> = Vec::new();
        if let Some(s) = self.decode_best(letters) {
            if !s.words.is_empty() {
                let mut text_u16 = Vec::new();
                for (_, _, u) in &s.words {
                    text_u16.extend_from_slice(u);
                }
                out.push(Item {
                    text: String::from_utf16_lossy(&text_u16),
                    text_u16,
                    word_id: s.words[0].0,
                    partial: false,
                    score: s.score,
                    freq: 0,
                    fuzzy: false,
                    is_sentence: true,
                });
            }
        }
        let mut seen: std::collections::HashSet<String> =
            out.iter().map(|i| i.text.clone()).collect();
        for it in self.word_candidates(letters, max_items * 3) {
            if seen.insert(it.text.clone()) {
                out.push(it);
            }
            if out.len() >= max_items * 3 {
                break;
            }
        }
        out.truncate(max_items);
        out
    }
}

fn push_dedup(out: &mut Vec<Item>, seen: &mut std::collections::HashMap<u32, usize>, it: Item) {
    match seen.get(&it.word_id) {
        Some(&i) => {
            if it.score > out[i].score {
                out[i] = it;
            }
        }
        None => {
            seen.insert(it.word_id, out.len());
            out.push(it);
        }
    }
}

// ---------------- binary parsing ----------------

/// Cursor over an untrusted byte buffer. Every accessor is bounds-checked and
/// returns Err on truncation, so a corrupted or hostile dictionary / user-db
/// file can never panic (index out of range) or over-allocate.
struct Cur<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn rem(&self) -> usize {
        self.b.len().saturating_sub(self.p)
    }
    fn need(&self, n: usize) -> Result<(), String> {
        if n <= self.rem() {
            Ok(())
        } else {
            Err("truncated input".into())
        }
    }
    fn u8(&mut self) -> Result<u8, String> {
        self.need(1)?;
        let v = self.b[self.p];
        self.p += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16, String> {
        self.need(2)?;
        let v = u16::from_le_bytes([self.b[self.p], self.b[self.p + 1]]);
        self.p += 2;
        Ok(v)
    }
    fn u32(&mut self) -> Result<u32, String> {
        self.need(4)?;
        let v = u32::from_le_bytes([
            self.b[self.p],
            self.b[self.p + 1],
            self.b[self.p + 2],
            self.b[self.p + 3],
        ]);
        self.p += 4;
        Ok(v)
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        self.need(n)?;
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    /// Read `n` little-endian u32s. The count is checked against the remaining
    /// bytes BEFORE the allocation, so a hostile count cannot reserve gigabytes.
    fn vec_u32(&mut self, n: usize) -> Result<Vec<u32>, String> {
        if n > self.rem() / 4 {
            return Err("bad element count".into());
        }
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.u32()?);
        }
        Ok(v)
    }
    fn vec_u16(&mut self, n: usize) -> Result<Vec<u16>, String> {
        if n > self.rem() / 2 {
            return Err("bad element count".into());
        }
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.u16()?);
        }
        Ok(v)
    }
}

/// Cross-reference checks: every index stored in the file must land inside the
/// array it points at, so the hot query paths (word-pool slicing, CSR child and
/// posting ranges, bigram ranges) can never index out of bounds.
fn validate_dict(d: &Dict) -> Result<(), String> {
    let n_syl = d.syll.len();
    let n_nodes = d.child_first.len();
    let tc = d.child_syl.len();
    for &s in &d.child_syl {
        if s as usize >= n_syl {
            return Err("child syllable index out of range".into());
        }
    }
    for &n in &d.child_node {
        if n as usize >= n_nodes {
            return Err("child node index out of range".into());
        }
    }
    for i in 0..n_nodes {
        let a = d.child_first[i] as usize;
        let cnt = d.child_count[i] as usize;
        if a > tc || cnt > tc - a {
            return Err("child range out of range".into());
        }
        let pf = d.post_first[i] as usize;
        let pc = d.post_count[i] as usize;
        if pf > d.posts.len() || pc > d.posts.len() - pf {
            return Err("posting range out of range".into());
        }
    }
    let n_words = d.word_freq.len();
    for p in &d.posts {
        if p.word_id as usize >= n_words {
            return Err("posting word id out of range".into());
        }
        let off = p.word_off as usize;
        let nbytes = p.word_len as usize * 2;
        if off > d.pool.len() || nbytes > d.pool.len() - off {
            return Err("word pool slice out of range".into());
        }
    }
    let np = d.bi_first.len();
    for i in 0..np {
        let a = d.bi_first[i] as usize;
        let b = if i + 1 < np {
            d.bi_first[i + 1] as usize
        } else {
            d.bi_pairs.len()
        };
        if a > b || b > d.bi_pairs.len() {
            return Err("bigram range out of range".into());
        }
    }
    Ok(())
}

fn parse_dict(data: &[u8]) -> Result<Dict, String> {
    if data.len() < 8 || &data[..4] != b"PIME" {
        return Err("bad magic".into());
    }
    let mut c = Cur { b: data, p: 4 };
    let _ver = c.u16()?;
    let _flags = c.u16()?;

    let n_syl = c.u32()? as usize;
    if n_syl > c.rem() {
        return Err("bad syllable count".into());
    }
    let mut syll = Vec::with_capacity(n_syl);
    for _ in 0..n_syl {
        let len = c.u8()? as usize;
        syll.push(String::from_utf8_lossy(c.bytes(len)?).into_owned());
    }

    let n_nodes = c.u32()? as usize;
    let child_first = c.vec_u32(n_nodes)?;
    let child_count = c.vec_u16(n_nodes)?;
    let post_first = c.vec_u32(n_nodes)?;
    let post_count = c.vec_u16(n_nodes)?;
    let max_freq = c.vec_u32(n_nodes)?;

    let tc = c.u32()? as usize;
    let child_syl = c.vec_u16(tc)?;
    let child_node = c.vec_u32(tc)?;

    let tp = c.u32()? as usize;
    if tp > c.rem() / 15 {
        return Err("bad posting count".into());
    }
    let mut posts = Vec::with_capacity(tp);
    for _ in 0..tp {
        let word_off = c.u32()?;
        let word_len = c.u16()?;
        let freq = c.u32()?;
        let word_id = c.u32()?;
        let flags = c.u8()?;
        posts.push(Posting { word_off, word_len, freq, word_id, flags });
    }

    let pool_n = c.u32()? as usize;
    let pool = c.bytes(pool_n)?.to_vec();

    let w = c.u32()? as usize;
    let word_freq = c.vec_u32(w)?;

    let np = c.u32()? as usize;
    if np > c.rem() / 12 {
        return Err("bad bigram prev count".into());
    }
    let mut bi_prev_id = Vec::with_capacity(np);
    let mut bi_prev_total = Vec::with_capacity(np);
    let mut bi_first = Vec::with_capacity(np);
    let mut bi_pairs: Vec<(u32, u32)> = Vec::new();
    for _ in 0..np {
        bi_prev_id.push(c.u32()?);
        bi_prev_total.push(c.u32()?);
        bi_first.push(bi_pairs.len() as u32);
        let npr = c.u32()? as usize;
        if npr > c.rem() / 8 {
            return Err("bad bigram pair count".into());
        }
        for _ in 0..npr {
            let nid = c.u32()?;
            let cnt = c.u32()?;
            bi_pairs.push((nid, cnt));
        }
    }

    let dict = Dict {
        syll,
        child_first,
        child_count,
        post_first,
        post_count,
        max_freq,
        child_syl,
        child_node,
        posts,
        pool,
        word_freq,
        bi_prev_id,
        bi_prev_total,
        bi_first,
        bi_pairs,
    };
    validate_dict(&dict)?;
    Ok(dict)
}

impl Dict {
    /// Merge `ext` on top of `base`. Extension word ids and word-pool offsets
    /// are remapped to continue after the base, so base ids are unchanged.
    fn merge(base: Dict, ext: Dict) -> Dict {
        let base_wc = base.word_freq.len() as u32;
        let base_pool = base.pool.len() as u32;

        // 1. unified syllable table; map ext syllable id -> unified id
        let mut syll = base.syll.clone();
        let mut ext_syl_map = vec![0u16; ext.syll.len()];
        for (i, s) in ext.syll.iter().enumerate() {
            match syll.iter().position(|x| x == s) {
                Some(p) => ext_syl_map[i] = p as u16,
                None => {
                    ext_syl_map[i] = syll.len() as u16;
                    syll.push(s.clone());
                }
            }
        }

        // 2. merge tries (BFS, builds the CSR arrays directly)
        let (child_first, child_count, post_first, post_count, child_syl, child_node, posts) =
            merge_trie(&base, &ext, &ext_syl_map, base_pool, base_wc);
        let n_nodes = child_first.len();

        // 3. max_freq (reverse BFS: max of postings and children)
        let mut max_freq = vec![0u32; n_nodes];
        for i in (0..n_nodes).rev() {
            let mut m = 0u32;
            let a = post_first[i] as usize;
            let n = post_count[i] as usize;
            for k in a..a + n {
                m = m.max(posts[k].freq);
            }
            let ca = child_first[i] as usize;
            let cn = child_count[i] as usize;
            for k in ca..ca + cn {
                m = m.max(max_freq[child_node[k] as usize]);
            }
            max_freq[i] = m;
        }

        // 4. word pool + unigram freq
        let mut pool = base.pool.clone();
        pool.extend_from_slice(&ext.pool);
        let mut word_freq = base.word_freq.clone();
        word_freq.extend_from_slice(&ext.word_freq);

        // 5. bigram
        let (bi_prev_id, bi_prev_total, bi_first, bi_pairs) =
            merge_bigram(&base, &ext, base_wc);

        Dict {
            syll,
            child_first,
            child_count,
            post_first,
            post_count,
            max_freq,
            child_syl,
            child_node,
            posts,
            pool,
            word_freq,
            bi_prev_id,
            bi_prev_total,
            bi_first,
            bi_pairs,
        }
    }
}

/// Union two CSR tries. `(None, None)` nodes never occur because the root is
/// always present in both; a node is `None` only when it exists in one dict.
fn merge_trie(
    base: &Dict,
    ext: &Dict,
    ext_syl_map: &[u16],
    base_pool: u32,
    base_wc: u32,
) -> (Vec<u32>, Vec<u16>, Vec<u32>, Vec<u16>, Vec<u16>, Vec<u32>, Vec<Posting>) {
    use std::collections::{BTreeMap, VecDeque};

    let mut child_first: Vec<u32> = Vec::new();
    let mut child_count: Vec<u16> = Vec::new();
    let mut post_first: Vec<u32> = Vec::new();
    let mut post_count: Vec<u16> = Vec::new();
    let mut child_syl: Vec<u16> = Vec::new();
    let mut child_node: Vec<u32> = Vec::new();
    let mut posts: Vec<Posting> = Vec::new();

    let mut queue: VecDeque<(Option<u32>, Option<u32>)> = VecDeque::new();
    queue.push_back((Some(0), Some(0)));

    let mut nodes_processed = 0usize;
    while let Some((bn, en)) = queue.pop_front() {
        // union of child edges (unified syllable id -> (base child, ext child))
        let mut edges: BTreeMap<u16, (Option<u32>, Option<u32>)> = BTreeMap::new();
        if let Some(n) = bn {
            let a = base.child_first[n as usize] as usize;
            let c = base.child_count[n as usize] as usize;
            for k in a..a + c {
                edges
                    .entry(base.child_syl[k])
                    .or_insert((None, None))
                    .0 = Some(base.child_node[k]);
            }
        }
        if let Some(n) = en {
            let a = ext.child_first[n as usize] as usize;
            let c = ext.child_count[n as usize] as usize;
            for k in a..a + c {
                let u = ext_syl_map[ext.child_syl[k] as usize];
                edges
                    .entry(u)
                    .or_insert((None, None))
                    .1 = Some(ext.child_node[k]);
            }
        }

        child_first.push(child_syl.len() as u32);
        child_count.push(edges.len() as u16);
        for (syl, (b, e)) in edges {
            child_syl.push(syl);
            // BFS: children of this node get indices after every node already
            // enqueued; nodes_processed is this node's index.
            child_node.push((nodes_processed + 1 + queue.len()) as u32);
            queue.push_back((b, e));
        }

        // postings: base (unchanged) + ext (remapped)
        post_first.push(posts.len() as u32);
        let mut np: Vec<Posting> = Vec::new();
        if let Some(n) = bn {
            let a = base.post_first[n as usize] as usize;
            let c = base.post_count[n as usize] as usize;
            np.extend_from_slice(&base.posts[a..a + c]);
        }
        if let Some(n) = en {
            let a = ext.post_first[n as usize] as usize;
            let c = ext.post_count[n as usize] as usize;
            for p in &ext.posts[a..a + c] {
                np.push(Posting {
                    word_off: base_pool + p.word_off,
                    word_len: p.word_len,
                    freq: p.freq,
                    word_id: base_wc + p.word_id,
                    flags: p.flags,
                });
            }
        }
        np.sort_by_key(|p| std::cmp::Reverse(p.freq));
        post_count.push(np.len() as u16);
        posts.extend(np);

        nodes_processed += 1;
    }

    (
        child_first,
        child_count,
        post_first,
        post_count,
        child_syl,
        child_node,
        posts,
    )
}

fn merge_bigram(
    base: &Dict,
    ext: &Dict,
    base_wc: u32,
) -> (Vec<u32>, Vec<u32>, Vec<u32>, Vec<(u32, u32)>) {
    // Fast path: extension has no bigram (the common case when built without
    // a corpus) — base bigram is already valid because base ids are unchanged.
    if ext.bi_prev_id.is_empty() {
        return (
            base.bi_prev_id.clone(),
            base.bi_prev_total.clone(),
            base.bi_first.clone(),
            base.bi_pairs.clone(),
        );
    }

    // Full merge: collect (prev, next, cnt), sort, group by prev.
    let mut triples: Vec<(u32, u32, u32)> = Vec::new();
    let collect = |d: &Dict, id_off: u32, out: &mut Vec<(u32, u32, u32)>| {
        for i in 0..d.bi_prev_id.len() {
            let prev = id_off + d.bi_prev_id[i];
            let a = d.bi_first[i] as usize;
            let b = if i + 1 < d.bi_first.len() {
                d.bi_first[i + 1] as usize
            } else {
                d.bi_pairs.len()
            };
            for k in a..b {
                out.push((prev, id_off + d.bi_pairs[k].0, d.bi_pairs[k].1));
            }
        }
    };
    collect(base, 0, &mut triples);
    collect(ext, base_wc, &mut triples);
    triples.sort_unstable();

    let mut bi_prev_id = Vec::new();
    let mut bi_prev_total = Vec::new();
    let mut bi_first = Vec::new();
    let mut bi_pairs = Vec::new();
    for (prev, nxt, cnt) in triples {
        if bi_prev_id.last() != Some(&prev) {
            bi_prev_id.push(prev);
            bi_first.push(bi_pairs.len() as u32);
            bi_prev_total.push(0);
        }
        *bi_prev_total.last_mut().unwrap() += cnt;
        bi_pairs.push((nxt, cnt));
    }

    (bi_prev_id, bi_prev_total, bi_first, bi_pairs)
}

/// Build a minimal, valid Dict from (text, syllable-seq, freq) triples.
/// Test / small-dictionary helper — not the hot path.
fn build_dict(words: &[(&str, &[&str], u32)]) -> Dict {
    // 1) syllable table (first-appearance order)
    let mut syll: Vec<String> = Vec::new();
    let mut syl_id: HashMap<String, u16> = HashMap::new();
    let mut word_syl: Vec<Vec<u16>> = Vec::with_capacity(words.len());
    for &(_, seq, _) in words {
        let mut ids = Vec::with_capacity(seq.len());
        for s in seq {
            let id = match syl_id.get(*s) {
                Some(&id) => id,
                None => {
                    let id = syll.len() as u16;
                    syl_id.insert((*s).to_string(), id);
                    syll.push((*s).to_string());
                    id
                }
            };
            ids.push(id);
        }
        word_syl.push(ids);
    }

    // 2) trie nodes, created parent-before-child
    let mut children: Vec<HashMap<u16, usize>> = vec![HashMap::new()];
    let mut node_posts: Vec<Vec<usize>> = vec![Vec::new()];
    for (wid, ids) in word_syl.iter().enumerate() {
        let mut cur = 0usize;
        for &s in ids {
            let nxt = match children[cur].get(&s) {
                Some(&n) => n,
                None => {
                    let n = children.len();
                    children.push(HashMap::new());
                    node_posts.push(Vec::new());
                    children[cur].insert(s, n);
                    n
                }
            };
            cur = nxt;
        }
        node_posts[cur].push(wid);
    }

    // 3) BFS to CSR
    let n_nodes = children.len();
    let mut child_first = vec![0u32; n_nodes];
    let mut child_count = vec![0u16; n_nodes];
    let mut post_first = vec![0u32; n_nodes];
    let mut post_count = vec![0u16; n_nodes];
    let mut child_syl: Vec<u16> = Vec::new();
    let mut child_node: Vec<u32> = Vec::new();
    let mut posts: Vec<Posting> = Vec::new();
    let mut order = Vec::with_capacity(n_nodes);
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(0usize);
    while let Some(node) = queue.pop_front() {
        order.push(node);
        let mut edges: Vec<(u16, usize)> =
            children[node].iter().map(|(&s, &c)| (s, c)).collect();
        edges.sort_unstable();
        child_first[node] = child_syl.len() as u32;
        child_count[node] = edges.len() as u16;
        for (s, c) in edges {
            child_syl.push(s);
            child_node.push(c as u32);
            queue.push_back(c);
        }
        let mut pids = node_posts[node].clone();
        pids.sort_by_key(|&w| std::cmp::Reverse(words[w].2));
        post_first[node] = posts.len() as u32;
        post_count[node] = pids.len() as u16;
        for w in pids {
            posts.push(Posting {
                word_off: 0,
                word_len: words[w].0.encode_utf16().count() as u16,
                freq: words[w].2,
                word_id: w as u32,
                flags: FLAG_EXACT,
            });
        }
    }

    // 4) word pool (utf-16le) + offsets
    let mut pool: Vec<u8> = Vec::new();
    let mut offs = vec![0u32; words.len()];
    for (i, &(text, _, _)) in words.iter().enumerate() {
        offs[i] = pool.len() as u32;
        for u in text.encode_utf16() {
            pool.extend_from_slice(&u.to_le_bytes());
        }
    }
    for p in posts.iter_mut() {
        p.word_off = offs[p.word_id as usize];
    }

    // 5) max_freq (reverse BFS over `order`)
    let mut max_freq = vec![0u32; n_nodes];
    for &node in order.iter().rev() {
        let mut m = 0u32;
        let a = post_first[node] as usize;
        let c = post_count[node] as usize;
        for k in a..a + c {
            m = m.max(posts[k].freq);
        }
        let ca = child_first[node] as usize;
        let cn = child_count[node] as usize;
        for k in ca..ca + cn {
            m = m.max(max_freq[child_node[k] as usize]);
        }
        max_freq[node] = m;
    }

    Dict {
        syll,
        child_first,
        child_count,
        post_first,
        post_count,
        max_freq,
        child_syl,
        child_node,
        posts,
        pool,
        word_freq: words.iter().map(|&(_, _, f)| f).collect(),
        bi_prev_id: Vec::new(),
        bi_prev_total: Vec::new(),
        bi_first: Vec::new(),
        bi_pairs: Vec::new(),
    }
}

fn build_bigram(pairs: &[(u32, u32, u32)]) -> (Vec<u32>, Vec<u32>, Vec<u32>, Vec<(u32, u32)>) {
    let mut t: Vec<(u32, u32, u32)> = pairs.to_vec();
    t.sort_unstable();
    let mut bi_prev_id = Vec::new();
    let mut bi_prev_total = Vec::new();
    let mut bi_first = Vec::new();
    let mut bi_pairs: Vec<(u32, u32)> = Vec::new();
    for (prev, nxt, cnt) in t {
        if bi_prev_id.last() != Some(&prev) {
            bi_prev_id.push(prev);
            bi_first.push(bi_pairs.len() as u32);
            bi_prev_total.push(0);
        }
        *bi_prev_total.last_mut().unwrap() += cnt;
        bi_pairs.push((nxt, cnt));
    }
    (bi_prev_id, bi_prev_total, bi_first, bi_pairs)
}

fn dict_with_bigram(words: &[(&str, &[&str], u32)], pairs: &[(u32, u32, u32)]) -> Dict {
    let mut d = build_dict(words);
    let (a, b, c, dd) = build_bigram(pairs);
    d.bi_prev_id = a;
    d.bi_prev_total = b;
    d.bi_first = c;
    d.bi_pairs = dd;
    d
}

/// Build an `Engine` from an in-memory word spec + bigrams and an explicit
/// language pack. Intended for integration tests and small embedded
/// dictionaries; the hot path loads `dict/pinyin.bin` via `Engine::load`.
#[doc(hidden)]
pub fn engine_from_words(
    words: &[(&str, &[&str], u32)],
    bigrams: &[(u32, u32, u32)],
    pack: Box<dyn LanguagePack + Send + Sync>,
) -> Engine {
    Engine::with_pack(dict_with_bigram(words, bigrams), pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }


    fn engine(words: &[(&str, &[&str], u32)], pairs: &[(u32, u32, u32)]) -> Engine {
        Engine::from_dict(dict_with_bigram(words, pairs))
    }

    fn best_text(eng: &Engine, pinyin: &str) -> Option<String> {
        eng.decode_best(pinyin)
            .map(|s| s.words.iter().map(|w| w.1.as_str()).collect())
    }

    // ---------------- syllable_edit_match / subst_cost ----------------

    #[test]
    fn edit_exact_match_is_zero_cost() {
        assert_eq!(syllable_edit_match(b"ni", b"ni", 3.0), Some((0.0, 2)));
    }

    #[test]
    fn edit_substitution_has_positive_cost() {
        let (c, n) = syllable_edit_match(b"nh", b"ni", 3.0).unwrap();
        assert!(c > 0.0 && c <= 1.0, "cost {c}");
        assert_eq!(n, 2);
    }

    #[test]
    fn edit_insertion_extra_letter() {
        let (c, n) = syllable_edit_match(b"zni", b"ni", 3.0).unwrap();
        assert!(close(c, 1.0), "cost {c}");
        assert_eq!(n, 3);
    }

    #[test]
    fn edit_deletion_missing_letter() {
        let (c, n) = syllable_edit_match(b"ni", b"nih", 3.0).unwrap();
        assert!(close(c, 1.0), "cost {c}");
        assert_eq!(n, 2);
    }

    #[test]
    fn edit_transposition_cheap() {
        let (c, n) = syllable_edit_match(b"zhnag", b"zhang", 3.0).unwrap();
        assert!(close(c, 0.6), "cost {c}");
        assert_eq!(n, 5);
    }

    #[test]
    fn edit_budget_exceeded_is_none() {
        assert!(syllable_edit_match(b"xyz", b"abc", 1.0).is_none());
    }

    #[test]
    fn edit_empty_inputs_are_none() {
        assert!(syllable_edit_match(b"", b"ni", 3.0).is_none());
        assert!(syllable_edit_match(b"ni", b"", 3.0).is_none());
    }

    #[test]
    fn edit_far_first_letter_is_none() {
        // "q" can never align to a 5-letter syllable within budget 3
        assert!(syllable_edit_match(b"q", b"zhang", 3.0).is_none());
    }

    #[test]
    fn subst_cost_adjacent_cheaper_than_far() {
        assert!(subst_cost(b'n', b'm') < subst_cost(b'n', b'q'));
        assert_eq!(subst_cost(b'a', b'a'), 0.0);
    }

    // ---------------- Dict::merge / merge_trie ----------------

    #[test]
    fn merge_disjoint_syllables_unified() {
        let base = build_dict(&[("我", &["wo"], 100), ("你", &["ni"], 100)]);
        let ext = build_dict(&[("他", &["ta"], 50)]);
        let m = Dict::merge(base, ext);
        assert_eq!(m.syll, vec!["wo", "ni", "ta"]);
        assert_eq!(m.word_freq, vec![100, 100, 50]);
        assert_eq!(m.posts.len(), 3);
    }

    #[test]
    fn merge_shared_syllable_dedup_and_sorts() {
        let base = build_dict(&[("我", &["wo"], 100)]);
        let ext = build_dict(&[("喔", &["wo"], 50)]);
        let m = Dict::merge(base, ext);
        assert_eq!(m.syll, vec!["wo"]);
        assert_eq!(m.word_freq, vec![100, 50]);
        // both postings at the same node, freq-desc
        assert_eq!(m.posts.len(), 2);
        assert_eq!(m.posts[0].freq, 100);
        assert_eq!(m.posts[1].freq, 50);
    }

    #[test]
    fn merge_remaps_ext_word_id_and_pool_offset() {
        let base = build_dict(&[("我", &["wo"], 100)]);
        let ext = build_dict(&[("你", &["ni"], 100)]);
        let m = Dict::merge(base, ext);
        // ext word id = base_wc(1) + 0 = 1; its pool offset continues after base pool
        let you = m.posts.iter().find(|p| p.word_id == 1).unwrap();
        assert_eq!(you.word_off as usize, "我".encode_utf16().count() * 2);
        let off = you.word_off as usize;
        let n = you.word_len as usize * 2;
        let u16s: Vec<u16> = m.pool[off..off + n]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(String::from_utf16_lossy(&u16s), "你");
    }

    #[test]
    fn merge_preserves_base_word_ids() {
        let base = build_dict(&[("我", &["wo"], 100), ("你", &["ni"], 100)]);
        let ext = build_dict(&[("他", &["ta"], 50)]);
        let m = Dict::merge(base, ext);
        let ids: Vec<u32> = m.posts.iter().map(|p| p.word_id).collect();
        assert!(ids.contains(&0) && ids.contains(&1) && ids.contains(&2));
        assert_eq!(m.word_freq.len(), 3);
    }

    #[test]
    fn merge_bigram_fast_path_keeps_base() {
        let base = dict_with_bigram(&[("我", &["wo"], 100), ("你", &["ni"], 100)], &[(0, 1, 5)]);
        let ext = build_dict(&[("他", &["ta"], 50)]); // no bigram
        let m = Dict::merge(base, ext);
        assert_eq!(m.bi_prev_id, vec![0]);
        assert_eq!(m.bi_pairs, vec![(1, 5)]);
    }

    #[test]
    fn merge_bigram_full_merge_remaps_ext() {
        let base = dict_with_bigram(&[("我", &["wo"], 100), ("你", &["ni"], 100)], &[(0, 1, 5)]);
        let ext = dict_with_bigram(&[("他", &["ta"], 50)], &[(0, 0, 3)]);
        let m = Dict::merge(base, ext);
        // base prev 0 -> (1,5); ext word id 0 remapped to 2 -> prev 2 -> (2,3)
        assert_eq!(m.bi_prev_id, vec![0, 2]);
        assert_eq!(m.bi_pairs, vec![(1, 5), (2, 3)]);
        assert_eq!(m.bi_prev_total, vec![5, 3]);
    }

    // ---------------- Viterbi decoding ----------------

    #[test]
    fn decode_best_simple_triple() {
        let e = engine(&[("我", &["wo"], 100), ("爱", &["ai"], 100), ("你", &["ni"], 100)], &[]);
        assert_eq!(best_text(&e, "woaini").as_deref(), Some("我爱你"));
    }

    #[test]
    fn decode_best_prefers_high_freq_single_word() {
        let e = engine(
            &[("你好", &["ni", "hao"], 10000), ("你", &["ni"], 10), ("好", &["hao"], 10)],
            &[],
        );
        assert_eq!(best_text(&e, "nihao").as_deref(), Some("你好"));
    }

    #[test]
    fn decode_best_empty_and_unknown_are_none() {
        let e = engine(&[("你", &["ni"], 100)], &[]);
        assert!(e.decode_best("").is_none());
        assert!(e.decode_best("zzz").is_none());
    }

    #[test]
    fn decode_kbest_is_sorted_and_bounded() {
        let e = engine(
            &[("你好", &["ni", "hao"], 1000), ("你", &["ni"], 100), ("好", &["hao"], 100)],
            &[],
        );
        let kb = e.decode_kbest("nihao", 3);
        assert!(!kb.is_empty() && kb.len() <= 3);
        assert_eq!(kb[0].score, e.decode_best("nihao").unwrap().score);
        for w in kb.windows(2) {
            assert!(w[0].score >= w[1].score);
        }
    }

    #[test]
    fn decode_bigram_tips_ambiguous_segmentation() {
        // 先(xian, low) vs 西(xi)+安(an) with a strong bigram (西->安)
        let e = engine(
            &[("先", &["xian"], 1), ("西", &["xi"], 100), ("安", &["an"], 100)],
            &[(1, 2, 1000)],
        );
        assert_eq!(best_text(&e, "xian").as_deref(), Some("西安"));
    }

    #[test]
    fn decode_respects_apostrophe_boundary() {
        let e = engine(&[("西安", &["xi", "an"], 100), ("先", &["xian"], 10)], &[]);
        assert_eq!(best_text(&e, "xi'an").as_deref(), Some("西安"));
    }

    #[test]
    fn decode_merge_then_decode_uses_merged_words() {
        // base has 我/你; ext adds 爱; merged engine must be able to decode 我爱你
        let base = build_dict(&[("我", &["wo"], 100), ("你", &["ni"], 100)]);
        let ext = build_dict(&[("爱", &["ai"], 100)]);
        let m = Dict::merge(base, ext);
        let e = Engine::from_dict(m);
        assert_eq!(best_text(&e, "woaini").as_deref(), Some("我爱你"));
    }

    // ---- merge_trie（热合并的直接 CSR 断言）----

    #[test]
    fn merge_trie_disjoint_words_csr() {
        let base = build_dict(&[("我", &["wo"], 100)]);
        let ext = build_dict(&[("你", &["ni"], 50)]);
        let base_pool = "我".encode_utf16().count() as u32 * 2;
        let (cf, cc, pf, pc, csyl, cnode, posts) =
            merge_trie(&base, &ext, &[1], base_pool, 1);
        assert_eq!(cf, vec![0, 2, 2]);
        assert_eq!(cc, vec![2, 0, 0]);
        assert_eq!(csyl, vec![0, 1]);
        assert_eq!(cnode, vec![1, 2]);
        assert_eq!(pf, vec![0, 0, 1]);
        assert_eq!(pc, vec![0, 1, 1]);
        assert_eq!(posts.len(), 2);
        assert_eq!((posts[0].word_id, posts[0].word_off, posts[0].freq), (0, 0, 100));
        assert_eq!((posts[1].word_id, posts[1].word_off, posts[1].freq), (1, 2, 50));
    }

    #[test]
    fn merge_trie_shared_syllable_dedup() {
        let base = build_dict(&[("我", &["wo"], 100)]);
        let ext = build_dict(&[("喔", &["wo"], 50)]);
        let (cf, cc, _pf, pc, csyl, _cn, posts) =
            merge_trie(&base, &ext, &[0], 2, 1);
        assert_eq!(cf[0], 0);
        assert_eq!(cc[0], 1); // a single child edge "wo"
        assert_eq!(csyl, vec![0]);
        assert_eq!(pc[1], 2); // both words share the same node
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].word_id, 0); // 我 (freq 100) first
        assert_eq!(posts[1].word_id, 1); // 喔 (freq 50) second, remapped id
        assert_eq!(posts[1].word_off, 2);
    }

    #[test]
    fn merge_trie_sorts_postings_freq_desc() {
        let base = build_dict(&[("我", &["wo"], 10)]);
        let ext = build_dict(&[("喔", &["wo"], 90)]);
        let (_cf, _cc, _pf, _pc, _csyl, _cn, posts) =
            merge_trie(&base, &ext, &[0], 2, 1);
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].word_id, 1); // 喔 (90) first
        assert_eq!(posts[1].word_id, 0); // 我 (10) second
        assert!(posts[0].freq >= posts[1].freq);
    }

    #[test]
    fn merge_trie_nested_paths_coexist() {
        // base: 西安 = xi + an ; ext: 先 = xian
        let base = build_dict(&[("西安", &["xi", "an"], 100)]);
        let ext = build_dict(&[("先", &["xian"], 50)]);
        let base_pool = "西安".encode_utf16().count() as u32 * 2;
        let (cf, cc, _pf, _pc, csyl, _cn, posts) =
            merge_trie(&base, &ext, &[2], base_pool, 1);
        assert_eq!(cc[0], 2); // root: xi + xian
        assert!(csyl.contains(&0) && csyl.contains(&1) && csyl.contains(&2)); // xi/an/xian
        assert_eq!(posts.len(), 2); // 西安 + 先
        let xian = posts.iter().find(|p| p.word_id == 1).unwrap();
        assert_eq!(xian.word_off as usize, "西安".encode_utf16().count() * 2);
        assert_eq!(cc[1], 1); // xi node has exactly one child (an)
        let _ = cf;
    }

    // ---------------- user-model migration: sha256/hmac/migrate ----------------

    #[test]
    fn sha256_known_vector() {
        let d = sha256::digest(b"abc");
        let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn hmac_sha256_rfc4231_vector() {
        let key = [0x0bu8; 20];
        let mac = hmac_sha256(&key, b"Hi There");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
    }

    #[test]
    fn migrate_file_detects_tampering_and_truncation() {
        let plain = b"PUDB\x02\x00\x00\x00hello-payload".to_vec();
        let file = build_migrate_file(&plain);
        assert_eq!(parse_migrate_file(&file).unwrap(), plain);

        // flip a payload byte -> signature mismatch
        let mut bad = file.clone();
        bad[USER_MIGRATE_HEADER + 2] ^= 0x01;
        assert!(parse_migrate_file(&bad).is_err());

        // truncate by one byte -> length mismatch
        assert!(parse_migrate_file(&file[..file.len() - 1]).is_err());

        // wrong magic
        let mut nohdr = file.clone();
        nohdr[0] = b'X';
        assert!(parse_migrate_file(&nohdr).is_err());

        // corrupt payload_len field
        let mut lenbad = file.clone();
        lenbad[8] ^= 0x10;
        assert!(parse_migrate_file(&lenbad).is_err());
    }

    #[test]
    fn user_migrate_roundtrip_preserves_counts() {
        let dir = std::env::temp_dir().join(format!(
            "pinyinime_mig_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::create_dir_all(&dir);
        let src_db = dir.join("user.db");
        let mig = dir.join("user.migrate.db");
        let dst_db = dir.join("user2.db");

        let words: &[(&str, &[&str], u32)] = &[("你", &["ni"], 100), ("好", &["hao"], 100)];
        let mut e = engine(words, &[]);
        e.user_uni[0] = 5;
        e.user_uni[1] = 3;
        e.user_uni_total = 8;
        e.user_bi.insert((0, 1), 2);
        e.user_bi_total.insert(0, 2);
        assert!(e.save_user_model(&src_db));

        export_user_db(&src_db, &mig).expect("export");
        import_user_db(&mig, &dst_db).expect("import");

        let mut e2 = engine(words, &[]);
        e2.load_user_model(&dst_db);
        assert_eq!(e2.user_uni[0], 5);
        assert_eq!(e2.user_uni[1], 3);
        assert_eq!(e2.user_uni_total, 8);
        assert_eq!(e2.user_bi.get(&(0, 1)), Some(&2));

        let _ = fs::remove_dir_all(&dir);
    }
}
// 注：部分内容可能由AI生成
