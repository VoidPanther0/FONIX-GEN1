//! Face Lock — the lock's brain, in the main process.
//!
//! Port of `Stonic/services/facelock-manager.js`, `facelock-core.js` and
//! `Stonic/main/ipc/facelock-handlers.js`.
//!
//! The renderer does the seeing (camera, face mesh, the 128-number face
//! print). Every decision is made here: the stored templates and the PIN hash
//! never leave this process, and the lock only opens on a successful verify.
//!
//! The record lives in `%APPDATA%\Fonix_Gen1\face_lock.json`, DPAPI-wrapped in
//! exactly the same file format `key-store.js` uses
//! (`{ "enc": "stonic-dpapi-v1", "data": "<base64 DPAPI blob>" }` with the
//! pretty-printed record inside the blob), so an existing lock keeps working.
//!
//! PIN hashing matches `facelock-core.js` byte for byte: scrypt
//! (N=16384, r=8, p=1, keylen=32) over the PIN with the record's 16-byte salt.
//! scrypt is implemented below (PBKDF2-HMAC-SHA256 + Salsa20/8) because the
//! port may not add crates; the result is indistinguishable from Node's
//! `crypto.scryptSync`, which is what enrolled users already have on disk.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, WebviewWindow};

use crate::{localdata, util};

const FILE_NAME: &str = "face_lock.json";

const EMBEDDING_DIM: usize = 128;
const MIN_TEMPLATES: usize = 3;
const MAX_TEMPLATES: usize = 12;
const MIN_PROBES: usize = 3;
const MAX_PROBES: usize = 8;

const MATCH_THRESHOLD: f64 = 0.5;
const PROBE_COHERENCE_MIN: f64 = 0.45;
const TEMPLATE_COHERENCE_MIN: f64 = 0.3;

const PIN_LENGTH: usize = 6;
const MAX_FREE_ATTEMPTS: u32 = 5;
const LOCKOUT_STEPS_MS: [i64; 4] = [30_000, 60_000, 5 * 60_000, 15 * 60_000];
const TICKET_TTL_MS: i64 = 2 * 60_000;

// scrypt parameters from facelock-core.js.
const SCRYPT_N: usize = 16_384;
const SCRYPT_R: usize = 8;
const SCRYPT_P: usize = 1;
const SCRYPT_KEYLEN: usize = 32;

// ── small JSON helpers ───────────────────────────────────────────────────────

fn with_fields(base: Value, extra: Value) -> Value {
    let mut o = match base {
        Value::Object(o) => o,
        _ => Map::new(),
    };
    if let Value::Object(e) = extra {
        for (k, v) in e {
            o.insert(k, v);
        }
    }
    Value::Object(o)
}

/// `String(value ?? '')` for the values the renderer can send as a PIN.
fn js_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => (if *b { "true" } else { "false" }).to_string(),
        _ => String::new(),
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let nibble = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut i = 0;
    while i + 1 < bytes.len() {
        out.push((nibble(bytes[i])? << 4) | nibble(bytes[i + 1])?);
        i += 2;
    }
    Some(out)
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    if getrandom::fill(&mut buf).is_err() {
        // Never panic: an unreadable RNG still must not crash the app. Fall
        // back to a time-seeded value (only used for salts / one-shot tickets).
        let seed = util::now_ms().to_string();
        let digest = Sha256::digest(seed.as_bytes());
        for i in 0..bytes {
            buf[i] = digest[i % digest.len()];
        }
    }
    hex_encode(&buf)
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

// ── vectors (facelock-core.js) ───────────────────────────────────────────────

fn normalize_embedding(raw: &Value) -> Option<Vec<f64>> {
    let arr = raw.as_array()?;
    if arr.len() != EMBEDDING_DIM {
        return None;
    }
    let mut out = Vec::with_capacity(EMBEDDING_DIM);
    let mut sum = 0.0f64;
    for item in arr {
        let v = item.as_f64()?;
        if !v.is_finite() {
            return None;
        }
        out.push(v);
        sum += v * v;
    }
    let norm = sum.sqrt();
    if !(norm > 1e-6) {
        return None;
    }
    for v in out.iter_mut() {
        *v /= norm;
    }
    Some(out)
}

fn normalize_list(raw: &Value, min: usize, max: usize) -> Option<Vec<Vec<f64>>> {
    let arr = raw.as_array()?;
    if arr.len() < min || arr.len() > max {
        return None;
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(normalize_embedding(item)?);
    }
    Some(out)
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let mut dot = 0.0;
    for i in 0..EMBEDDING_DIM.min(a.len()).min(b.len()) {
        dot += a[i] * b[i];
    }
    dot
}

fn median(values: &mut Vec<f64>) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    let mid = n / 2;
    if n % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

fn min_pairwise(vectors: &[Vec<f64>]) -> f64 {
    let mut min = 1.0f64;
    for i in 0..vectors.len() {
        for j in (i + 1)..vectors.len() {
            let c = cosine(&vectors[i], &vectors[j]);
            if c < min {
                min = c;
            }
        }
    }
    min
}

struct MatchResult {
    ok: bool,
    score: f64,
    reason: &'static str,
}

fn match_probes(raw_probes: &Value, templates: &[Vec<f64>]) -> MatchResult {
    let probes = match normalize_list(raw_probes, MIN_PROBES, MAX_PROBES) {
        Some(p) => p,
        None => return MatchResult { ok: false, score: 0.0, reason: "bad_input" },
    };
    if templates.is_empty() {
        return MatchResult { ok: false, score: 0.0, reason: "not_enrolled" };
    }
    let mut per_probe = Vec::with_capacity(probes.len());
    for probe in &probes {
        let mut best = -1.0f64;
        for template in templates {
            let c = cosine(probe, template);
            if c > best {
                best = c;
            }
        }
        per_probe.push(best);
    }
    let score = median(&mut per_probe);
    if min_pairwise(&probes) < PROBE_COHERENCE_MIN {
        return MatchResult { ok: false, score, reason: "incoherent" };
    }
    if score < MATCH_THRESHOLD {
        return MatchResult { ok: false, score, reason: "no_match" };
    }
    MatchResult { ok: true, score, reason: "match" }
}

/// Enrollment templates: right shape, right count, one person.
fn prepare_templates(raw: &Value) -> Result<Vec<Vec<f64>>, &'static str> {
    let templates = normalize_list(raw, MIN_TEMPLATES, MAX_TEMPLATES).ok_or("bad_input")?;
    for i in 1..templates.len() {
        if cosine(&templates[0], &templates[i]) < TEMPLATE_COHERENCE_MIN {
            return Err("incoherent");
        }
    }
    // Six decimals is plenty for float32-accurate models; same as JS.
    Ok(templates
        .iter()
        .map(|t| t.iter().map(|v| (v * 1e6).round() / 1e6).collect())
        .collect())
}

// ── PIN (scrypt, same bytes Node produced) ───────────────────────────────────

fn is_valid_pin(pin: &str) -> bool {
    if pin.len() != PIN_LENGTH || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    // 000000, 111111 … and the usual guesses are refused, exactly as in JS.
    let first = pin.as_bytes()[0];
    if pin.as_bytes().iter().all(|b| *b == first) {
        return false;
    }
    !matches!(pin, "123456" | "654321" | "123123" | "112233" | "121212")
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let d = Sha256::digest(key);
        k[..32].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

/// PBKDF2-HMAC-SHA256 with one iteration (scrypt's use of it).
fn pbkdf2_sha256_once(password: &[u8], salt: &[u8], out_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(out_len + 32);
    let mut counter: u32 = 1;
    while out.len() < out_len {
        let mut msg = Vec::with_capacity(salt.len() + 4);
        msg.extend_from_slice(salt);
        msg.extend_from_slice(&counter.to_be_bytes());
        out.extend_from_slice(&hmac_sha256(password, &msg));
        counter = counter.wrapping_add(1);
    }
    out.truncate(out_len);
    out
}

fn salsa20_8(input: &[u8; 64]) -> [u8; 64] {
    let mut x = [0u32; 16];
    for i in 0..16 {
        x[i] = u32::from_le_bytes([input[i * 4], input[i * 4 + 1], input[i * 4 + 2], input[i * 4 + 3]]);
    }
    let t = x;
    let r = |v: u32, n: u32| v.rotate_left(n);
    // 8 rounds total: four column+row double rounds.
    for _ in 0..4 {
        x[4] ^= r(x[0].wrapping_add(x[12]), 7);
        x[8] ^= r(x[4].wrapping_add(x[0]), 9);
        x[12] ^= r(x[8].wrapping_add(x[4]), 13);
        x[0] ^= r(x[12].wrapping_add(x[8]), 18);
        x[9] ^= r(x[5].wrapping_add(x[1]), 7);
        x[13] ^= r(x[9].wrapping_add(x[5]), 9);
        x[1] ^= r(x[13].wrapping_add(x[9]), 13);
        x[5] ^= r(x[1].wrapping_add(x[13]), 18);
        x[14] ^= r(x[10].wrapping_add(x[6]), 7);
        x[2] ^= r(x[14].wrapping_add(x[10]), 9);
        x[6] ^= r(x[2].wrapping_add(x[14]), 13);
        x[10] ^= r(x[6].wrapping_add(x[2]), 18);
        x[3] ^= r(x[15].wrapping_add(x[11]), 7);
        x[7] ^= r(x[3].wrapping_add(x[15]), 9);
        x[11] ^= r(x[7].wrapping_add(x[3]), 13);
        x[15] ^= r(x[11].wrapping_add(x[7]), 18);
        x[1] ^= r(x[0].wrapping_add(x[3]), 7);
        x[2] ^= r(x[1].wrapping_add(x[0]), 9);
        x[3] ^= r(x[2].wrapping_add(x[1]), 13);
        x[0] ^= r(x[3].wrapping_add(x[2]), 18);
        x[6] ^= r(x[5].wrapping_add(x[4]), 7);
        x[7] ^= r(x[6].wrapping_add(x[5]), 9);
        x[4] ^= r(x[7].wrapping_add(x[6]), 13);
        x[5] ^= r(x[4].wrapping_add(x[7]), 18);
        x[11] ^= r(x[10].wrapping_add(x[9]), 7);
        x[8] ^= r(x[11].wrapping_add(x[10]), 9);
        x[9] ^= r(x[8].wrapping_add(x[11]), 13);
        x[10] ^= r(x[9].wrapping_add(x[8]), 18);
        x[12] ^= r(x[15].wrapping_add(x[14]), 7);
        x[13] ^= r(x[12].wrapping_add(x[15]), 9);
        x[14] ^= r(x[13].wrapping_add(x[12]), 13);
        x[15] ^= r(x[14].wrapping_add(x[13]), 18);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let v = x[i].wrapping_add(t[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// `out[i] = Salsa20/8(x ^ block[i])`, with scrypt's even/odd shuffle.
fn block_mix(blocks: &[u8], r: usize, out: &mut [u8]) {
    let count = 2 * r;
    if blocks.len() < count * 64 || out.len() < count * 64 {
        return;
    }
    let mut x = [0u8; 64];
    x.copy_from_slice(&blocks[(count - 1) * 64..count * 64]);
    for i in 0..count {
        let mut t = [0u8; 64];
        for j in 0..64 {
            t[j] = x[j] ^ blocks[i * 64 + j];
        }
        x = salsa20_8(&t);
        let dest = if i % 2 == 0 { i / 2 } else { r + i / 2 };
        out[dest * 64..dest * 64 + 64].copy_from_slice(&x);
    }
}

fn romix(b: &mut [u8], n: usize, r: usize) {
    let block = 128 * r;
    if b.len() < block || n == 0 || (n & (n - 1)) != 0 {
        return;
    }
    let mut v = vec![0u8; block * n];
    let mut tmp = vec![0u8; block];
    let mut x = b[..block].to_vec();

    for i in 0..n {
        v[i * block..(i + 1) * block].copy_from_slice(&x);
        block_mix(&x, r, &mut tmp);
        x.copy_from_slice(&tmp);
    }

    let mut y = vec![0u8; block];
    for _ in 0..n {
        let last = (2 * r - 1) * 64;
        // Integerify = LE integer of the last 64-byte block; N is a power of
        // two and far below 2^32, so the low four bytes decide the index.
        let j = (x[last] as usize
            | (x[last + 1] as usize) << 8
            | (x[last + 2] as usize) << 16
            | (x[last + 3] as usize) << 24)
            & (n - 1);
        for k in 0..block {
            y[k] = x[k] ^ v[j * block + k];
        }
        block_mix(&y, r, &mut tmp);
        x.copy_from_slice(&tmp);
    }
    b[..block].copy_from_slice(&x);
}

fn scrypt(password: &[u8], salt: &[u8], n: usize, r: usize, p: usize, out_len: usize) -> Vec<u8> {
    let block = 128 * r;
    let mut b = pbkdf2_sha256_once(password, salt, p * block);
    for i in 0..p {
        let start = i * block;
        if start + block <= b.len() {
            romix(&mut b[start..start + block], n, r);
        }
    }
    pbkdf2_sha256_once(password, &b, out_len)
}

fn hash_pin(pin: &str, salt_hex: Option<&str>) -> (String, String) {
    let salt = salt_hex.and_then(hex_decode).filter(|s| !s.is_empty()).unwrap_or_else(|| {
        let mut s = vec![0u8; 16];
        if getrandom::fill(&mut s).is_err() {
            s = hex_decode(&random_hex(16)).unwrap_or_default();
        }
        s
    });
    let hash = scrypt(pin.as_bytes(), &salt, SCRYPT_N, SCRYPT_R, SCRYPT_P, SCRYPT_KEYLEN);
    (hex_encode(&salt), hex_encode(&hash))
}

fn pin_matches(pin: &str, salt_hex: &str, hash_hex: &str) -> bool {
    // JS `pin.length` counts UTF-16 units; PINs are digits, so bytes are fine
    // for valid input and this only rejects everything else.
    if pin.encode_utf16().count() != PIN_LENGTH {
        return false;
    }
    let Some(expected) = hex_decode(hash_hex) else { return false };
    if expected.is_empty() {
        return false;
    }
    let (_, actual_hex) = hash_pin(pin, Some(salt_hex));
    let Some(actual) = hex_decode(&actual_hex) else { return false };
    if expected.len() != actual.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..expected.len() {
        diff |= expected[i] ^ actual[i];
    }
    diff == 0
}

// ── disk state ───────────────────────────────────────────────────────────────

fn file_path() -> PathBuf {
    util::user_data().join(FILE_NAME)
}

fn is_supported() -> bool {
    // Electron: win32 + safeStorage available. DPAPI is always there on
    // Windows; if the PowerShell bridge fails we fall back to a plain file
    // (key-store.js does the same) instead of silently dropping the lock.
    cfg!(windows)
}

#[derive(Clone)]
struct Record {
    templates: Vec<Vec<f64>>,
    pin_salt: String,
    pin_hash: String,
    created_at: i64,
    updated_at: i64,
    fail_count: u32,
    lockout_until: i64,
}

impl Record {
    fn sanitize(raw: &Value) -> Option<Record> {
        let obj = raw.as_object()?;
        if obj.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
            return None;
        }
        let templates = normalize_list(obj.get("templates")?, MIN_TEMPLATES, MAX_TEMPLATES)?;
        let pin = obj.get("pin")?.as_object()?;
        let salt = pin.get("salt")?.as_str()?.to_string();
        let hash = pin.get("hash")?.as_str()?.to_string();
        Some(Record {
            templates,
            pin_salt: salt,
            pin_hash: hash,
            created_at: num_i64(obj.get("createdAt")),
            updated_at: num_i64(obj.get("updatedAt")),
            fail_count: num_i64(obj.get("failCount")).max(0) as u32,
            lockout_until: num_i64(obj.get("lockoutUntil")).max(0),
        })
    }

    fn to_json(&self) -> Value {
        let templates: Vec<Value> = self
            .templates
            .iter()
            .map(|t| Value::Array(t.iter().map(|v| json!(*v)).collect()))
            .collect();
        json!({
            "version": 1,
            "enabled": true,
            "templates": templates,
            "pin": { "salt": self.pin_salt, "hash": self.pin_hash },
            "createdAt": self.created_at,
            "updatedAt": self.updated_at,
            "failCount": self.fail_count,
            "lockoutUntil": self.lockout_until,
        })
    }
}

fn num_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn load_record() -> Option<Record> {
    let text = std::fs::read_to_string(file_path()).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let obj = parsed.as_object()?;
    let plain = if obj.get("enc").and_then(|v| v.as_str()) == Some(localdata::ENC_MARK) {
        let data = obj.get("data")?.as_str()?;
        let bytes = localdata::dpapi_decrypt(data)?;
        serde_json::from_slice::<Value>(&bytes).ok()?
    } else {
        parsed
    };
    Record::sanitize(&plain)
}

fn save_record(record: &Record) -> bool {
    let value = record.to_json();
    let Ok(text) = serde_json::to_string_pretty(&value) else { return false };
    let stored = match localdata::dpapi_encrypt(text.as_bytes()) {
        Some(blob) => json!({ "enc": localdata::ENC_MARK, "data": blob }),
        None => value,
    };
    util::json_write(&file_path(), &stored)
}

fn attempts_left(rec: Option<&Record>) -> u32 {
    let used = rec.map(|r| r.fail_count).unwrap_or(0);
    MAX_FREE_ATTEMPTS.saturating_sub(used)
}

fn lockout_remaining(rec: &Record, now: i64) -> i64 {
    if rec.lockout_until <= now {
        0
    } else {
        (rec.lockout_until - now).min(LOCKOUT_STEPS_MS[LOCKOUT_STEPS_MS.len() - 1])
    }
}

fn register_failure(rec: &Record, now: i64) -> (u32, i64) {
    let fail_count = rec.fail_count.saturating_add(1);
    let mut until = 0i64;
    if fail_count >= MAX_FREE_ATTEMPTS {
        let step = ((fail_count - MAX_FREE_ATTEMPTS) as usize).min(LOCKOUT_STEPS_MS.len() - 1);
        until = now.saturating_add(LOCKOUT_STEPS_MS[step]);
    }
    (fail_count, until)
}

// ── manager state ────────────────────────────────────────────────────────────

struct Manager {
    rec: Option<Record>,
    locked: bool,
    ticket: Option<(String, i64)>,
}

impl Manager {
    fn new() -> Manager {
        let rec = load_record();
        // Boot: an enabled lock starts locked.
        let locked = rec.is_some();
        Manager { rec, locked, ticket: None }
    }

    fn use_ticket(&mut self, value: &str) -> bool {
        let ticket = self.ticket.take();
        match ticket {
            Some((token, expires)) => token == value && expires > util::now_ms_i64(),
            None => false,
        }
    }
}

fn state() -> &'static Mutex<Manager> {
    static STATE: OnceLock<Mutex<Manager>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(Manager::new()))
}

fn lock_state() -> MutexGuard<'static, Manager> {
    match state().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn status(m: &Manager) -> Value {
    let now = util::now_ms_i64();
    json!({
        "supported": is_supported(),
        "enabled": m.rec.is_some(),
        "locked": m.locked && m.rec.is_some(),
        "templateCount": m.rec.as_ref().map(|r| r.templates.len()).unwrap_or(0),
        "enrolledAt": m.rec.as_ref().map(|r| r.created_at).unwrap_or(0),
        "attemptsLeft": attempts_left(m.rec.as_ref()),
        "maxAttempts": MAX_FREE_ATTEMPTS,
        "lockoutMs": m.rec.as_ref().map(|r| lockout_remaining(r, now)).unwrap_or(0),
        "threshold": MATCH_THRESHOLD,
        "pinLength": PIN_LENGTH,
    })
}

fn fallback_status() -> Value {
    json!({ "supported": false, "enabled": false, "locked": false })
}

fn reply(m: &Manager, body: Value) -> Value {
    with_fields(body, json!({ "status": status(m) }))
}

fn emit_event(app: &AppHandle, m: &Manager, kind: &str, reason: &str) {
    util::emit(
        app,
        "facelock:event",
        json!({ "type": kind, "reason": reason, "status": status(m) }),
    );
}

/// True when Face Lock is enabled and currently holding the app shut. Push-to-
/// talk reads this so a held key cannot make the app listen behind the lock.
pub fn is_enabled_locked() -> bool {
    let m = lock_state();
    m.locked && m.rec.is_some()
}

/// Public hook for the shell: Windows lock / sleep should re-lock the app even
/// when no IPC call happens. `reason` is `system-lock` / `system-sleep`.
pub fn lock_on_system(app: &AppHandle, reason: &str) -> bool {
    let mut m = lock_state();
    lock_now(app, &mut m, reason)
}

fn lock_now(app: &AppHandle, m: &mut Manager, reason: &str) -> bool {
    if m.rec.is_none() {
        return false;
    }
    if m.locked {
        return true;
    }
    m.locked = true;
    m.ticket = None;
    emit_event(app, m, "locked", reason);
    // Presence / gesture stop while the app is locked (Electron's onChange hooks).
    let handle = app.clone();
    std::thread::spawn(move || {
        crate::presence::handle_lock(&handle);
        crate::gesture::handle_lock(&handle);
    });
    true
}

fn gate(m: &Manager) -> Option<Value> {
    if m.rec.is_none() {
        return Some(reply(m, json!({ "ok": false, "reason": "not_enabled" })));
    }
    if let Some(rec) = m.rec.as_ref() {
        if lockout_remaining(rec, util::now_ms_i64()) > 0 {
            return Some(reply(m, json!({ "ok": false, "reason": "lockout" })));
        }
    }
    None
}

fn settle(app: &AppHandle, m: &mut Manager, ok: bool, purpose: &str, extra: Value) -> Value {
    let now = util::now_ms_i64();
    if !ok {
        if let Some(rec) = m.rec.as_mut() {
            let (fail_count, lockout_until) = register_failure(rec, now);
            rec.fail_count = fail_count;
            rec.lockout_until = lockout_until;
            // Failing to write must not drop the in-memory guard for the
            // rest of this session (same note as the JS).
            let _ = save_record(rec);
        }
        return reply(m, with_fields(json!({ "ok": false }), extra));
    }
    let had_failures = m
        .rec
        .as_ref()
        .map(|r| r.fail_count > 0 || r.lockout_until > 0)
        .unwrap_or(false);
    if had_failures {
        if let Some(rec) = m.rec.as_mut() {
            rec.fail_count = 0;
            rec.lockout_until = 0;
            let _ = save_record(rec);
        }
    }
    if purpose == "manage" {
        let token = random_hex(24);
        m.ticket = Some((token.clone(), now.saturating_add(TICKET_TTL_MS)));
        return reply(m, with_fields(with_fields(json!({ "ok": true }), extra), json!({ "ticket": token })));
    }
    let was_locked = m.locked;
    m.locked = false;
    if was_locked {
        emit_event(app, m, "unlocked", "verified");
    }
    reply(m, with_fields(json!({ "ok": true }), extra))
}

// ── channel handlers ─────────────────────────────────────────────────────────

fn verify_face(app: &AppHandle, args: &Value) -> Value {
    let purpose = args.get("purpose").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let embeddings = args.get("embeddings").cloned().unwrap_or(Value::Null);
    let mut m = lock_state();
    if let Some(g) = gate(&m) {
        return g;
    }
    let Some(rec) = m.rec.clone() else {
        return reply(&m, json!({ "ok": false, "reason": "not_enabled" }));
    };
    let result = match_probes(&embeddings, &rec.templates);
    if result.reason == "bad_input" {
        return reply(&m, json!({ "ok": false, "reason": "bad_input" }));
    }
    let extra = json!({ "score": round3(result.score), "reason": result.reason });
    settle(app, &mut m, result.ok, &purpose, extra)
}

fn verify_pin(app: &AppHandle, args: &Value) -> Value {
    let purpose = args.get("purpose").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let pin = js_string(args.get("pin"));
    let mut m = lock_state();
    if let Some(g) = gate(&m) {
        return g;
    }
    let Some(rec) = m.rec.clone() else {
        return reply(&m, json!({ "ok": false, "reason": "not_enabled" }));
    };
    let ok = pin_matches(&pin, &rec.pin_salt, &rec.pin_hash);
    let extra = json!({ "reason": if ok { "match" } else { "wrong_pin" } });
    settle(app, &mut m, ok, &purpose, extra)
}

fn enroll(app: &AppHandle, args: &Value) -> Value {
    if !is_supported() {
        return json!({ "ok": false, "reason": "unsupported" });
    }
    let mut m = lock_state();
    if m.rec.is_some() {
        let ticket = args.get("ticket").and_then(|v| v.as_str()).unwrap_or("");
        if !m.use_ticket(ticket) {
            return json!({ "ok": false, "reason": "verify_first" });
        }
    }
    let templates = prepare_templates(args.get("templates").unwrap_or(&Value::Null));
    let templates = match templates {
        Ok(t) => t,
        Err(reason) => return json!({ "ok": false, "reason": reason }),
    };
    let pin = js_string(args.get("pin"));
    if !is_valid_pin(&pin) {
        return json!({ "ok": false, "reason": "weak_pin" });
    }
    let now = util::now_ms_i64();
    let (salt, hash) = hash_pin(&pin, None);
    let next = Record {
        templates,
        pin_salt: salt,
        pin_hash: hash,
        created_at: now,
        updated_at: now,
        fail_count: 0,
        lockout_until: 0,
    };
    if !save_record(&next) {
        return json!({ "ok": false, "reason": "save_failed" });
    }
    m.rec = Some(next);
    // The owner just set it up — this session stays open.
    m.locked = false;
    emit_event(app, &m, "changed", "enrolled");
    json!({ "ok": true, "status": status(&m) })
}

fn change_pin(app: &AppHandle, args: &Value) -> Value {
    let mut m = lock_state();
    if m.rec.is_none() {
        return json!({ "ok": false, "reason": "not_enabled" });
    }
    let ticket = args.get("ticket").and_then(|v| v.as_str()).unwrap_or("");
    if !m.use_ticket(ticket) {
        return json!({ "ok": false, "reason": "verify_first" });
    }
    let pin = js_string(args.get("pin"));
    if !is_valid_pin(&pin) {
        return json!({ "ok": false, "reason": "weak_pin" });
    }
    let (salt, hash) = hash_pin(&pin, None);
    let now = util::now_ms_i64();
    let next = match m.rec.as_ref() {
        Some(rec) => Record {
            templates: rec.templates.clone(),
            pin_salt: salt,
            pin_hash: hash,
            created_at: rec.created_at,
            updated_at: now,
            fail_count: rec.fail_count,
            lockout_until: rec.lockout_until,
        },
        None => return json!({ "ok": false, "reason": "not_enabled" }),
    };
    if !save_record(&next) {
        return json!({ "ok": false, "reason": "save_failed" });
    }
    m.rec = Some(next);
    emit_event(app, &m, "changed", "pin");
    json!({ "ok": true, "status": status(&m) })
}

fn disable(app: &AppHandle, args: &Value) -> Value {
    let mut m = lock_state();
    if m.rec.is_none() {
        return json!({ "ok": true, "status": status(&m) });
    }
    let ticket = args.get("ticket").and_then(|v| v.as_str()).unwrap_or("");
    if !m.use_ticket(ticket) {
        return json!({ "ok": false, "reason": "verify_first" });
    }
    let path = file_path();
    if path.exists() {
        if std::fs::remove_file(&path).is_err() {
            return json!({ "ok": false, "reason": "save_failed" });
        }
    }
    m.rec = None;
    m.locked = false;
    m.ticket = None;
    emit_event(app, &m, "changed", "disabled");
    json!({ "ok": true, "status": status(&m) })
}

fn lock_now_channel(app: &AppHandle) -> Value {
    let mut m = lock_state();
    let ok = lock_now(app, &mut m, "manual");
    json!({ "ok": ok, "status": status(&m) })
}

fn run(app: &AppHandle, label: &str, channel: &str, args: &[Value]) -> Value {
    // Status is read-only and every window needs it (voice must stay quiet in
    // a sub-window too), so it skips the main-window check.
    if channel == "facelock:status" {
        let m = lock_state();
        return status(&m);
    }
    if label != "main" {
        return json!({ "ok": false, "reason": "forbidden" });
    }
    let opts = args.first().cloned().unwrap_or(Value::Null);
    let opts = if opts.is_object() { opts } else { json!({}) };
    match channel {
        "facelock:verify-face" => verify_face(app, &opts),
        "facelock:verify-pin" => verify_pin(app, &opts),
        "facelock:enroll" => enroll(app, &opts),
        "facelock:change-pin" => change_pin(app, &opts),
        "facelock:disable" => disable(app, &opts),
        "facelock:lock-now" => lock_now_channel(app),
        _ => json!({ "ok": false, "reason": "unavailable" }),
    }
}

pub async fn dispatch(
    app: &AppHandle,
    window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    match channel {
        "facelock:status"
        | "facelock:verify-face"
        | "facelock:verify-pin"
        | "facelock:enroll"
        | "facelock:change-pin"
        | "facelock:disable"
        | "facelock:lock-now" => {}
        _ => return None,
    }

    // scrypt (16 MB, ~0.3 s) and DPAPI (PowerShell) are blocking: keep them off
    // the async runtime and turn a crashed worker into a safe answer.
    let app = app.clone();
    let label = window.label().to_string();
    let channel = channel.to_string();
    let args = args.to_vec();
    let fallback_channel = channel.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || run(&app, &label, &channel, &args)).await;
    Some(match joined {
        Ok(value) => Ok(value),
        Err(_) => Ok(if fallback_channel == "facelock:status" {
            fallback_status()
        } else {
            json!({ "ok": false, "reason": "unavailable" })
        }),
    })
}
