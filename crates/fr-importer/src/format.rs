//! Archive bytes, ported from `apps/server/src/services/archive/format.ts`: gzip, SHA-256,
//! order-independent table checksums, PBKDF2 + AES-256-GCM for secrets, and a plain ustar tar.
//!
//! Everything uses pure-Rust crates (`flate2` over `miniz_oxide`, `sha2`, `aes-gcm`, `pbkdf2`),
//! so the same code runs on Cloudflare Workers (wasm32), in the self-host binary and in the CLI.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, aes::cipher::consts::U12};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use pbkdf2::pbkdf2_hmac;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use thiserror::Error;

/// The checksum of an empty table sum.
pub const ZERO_SUM: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The most PBKDF2 rounds Cloudflare Workers allow, and what every export uses.
pub const KDF_ITERATIONS: u32 = 100_000;

/// `add_sums`/`add_rows` add modulo 2^256, so they can never panic or overflow.
const MODULUS_BYTES: usize = 32;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum FormatError {
    #[error("gzip: {0}")]
    Gzip(String),
    #[error("the checksum {0:?} is not 64 hexadecimal characters")]
    BadSum(String),
    #[error("the key derivation must be PBKDF2 with SHA-256")]
    UnsupportedKdf,
    #[error("the key derivation's {0} rounds are outside 1..=10000000")]
    BadIterations(u32),
    #[error("the key derivation salt is not base64: {0}")]
    BadSalt(String),
    #[error("the secrets file's IV is not 12 bytes")]
    BadIv,
    #[error("the secrets file is not base64: {0}")]
    BadBase64(String),
    #[error("AES-256-GCM: {0}")]
    Crypto(String),
    #[error("no system randomness: {0}")]
    Random(String),
    #[error("json: {0}")]
    Json(String),
    #[error("the tar entry name {0:?} is too long or has no slash to split")]
    TarName(String),
    #[error("unknown archive table {0}")]
    UnknownTable(String),
    #[error("{0} needs more than 9999 table files; export it in several projects")]
    TooManyParts(String),
}

impl From<serde_json::Error> for FormatError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e.to_string())
    }
}

/// Why a secrets file could not be opened. The messages are the ones the API returns.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum PassphraseError {
    #[error("The secrets file is damaged.")]
    Damaged,
    #[error("The export passphrase is wrong: the secrets could not be decrypted.")]
    WrongPassphrase,
}

/* ---- gzip ---- */

pub fn gzip(bytes: &[u8]) -> Result<Vec<u8>, FormatError> {
    let mut out = GzEncoder::new(Vec::new(), Compression::default());
    out.write_all(bytes)
        .map_err(|e| FormatError::Gzip(e.to_string()))?;
    out.finish().map_err(|e| FormatError::Gzip(e.to_string()))
}

pub fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::new();
    GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .map_err(|e| FormatError::Gzip(e.to_string()))?;
    Ok(out)
}

/* ---- hashes and table checksums ---- */

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&sha256(bytes))
}

fn parse_sum(sum: &str) -> Result<[u8; MODULUS_BYTES], FormatError> {
    if sum.len() != MODULUS_BYTES * 2 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(FormatError::BadSum(sum.to_string()));
    }
    let mut out = [0u8; MODULUS_BYTES];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&sum[i * 2..i * 2 + 2], 16)
            .map_err(|_| FormatError::BadSum(sum.to_string()))?;
    }
    Ok(out)
}

/// Big-endian addition of two 256-bit numbers, dropping the carry: modulo 2^256.
fn add_digest(sum: &mut [u8; MODULUS_BYTES], digest: &[u8; MODULUS_BYTES]) {
    let mut carry = 0u16;
    for i in (0..MODULUS_BYTES).rev() {
        let v = u16::from(sum[i]) + u16::from(digest[i]) + carry;
        sum[i] = (v & 0xff) as u8;
        carry = v >> 8;
    }
}

fn sum_string(sum: &[u8; MODULUS_BYTES]) -> String {
    hex(sum)
}

/// A table's checksum: the sum, modulo 2^256, of the SHA-256 of every row line. The order of rows
/// and the way they are split into files do not change it.
pub fn add_rows(sum: &str, lines: &[String]) -> Result<String, FormatError> {
    let mut acc = parse_sum(sum)?;
    for line in lines {
        add_digest(&mut acc, &sha256(line.as_bytes()));
    }
    Ok(sum_string(&acc))
}

/// Two table checksums added (rows split between two sets, such as rows loaded and rows left out).
pub fn add_sums(a: &str, b: &str) -> Result<String, FormatError> {
    let mut acc = parse_sum(a)?;
    add_digest(&mut acc, &parse_sum(b)?);
    Ok(sum_string(&acc))
}

/// JSON Lines bytes: one trailing newline, or nothing at all for an empty file.
pub fn lines_to_bytes(lines: &[String]) -> Vec<u8> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out.into_bytes()
}

/// The lines of a JSON Lines file; blank lines are dropped.
pub fn bytes_to_lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/* ---- Passphrase encryption of the secrets files ---- */

/// The key derivation an archive records in its manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Kdf {
    pub name: String,
    pub hash: String,
    pub iterations: u32,
    /// Base64 of the 16-byte salt.
    pub salt: String,
}

pub fn random_bytes<const N: usize>() -> Result<[u8; N], FormatError> {
    let mut out = [0u8; N];
    getrandom::getrandom(&mut out).map_err(|e| FormatError::Random(e.to_string()))?;
    Ok(out)
}

pub fn new_kdf() -> Result<Kdf, FormatError> {
    Ok(Kdf {
        name: "PBKDF2".into(),
        hash: "SHA-256".into(),
        iterations: KDF_ITERATIONS,
        salt: BASE64.encode(random_bytes::<16>()?),
    })
}

/// The 32-byte AES key a passphrase derives, exactly as WebCrypto's `deriveBits` does.
pub fn passphrase_key(passphrase: &str, kdf: &Kdf) -> Result<[u8; 32], FormatError> {
    if kdf.name != "PBKDF2" || kdf.hash != "SHA-256" {
        return Err(FormatError::UnsupportedKdf);
    }
    if kdf.iterations == 0 || kdf.iterations > 10_000_000 {
        return Err(FormatError::BadIterations(kdf.iterations));
    }
    let salt = BASE64
        .decode(&kdf.salt)
        .map_err(|e| FormatError::BadSalt(e.to_string()))?;
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, kdf.iterations, &mut key);
    Ok(key)
}

/// The secrets file's JSON shape, matching WebCrypto's output: `{ alg, iv, data }`, base64.
#[derive(Serialize, serde::Deserialize)]
struct SealedBox {
    alg: String,
    iv: String,
    data: String,
}

/// A secrets file: `{ iv, data }` JSON, AES-256-GCM with the passphrase-derived key.
pub fn encrypt_json<T: Serialize>(raw: &[u8; 32], value: &T) -> Result<Vec<u8>, FormatError> {
    let cipher = Aes256Gcm::new_from_slice(raw).map_err(|e| FormatError::Crypto(e.to_string()))?;
    let iv = random_bytes::<12>()?;
    let plaintext = serde_json::to_vec(value)?;
    let sealed = cipher
        .encrypt(&Nonce::<U12>::from(iv), plaintext.as_slice())
        .map_err(|e| FormatError::Crypto(e.to_string()))?;
    Ok(serde_json::to_vec(&SealedBox {
        alg: "A256GCM".into(),
        iv: BASE64.encode(iv),
        data: BASE64.encode(sealed),
    })?)
}

/// Opens a secrets file. A file that is not the right JSON is damaged; anything that fails after
/// that (the GCM tag, then the JSON inside) means the passphrase is wrong.
pub fn decrypt_json<T: DeserializeOwned>(
    raw: &[u8; 32],
    file: &[u8],
) -> Result<T, PassphraseError> {
    let file = std::str::from_utf8(file).map_err(|_| PassphraseError::Damaged)?;
    let sealed: SealedBox = serde_json::from_str(file).map_err(|_| PassphraseError::Damaged)?;
    let iv = BASE64
        .decode(&sealed.iv)
        .map_err(|_| PassphraseError::Damaged)?;
    let iv: [u8; 12] = iv.try_into().map_err(|_| PassphraseError::Damaged)?;
    let data = BASE64
        .decode(&sealed.data)
        .map_err(|_| PassphraseError::Damaged)?;
    let cipher = Aes256Gcm::new_from_slice(raw).map_err(|_| PassphraseError::WrongPassphrase)?;
    let plaintext = cipher
        .decrypt(&Nonce::<U12>::from(iv), data.as_slice())
        .map_err(|_| PassphraseError::WrongPassphrase)?;
    serde_json::from_slice(&plaintext).map_err(|_| PassphraseError::WrongPassphrase)
}

/// A random passphrase (for moves, where the CLI or server holds it in memory and never shows it):
/// 24 random bytes in base64 without the characters a shell or a URL would mangle.
pub fn random_passphrase() -> Result<String, FormatError> {
    let bytes = random_bytes::<24>()?;
    Ok(BASE64
        .encode(bytes)
        .chars()
        .map(|c| if matches!(c, '+' | '/' | '=') { 'x' } else { c })
        .collect())
}

/* ---- tar ---- */

/// One file of a tar, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarEntry {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A ustar header, 512 bytes, as `format.ts` writes it: mode 0644, uid and gid 0, mtime in
/// seconds, a prefix field for names over 100 bytes.
pub fn tar_header(name: &str, size: usize, mtime_ms: i64) -> Result<[u8; 512], FormatError> {
    let mut h = [0u8; 512];
    let put = |h: &mut [u8; 512], s: &str, off: usize, len: usize| {
        let b = s.as_bytes();
        let n = b.len().min(len);
        h[off..off + n].copy_from_slice(&b[..n]);
    };
    let octal = |n: i64, len: usize| format!("{n:0width$o}\0", width = len - 1);
    if name.len() > 100 {
        // The ustar prefix field: split at the last slash within its 155 bytes.
        let cut = name.as_bytes()[..name.len().min(156)]
            .iter()
            .rposition(|b| *b == b'/')
            .ok_or_else(|| FormatError::TarName(name.to_string()))?;
        put(&mut h, &name[cut + 1..], 0, 100);
        put(&mut h, &name[..cut], 345, 155);
    } else {
        put(&mut h, name, 0, 100);
    }
    put(&mut h, &octal(0o644, 8), 100, 8);
    put(&mut h, &octal(0, 8), 108, 8);
    put(&mut h, &octal(0, 8), 116, 8);
    put(&mut h, &octal(size as i64, 12), 124, 12);
    put(&mut h, &octal(mtime_ms.div_euclid(1000), 12), 136, 12);
    put(&mut h, "        ", 148, 8);
    put(&mut h, "0", 156, 1);
    put(&mut h, "ustar\0", 257, 6);
    put(&mut h, "00", 263, 2);
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    put(&mut h, &format!("{sum:06o}\0 "), 148, 8);
    Ok(h)
}

/// A whole archive as one tar. The caller decides the order; the export puts `manifest.json`
/// first so a reader that stops early finds it at once.
pub fn tar(entries: &[TarEntry], mtime_ms: i64) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::new();
    for entry in entries {
        out.extend_from_slice(&tar_header(&entry.name, entry.bytes.len(), mtime_ms)?);
        out.extend_from_slice(&entry.bytes);
        let pad = (512 - entry.bytes.len() % 512) % 512;
        out.resize(out.len() + pad, 0);
    }
    // Two zero blocks end a tar.
    out.resize(out.len() + 1024, 0);
    Ok(out)
}

/// Reads a tar into its files, in order. Like `untar` in `format.ts`, it understands ustar names
/// and their prefix field; the archive's own names are short enough for both fields.
pub fn untar(bytes: &[u8]) -> Result<Vec<TarEntry>, FormatError> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + 512 <= bytes.len() {
        let header = &bytes[off..off + 512];
        if header.iter().all(|b| *b == 0) {
            break;
        }
        let field = |start: usize, len: usize| -> String {
            let raw = &header[start..start + len];
            let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
            String::from_utf8_lossy(&raw[..end]).to_string()
        };
        let name = field(0, 100);
        let prefix = field(345, 155);
        let name = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let size_text = field(124, 12);
        let size = usize::from_str_radix(size_text.trim(), 8)
            .map_err(|_| FormatError::TarName(name.clone()))?;
        let start = off + 512;
        let end = start
            .checked_add(size)
            .filter(|e| *e <= bytes.len())
            .ok_or_else(|| FormatError::TarName(name.clone()))?;
        out.push(TarEntry {
            name,
            bytes: bytes[start..end].to_vec(),
        });
        off = start + size.div_ceil(512) * 512;
    }
    Ok(out)
}

/// Lowercase hex, the form every archive checksum and file digest uses.
pub fn is_sum(value: &str) -> bool {
    value.len() == MODULUS_BYTES * 2 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_are_order_independent_and_add_up() {
        let a = vec!["{\"id\":\"a\"}".to_string(), "{\"id\":\"b\"}".to_string()];
        let b = vec!["{\"id\":\"b\"}".to_string(), "{\"id\":\"a\"}".to_string()];
        let sa = add_rows(ZERO_SUM, &a).unwrap();
        let sb = add_rows(ZERO_SUM, &b).unwrap();
        assert_eq!(sa, sb);
        assert_eq!(add_sums(&sa, ZERO_SUM).unwrap(), sa);
        let first = add_rows(ZERO_SUM, &a[..1]).unwrap();
        let second = add_rows(ZERO_SUM, &a[1..]).unwrap();
        assert_eq!(add_sums(&first, &second).unwrap(), sa);
        assert_eq!(add_rows(ZERO_SUM, &[]).unwrap(), ZERO_SUM);
    }

    #[test]
    fn checksums_wrap_modulo_two_to_the_256() {
        let max = "f".repeat(64);
        let mut one = ZERO_SUM.to_string();
        one.replace_range(62..64, "01");
        assert_eq!(add_sums(&max, &one).unwrap(), ZERO_SUM);
    }

    #[test]
    fn json_lines_round_trip() {
        let lines = vec!["{\"a\":1}".to_string(), "{\"b\":2}".to_string()];
        let bytes = lines_to_bytes(&lines);
        assert_eq!(bytes.last(), Some(&b'\n'));
        assert_eq!(bytes_to_lines(&bytes), lines);
        assert!(lines_to_bytes(&[]).is_empty());
        assert!(bytes_to_lines(b"").is_empty());
    }

    #[test]
    fn secrets_round_trip_and_a_wrong_passphrase_is_reported() {
        let kdf = new_kdf().unwrap();
        let key = passphrase_key("correct horse battery staple", &kdf).unwrap();
        let value =
            serde_json::json!({"table":"apps","pk":["app1"],"rows":[{"credentials":{"a":1}}]});
        let file = encrypt_json(&key, &value).unwrap();
        let opened: serde_json::Value = decrypt_json(&key, &file).unwrap();
        assert_eq!(opened, value);
        let other = passphrase_key("wrong", &kdf).unwrap();
        assert_eq!(
            decrypt_json::<serde_json::Value>(&other, &file),
            Err(PassphraseError::WrongPassphrase)
        );
        assert_eq!(
            decrypt_json::<serde_json::Value>(&key, b"not json"),
            Err(PassphraseError::Damaged)
        );
    }

    #[test]
    fn the_kdf_matches_webcrypto() {
        // Derived with WebCrypto: PBKDF2-SHA256("passphrase", base64 salt, 100000 rounds, 256 bits).
        let kdf = Kdf {
            name: "PBKDF2".into(),
            hash: "SHA-256".into(),
            iterations: 100_000,
            salt: "AAECAwQFBgcICQoLDA0ODw==".into(),
        };
        let key = passphrase_key("passphrase", &kdf).unwrap();
        assert_eq!(
            hex(&key),
            "1a7fe2e6e3d4ad1f77e30a53beddc5bf0c8e215b9528af72addc035aeab7ec23"
        );
        assert_eq!(new_kdf().unwrap().iterations, KDF_ITERATIONS);
        assert!(matches!(
            passphrase_key(
                "x",
                &Kdf {
                    name: "scrypt".into(),
                    ..kdf.clone()
                }
            ),
            Err(FormatError::UnsupportedKdf)
        ));
        // A client-supplied manifest cannot make the server burn unbounded CPU.
        assert!(matches!(
            passphrase_key(
                "x",
                &Kdf {
                    iterations: 0,
                    ..kdf.clone()
                }
            ),
            Err(FormatError::BadIterations(0))
        ));
        assert!(matches!(
            passphrase_key(
                "x",
                &Kdf {
                    iterations: 100_000_001,
                    ..kdf.clone()
                }
            ),
            Err(FormatError::BadIterations(100_000_001))
        ));
    }

    #[test]
    fn opens_a_secrets_file_webcrypto_wrote() {
        // Produced by Node's WebCrypto with the same KDF and AES-GCM parameters the TypeScript
        // archive uses: if this opens, a Rust target reads an archive a TS server exported.
        let kdf = Kdf {
            name: "PBKDF2".into(),
            hash: "SHA-256".into(),
            iterations: 100_000,
            salt: "AAECAwQFBgcICQoLDA0ODw==".into(),
        };
        let key = passphrase_key("correct horse battery staple", &kdf).unwrap();
        assert_eq!(
            hex(&key),
            "49d49c25f597846209f0d92e7770ab64e1c75e94b4ce6c509265ee67175d2a1e"
        );
        let file = br#"{"alg":"A256GCM","iv":"AAECAwQFBgcICQoL","data":"GE6+NMkfHvJnCjBrWg9oJa+jE/HeTEJ5Xm2yR0EL7M8jplr/yLLtyCmduE7/uJSy28bmeKu5mUypJvRLEV4sz1t6DYLiNTYspIm2CshyegIZohyg9r9gOoISALqt6umNNgWvsK1BjxzYZ64R0CkMEkTni0Hs6P7ONZWBibOFDOc="}"#;
        let opened: serde_json::Value = decrypt_json(&key, file).unwrap();
        assert_eq!(opened["table"], "apps");
        assert_eq!(opened["pk"][0], "app_1");
        assert_eq!(
            opened["rows"][0]["values"]["secrets"]["stripe_secret_key"],
            "sk_live_1"
        );
    }

    #[test]
    fn a_tar_round_trips_through_a_real_tar_reader() {
        let entries = vec![
            TarEntry {
                name: "manifest.json".into(),
                bytes: b"{}".to_vec(),
            },
            TarEntry {
                name: "tables/customers/0001.jsonl.gz".into(),
                bytes: vec![7; 700],
            },
            TarEntry {
                name: format!("tables/{}/0001.jsonl.gz", "x".repeat(90)),
                bytes: vec![1; 10],
            },
        ];
        let bytes = tar(&entries, 1_700_000_000_000).unwrap();
        assert_eq!(bytes.len() % 512, 0);
        assert_eq!(untar(&bytes).unwrap(), entries);
        let mut archive = tar::Archive::new(bytes.as_slice());
        let names: Vec<String> = archive
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                entries[0].name.clone(),
                entries[1].name.clone(),
                entries[2].name.clone()
            ]
        );
    }

    #[test]
    fn a_random_passphrase_has_no_shell_characters() {
        let p = random_passphrase().unwrap();
        assert_eq!(p.len(), 32);
        assert!(!p.contains(['+', '/', '=']));
    }
}
