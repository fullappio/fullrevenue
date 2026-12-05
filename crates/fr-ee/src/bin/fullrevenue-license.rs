//! FullRevenue Enterprise (ee/LICENSE). Makes the licence signing key pair and issues licence keys
//! (port of `ee/scripts/license-keygen.ts` and `ee/scripts/license-issue.ts`).
//!
//! ```sh
//! # A new key pair: the private seed (base64) on stdout, the public key on stderr. Pin the public
//! # key in `crates/fr-ee/src/license.rs` `LICENSE_PUBLIC_KEYS`; keep the seed out of every repo.
//! cargo run -p fr-ee --bin fullrevenue-license -- keygen
//!
//! # A licence, signed with the seed read from stdin; the key (`frl1_…`) goes to stdout.
//! printf %s "$FULLREVENUE_LICENSE_SIGNING_KEY" | cargo run -p fr-ee --bin fullrevenue-license -- \
//!   issue --licensee "Acme Inc." [--days 365 | --perpetual] [--features sso,scim] \
//!   [--edition self-hosted|cloud|any] [--max-orgs 1]
//!
//! # The public key of a seed read from stdin, to check which key a seed belongs to.
//! printf %s "$FULLREVENUE_LICENSE_SIGNING_KEY" | cargo run -p fr-ee --bin fullrevenue-license -- public-key
//!
//! # Whether a licence key (stdin) verifies against the keys built into this server, and what it grants.
//! printf %s "$FULLREVENUE_LICENSE_KEY" | cargo run -p fr-ee --bin fullrevenue-license -- check
//! ```

use std::io::{Read as _, Write as _};
use std::process::ExitCode;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::SigningKey;
use fr_ee::{FEATURES, LicensePayload, issue_license};

/// 9999-12-31T23:59:59Z: what `--perpetual` writes as `expires_at`.
const PERPETUAL_EXPIRES_AT_MS: i64 = 253_402_300_799_000;
const DAY_MS: i64 = 86_400_000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keygen") => keygen(),
        Some("issue") => issue(&args[1..]),
        Some("public-key") => read_seed().map(|seed| {
            println!("{}", public_key(&seed));
        }),
        Some("check") => check(),
        _ => Err("usage: fullrevenue-license keygen | issue --licensee <name> [--days N | --perpetual] \
                  [--features a,b] [--edition self-hosted|cloud|any] [--max-orgs N] | public-key | check"
            .to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn public_key(seed: &[u8; 32]) -> String {
    STANDARD.encode(SigningKey::from_bytes(seed).verifying_key().to_bytes())
}

fn keygen() -> Result<(), String> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|error| format!("no random source: {error}"))?;
    eprintln!(
        "Public key (pin in crates/fr-ee/src/license.rs LICENSE_PUBLIC_KEYS): {}",
        public_key(&seed)
    );
    let mut out = std::io::stdout();
    out.write_all(STANDARD.encode(seed).as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| error.to_string())
}

fn check() -> Result<(), String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| error.to_string())?;
    let now = chrono::Utc::now().timestamp_millis();
    let state = fr_ee::check_license(Some(input.trim()), false, None, now, None);
    println!(
        "mode: {:?}\nlicensee: {}\nfeatures: {}\nmax_orgs: {}\nexpires_at: {}\nmessage: {}",
        state.mode,
        state.licensee.as_deref().unwrap_or("-"),
        state.features.join(", "),
        state
            .max_orgs
            .map_or_else(|| "any".to_owned(), |max| max.to_string()),
        state
            .expires_at
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map_or_else(|| "-".to_owned(), |at| at.to_rfc3339()),
        state.message.as_deref().unwrap_or("-"),
    );
    if state.mode == fr_ee::LicenseMode::Licensed {
        Ok(())
    } else {
        Err("The licence does not verify.".into())
    }
}

fn read_seed() -> Result<[u8; 32], String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| error.to_string())?;
    let input = input.trim();
    if input.is_empty() {
        return Err("Pipe the private key seed into stdin.".into());
    }
    let bytes = STANDARD
        .decode(input)
        .map_err(|_| "The seed is not base64.".to_owned())?;
    bytes
        .try_into()
        .map_err(|_| "The seed is not 32 bytes.".to_owned())
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let position = args.iter().position(|arg| arg == &format!("--{name}"))?;
    args.get(position + 1).map(String::as_str)
}

fn issue(args: &[String]) -> Result<(), String> {
    let seed = read_seed()?;
    let licensee = flag(args, "licensee")
        .filter(|name| !name.trim().is_empty())
        .ok_or("--licensee is required.")?;
    let features: Vec<String> = flag(args, "features")
        .unwrap_or("*")
        .split(',')
        .map(str::trim)
        .filter(|feature| !feature.is_empty())
        .map(str::to_owned)
        .collect();
    let unknown: Vec<&str> = features
        .iter()
        .map(String::as_str)
        .filter(|feature| *feature != "*" && !FEATURES.contains(feature))
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "Unknown features: {}. Known: {}.",
            unknown.join(", "),
            FEATURES.join(", ")
        ));
    }
    let edition = flag(args, "edition").unwrap_or("any");
    if !["self-hosted", "cloud", "any"].contains(&edition) {
        return Err("--edition is self-hosted, cloud or any.".into());
    }
    let max_orgs = match flag(args, "max-orgs") {
        Some(value) => Some(
            value
                .parse::<i64>()
                .map_err(|_| "--max-orgs is a number.")?,
        ),
        None => None,
    };
    let now = chrono::Utc::now().timestamp_millis();
    let expires_at = if args.iter().any(|arg| arg == "--perpetual") {
        PERPETUAL_EXPIRES_AT_MS
    } else {
        let days = flag(args, "days")
            .unwrap_or("365")
            .parse::<i64>()
            .map_err(|_| "--days is a number.")?;
        now + days * DAY_MS
    };
    let payload = LicensePayload {
        v: 1,
        id: format!("lic_{}", radix36(now as u64)),
        licensee: licensee.trim().to_owned(),
        features,
        max_orgs,
        edition: Some(edition.to_owned()),
        issued_at: now,
        expires_at,
    };
    println!("{}", issue_license(&seed, &payload));
    Ok(())
}

/// `now.toString(36)`.
fn radix36(mut value: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[(value % 36) as usize]);
        value /= 36;
        if value == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).expect("ascii digits")
}
