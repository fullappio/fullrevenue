//! The bundled example apps behind `GET /v2/projects/{project_id}/apps/{app_id}/sample_app`.
//!
//! "Test your setup with the sample app" downloads the matching example from
//! <https://github.com/fullappio/fullrevenue> with this app's public key, this server's URL and the
//! project's first entitlement filled in. Only public values go in — the same ones the app ships with.
//!
//! The TypeScript builds the zip in `apps/server/src/services/sample-apps/index.ts` (`buildSampleApp`,
//! `edits`, `envFile`) and `zip.ts`; the examples come from `examples.generated.ts`, bundled by
//! `scripts/sample-apps/bundle.mjs`. Here [`EXAMPLES_JSON`] is the same bundle converted by
//! `tools/sample-apps/to-rust.mjs`. Every edit below replaces exactly one occurrence, and a test fails
//! if a regenerated bundle moves an anchor.
//!
//! The archive keeps the same entries, paths and Unix modes as `zip.ts` (`gradlew` stays executable)
//! and compresses them with deflate.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write};
use std::sync::OnceLock;

use base64::Engine as _;
use chrono::{DateTime, Datelike, Timelike, Utc};
use regex::Regex;
use serde::Deserialize;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// `crates/fr-api/src/sample_apps/examples.json`, written by `tools/sample-apps/to-rust.mjs`.
pub(crate) const EXAMPLES_JSON: &str = include_str!("sample_apps/examples.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SamplePlatform {
    Ios,
    Android,
    Flutter,
    ReactNative,
    Web,
}

impl SamplePlatform {
    pub(crate) const ALL: [SamplePlatform; 5] = [
        SamplePlatform::Ios,
        SamplePlatform::Android,
        SamplePlatform::Flutter,
        SamplePlatform::ReactNative,
        SamplePlatform::Web,
    ];

    /// The key the API, the bundle and the zip's root use.
    pub(crate) fn key(self) -> &'static str {
        match self {
            SamplePlatform::Ios => "ios",
            SamplePlatform::Android => "android",
            SamplePlatform::Flutter => "flutter",
            SamplePlatform::ReactNative => "react_native",
            SamplePlatform::Web => "web",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|platform| platform.key() == value)
    }
}

/// `SAMPLE_APPS` (`services/sample-apps/index.ts`), in the list's order. The store settings response
/// (`app_subresources.rs`) carries its own copy of the same table, so this one is only the bundle's
/// checked-in metadata; both are tested against the platform keys.
#[allow(dead_code)] // asserted against `examples.json` in the tests
pub(crate) const SAMPLE_APPS: [(&str, &str, &str); 5] = [
    ("ios", "iOS (SwiftUI)", "mobile/ios-swiftui"),
    (
        "android",
        "Android (Jetpack Compose)",
        "mobile/android-compose",
    ),
    ("flutter", "Flutter", "mobile/flutter"),
    (
        "react_native",
        "React Native (Expo)",
        "mobile/react-native-expo",
    ),
    ("web", "Web (purchases-js)", "web/purchases-js-vite"),
];

/// Which samples can buy with an app of this type: its SDK and store. The Test Store works with all.
pub(crate) fn sample_platforms_for(app_type: &str) -> &'static [SamplePlatform] {
    match app_type {
        "test_store" => &[
            SamplePlatform::Ios,
            SamplePlatform::Android,
            SamplePlatform::Flutter,
            SamplePlatform::ReactNative,
            SamplePlatform::Web,
        ],
        "app_store" => &[
            SamplePlatform::Ios,
            SamplePlatform::Flutter,
            SamplePlatform::ReactNative,
        ],
        "play_store" => &[
            SamplePlatform::Android,
            SamplePlatform::Flutter,
            SamplePlatform::ReactNative,
        ],
        "rc_billing" => &[SamplePlatform::Web],
        _ => &[],
    }
}

#[derive(Debug, Deserialize)]
struct Bundle {
    commit: String,
    /// `platform → { name, example, files: [[path, mode, "t" | "b", data]] }`.
    sample_apps: HashMap<String, BundledSample>,
}

#[derive(Debug, Deserialize)]
struct BundledSample {
    #[allow(dead_code)] // the name is part of the metadata the asset carries
    name: String,
    example: String,
    /// `[path, mode, "t" text | "b" base64, data]`, in the example's git order.
    files: Vec<(String, u32, String, String)>,
}

fn bundle() -> &'static Bundle {
    static BUNDLE: OnceLock<Bundle> = OnceLock::new();
    BUNDLE.get_or_init(|| {
        serde_json::from_str(EXAMPLES_JSON).expect("the embedded sample-app bundle is valid JSON")
    })
}

/// The values a download is built from. `entitlement` is the project's first entitlement's lookup key
/// (the TypeScript's `ent?.key ?? null`).
pub(crate) struct SampleInput<'a> {
    pub platform: SamplePlatform,
    pub app_type: &'a str,
    pub app_name: &'a str,
    pub public_key: &'a str,
    pub server_url: &'a str,
    pub entitlement: Option<&'a str>,
    pub now: DateTime<Utc>,
}

pub(crate) struct SampleDownload {
    pub filename: String,
    pub data: Vec<u8>,
    pub commit: String,
}

/// `buildSampleApp`: apply the platform's edits and env, then zip the example under its root folder.
pub(crate) fn build(input: &SampleInput<'_>) -> Result<SampleDownload, String> {
    let bundle = bundle();
    let sample = bundle
        .sample_apps
        .get(input.platform.key())
        .ok_or_else(|| format!("no bundled example for {}", input.platform.key()))?;
    let root = sample
        .example
        .rsplit('/')
        .next()
        .filter(|root| !root.is_empty())
        .ok_or_else(|| format!("bundled example for {} has no folder", input.platform.key()))?;

    let mut text: HashMap<&str, &str> = HashMap::new();
    for (path, _, kind, data) in &sample.files {
        if kind == "t" {
            text.insert(path, data);
        }
    }

    let mut edited: HashMap<&str, String> = HashMap::new();
    for (file, find, replacement) in edits(input) {
        // Each edit sees the previous ones (`text.set(file, …)` in the TypeScript), so two edits in
        // one file do not overwrite each other.
        let source = match edited.get(file) {
            Some(current) => current.clone(),
            None => text
                .get(file)
                .ok_or_else(|| {
                    format!("sample {}: {file} is not a text file", input.platform.key())
                })?
                .to_string(),
        };
        match find {
            Find::Literal(find) => {
                let hits = source.matches(find).count();
                if hits != 1 {
                    return Err(format!(
                        "sample {}: expected one \"{find}\" in {file}, found {hits}",
                        input.platform.key()
                    ));
                }
                edited.insert(file, source.replacen(find, &replacement, 1));
            }
            Find::Pattern(pattern) => {
                let regex = Regex::new(pattern).map_err(|error| {
                    format!("sample {}: {pattern}: {error}", input.platform.key())
                })?;
                let hits = regex.find_iter(&source).count();
                if hits != 1 {
                    return Err(format!(
                        "sample {}: expected one /{pattern}/ in {file}, found {hits}",
                        input.platform.key()
                    ));
                }
                edited.insert(
                    file,
                    regex
                        .replace(&source, regex::NoExpand(&replacement))
                        .into_owned(),
                );
            }
        }
    }

    if let Some(env) = env_file(input) {
        let example = text.get(".env.example").copied().unwrap_or("");
        edited.insert(".env", set_env(example, &env) + "\n");
    }

    let mut entries: Vec<(&str, Vec<u8>, u32)> = Vec::with_capacity(sample.files.len() + 1);
    for (path, mode, kind, data) in &sample.files {
        let bytes = if kind == "t" {
            match edited.get(path.as_str()) {
                Some(replaced) => replaced.as_bytes().to_vec(),
                None => data.as_bytes().to_vec(),
            }
        } else {
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|error| format!("sample {}: {path}: {error}", input.platform.key()))?
        };
        entries.push((path.as_str(), bytes, *mode));
    }
    if let Some(env) = edited.get(".env") {
        entries.push((".env", env.as_bytes().to_vec(), 0o644));
    }

    let data = zip(root, &entries, input.now)?;
    Ok(SampleDownload {
        filename: format!("fullrevenue-{root}-{}.zip", slug(input.app_name)),
        data,
        commit: bundle.commit.clone(),
    })
}

enum Find {
    Literal(&'static str),
    Pattern(&'static str),
}

/// Text edits per platform: `(file, exact text in the example, replacement)`. Each must match once.
fn edits(input: &SampleInput<'_>) -> Vec<(&'static str, Find, String)> {
    let quote = |value: &str| serde_json::to_string(value).unwrap_or_default();
    let ios_config = "FullRevenuePaywall/FullRevenueConfig.swift";
    let paywall_config = "app/src/main/java/com/example/fullrevenue/paywall/PaywallConfig.kt";
    match input.platform {
        SamplePlatform::Ios => {
            let mut out = vec![
                (
                    ios_config,
                    Find::Literal(
                        r#"static let serverURL = URL(string: "http://localhost:8787")!"#,
                    ),
                    format!(
                        "static let serverURL = URL(string: {})!",
                        quote(input.server_url)
                    ),
                ),
                (
                    ios_config,
                    Find::Literal(r#"static let apiKey = "test_replace_me""#),
                    format!("static let apiKey = {}", quote(input.public_key)),
                ),
            ];
            if let Some(entitlement) = input.entitlement {
                out.push((
                    ios_config,
                    Find::Literal(r#"static let entitlement = "pro""#),
                    format!("static let entitlement = {}", quote(entitlement)),
                ));
            }
            out
        }
        SamplePlatform::Android => {
            let mut out = vec![
                (
                    "gradle.properties",
                    Find::Pattern(r"(?m)^fullrevenue\.serverUrl=.*$"),
                    format!("fullrevenue.serverUrl={}", for_emulator(input.server_url)),
                ),
                (
                    "gradle.properties",
                    Find::Pattern(r"(?m)^fullrevenue\.apiKey=.*$"),
                    format!("fullrevenue.apiKey={}", input.public_key),
                ),
            ];
            if let Some(entitlement) = input.entitlement {
                out.push((
                    paywall_config,
                    Find::Literal(r#"const val ENTITLEMENT = "pro""#),
                    format!("const val ENTITLEMENT = {}", quote(entitlement)),
                ));
            }
            out
        }
        SamplePlatform::Flutter => match input.entitlement {
            Some(entitlement) => vec![(
                "lib/fullrevenue.dart",
                Find::Literal("const entitlement = 'pro';"),
                format!("const entitlement = {};", quote(entitlement)),
            )],
            None => Vec::new(),
        },
        SamplePlatform::ReactNative => match input.entitlement {
            Some(entitlement) => vec![(
                "config.ts",
                Find::Literal(r#"entitlement: "pro","#),
                format!("entitlement: {},", quote(entitlement)),
            )],
            None => Vec::new(),
        },
        SamplePlatform::Web => match input.entitlement {
            Some(entitlement) => vec![(
                "src/fullrevenue.ts",
                Find::Literal(r#"export const ENTITLEMENT = "pro";"#),
                format!("export const ENTITLEMENT = {};", quote(entitlement)),
            )],
            None => Vec::new(),
        },
    }
}

/// The Android emulator reaches the host computer as 10.0.2.2, not localhost.
fn for_emulator(url: &str) -> String {
    static LOCAL: OnceLock<Regex> = OnceLock::new();
    let local = LOCAL.get_or_init(|| {
        Regex::new(r"^(https?)://(localhost|127\.0\.0\.1)([:/]|$)").expect("the emulator regex")
    });
    local.replace(url, "${1}://10.0.2.2${3}").into_owned()
}

/// The `.env` the cross-platform samples read: the server URL and the key under this app's store.
fn env_file(input: &SampleInput<'_>) -> Option<Vec<(String, String)>> {
    let store = match input.app_type {
        "app_store" => Some("IOS"),
        "play_store" => Some("ANDROID"),
        _ => None,
    };
    let (url_key, api_key, prefix) = match input.platform {
        SamplePlatform::Flutter => ("FULLREVENUE_URL", "FULLREVENUE_API_KEY", "FULLREVENUE_"),
        SamplePlatform::ReactNative => (
            "EXPO_PUBLIC_FULLREVENUE_URL",
            "EXPO_PUBLIC_FULLREVENUE_API_KEY",
            "EXPO_PUBLIC_FULLREVENUE_",
        ),
        SamplePlatform::Web => (
            "VITE_FULLREVENUE_URL",
            "VITE_FULLREVENUE_API_KEY",
            "VITE_FULLREVENUE_",
        ),
        SamplePlatform::Ios | SamplePlatform::Android => return None,
    };
    let mut out = vec![
        (url_key.to_owned(), input.server_url.to_owned()),
        (
            api_key.to_owned(),
            if store.is_some() {
                String::new()
            } else {
                input.public_key.to_owned()
            },
        ),
    ];
    // The store-specific key is the general one's name with the store before `_KEY`.
    if let Some(store) = store {
        out.push((format!("{prefix}{store}_KEY"), input.public_key.to_owned()));
    }
    Some(out)
}

/// `setEnv`: replace the named variables in place (the example documents them), append the missing.
fn set_env(example: &str, values: &[(String, String)]) -> String {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<String> = example
        .split('\n')
        .map(|line| {
            let Some((key, _)) = line.split_once('=') else {
                return line.to_owned();
            };
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                return line.to_owned();
            }
            match values.iter().find(|(name, _)| *name == key) {
                Some((name, value)) => {
                    seen.insert(name.as_str());
                    format!("{name}={value}")
                }
                None => line.to_owned(),
            }
        })
        .collect();
    for (name, value) in values {
        if !seen.contains(name.as_str()) {
            out.push(format!("{name}={value}"));
        }
    }
    out.join("\n")
}

/// `slug`: the app name as a filename part, at most 40 characters.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut out = out.strip_prefix('-').unwrap_or(&out).to_owned();
    if out.ends_with('-') {
        out.pop();
    }
    out.truncate(40);
    if out.is_empty() {
        "app".to_owned()
    } else {
        out
    }
}

/// Writes the archive `zip.ts` writes: one deflated entry per file under `root/`, Unix modes kept.
fn zip(root: &str, entries: &[(&str, Vec<u8>, u32)], at: DateTime<Utc>) -> Result<Vec<u8>, String> {
    let time = dos_time(at);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, data, mode) in entries {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(time)
            .unix_permissions(*mode);
        writer
            .start_file(format!("{root}/{path}"), options)
            .map_err(|error| format!("sample app zip: {root}/{path}: {error}"))?;
        writer
            .write_all(data)
            .map_err(|error| format!("sample app zip: {root}/{path}: {error}"))?;
    }
    let cursor = writer
        .finish()
        .map_err(|error| format!("sample app zip: {error}"))?;
    Ok(cursor.into_inner())
}

/// The UTC clock as an MS-DOS timestamp, so the archive does not depend on the server's zone.
fn dos_time(at: DateTime<Utc>) -> zip::DateTime {
    zip::DateTime::from_date_and_time(
        at.year().clamp(1980, 2107) as u16,
        at.month() as u8,
        at.day() as u8,
        at.hour() as u8,
        at.minute() as u8,
        at.second() as u8,
    )
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
            .expect("time")
            .with_timezone(&Utc)
    }

    fn input<'a>(platform: SamplePlatform, app_type: &'a str) -> SampleInput<'a> {
        SampleInput {
            platform,
            app_type,
            app_name: "Scanner iOS",
            public_key: "appl_testkey123",
            server_url: "https://api.example.com",
            entitlement: Some("premium"),
            now: at(),
        }
    }

    fn unzip(data: &[u8]) -> zip::ZipArchive<Cursor<Vec<u8>>> {
        zip::ZipArchive::new(Cursor::new(data.to_vec())).expect("a valid zip archive")
    }

    #[test]
    fn platform_matrix_matches_the_typescript() {
        let keys = |app_type: &str| -> Vec<&str> {
            sample_platforms_for(app_type)
                .iter()
                .map(|platform| platform.key())
                .collect()
        };
        assert_eq!(
            keys("test_store"),
            ["ios", "android", "flutter", "react_native", "web"]
        );
        assert_eq!(keys("app_store"), ["ios", "flutter", "react_native"]);
        assert_eq!(keys("play_store"), ["android", "flutter", "react_native"]);
        assert_eq!(keys("rc_billing"), ["web"]);
        for other in ["amazon", "stripe", "galaxy", "roku", "paddle", ""] {
            assert!(keys(other).is_empty(), "{other} has no sample app");
        }
        assert_eq!(
            SamplePlatform::parse("react_native"),
            Some(SamplePlatform::ReactNative)
        );
        assert_eq!(SamplePlatform::parse("windows"), None);
    }

    #[test]
    fn the_asset_carries_the_same_platforms_and_dirs_as_sample_apps() {
        let bundle = bundle();
        assert_eq!(bundle.commit.len(), 40);
        assert_eq!(bundle.sample_apps.len(), SAMPLE_APPS.len());
        for (key, name, example) in SAMPLE_APPS {
            let sample = bundle.sample_apps.get(key).expect(key);
            assert_eq!(sample.name, name);
            assert_eq!(sample.example, example);
            assert!(!sample.files.is_empty(), "{key} has files");
        }
    }

    #[test]
    fn each_edit_applies_once_and_only_public_values_go_in() {
        let platforms = SamplePlatform::ALL;
        for platform in platforms {
            for app_type in ["test_store", "app_store", "play_store", "rc_billing"] {
                let download = build(&input(platform, app_type)).expect("builds");
                let mut files = unzip(&download.data);
                let root = bundle().sample_apps[platform.key()]
                    .example
                    .rsplit('/')
                    .next()
                    .expect("root");
                let entries: Vec<String> = files.file_names().map(str::to_owned).collect();
                assert!(
                    entries
                        .iter()
                        .all(|name| name.starts_with(&format!("{root}/"))),
                    "{platform:?}: every entry is under {root}/"
                );
                let mut files_text = HashMap::new();
                for name in &entries {
                    let mut entry = files.by_name(name).expect("entry");
                    let mut bytes = Vec::new();
                    std::io::Read::read_to_end(&mut entry, &mut bytes).expect("entry bytes");
                    if let Ok(content) = String::from_utf8(bytes) {
                        files_text.insert(name.clone(), content);
                    }
                }
                for text in files_text.values() {
                    assert!(!text.contains("sk_"), "{platform:?}: no secret key");
                    assert!(!text.contains("BEGIN PRIVATE KEY"), "{platform:?}: no key");
                    assert!(!text.contains("atk_"), "{platform:?}: no access token");
                }
                match platform {
                    SamplePlatform::Ios => {
                        let config = &files_text
                            [&format!("{root}/FullRevenuePaywall/FullRevenueConfig.swift")];
                        assert!(config.contains(
                            r#"static let serverURL = URL(string: "https://api.example.com")!"#
                        ));
                        assert!(config.contains(r#"static let apiKey = "appl_testkey123""#));
                        assert!(config.contains(r#"static let entitlement = "premium""#));
                        assert!(!config.contains("test_replace_me"));
                    }
                    SamplePlatform::Android => {
                        let props = &files_text[&format!("{root}/gradle.properties")];
                        assert!(props.contains("fullrevenue.serverUrl=https://api.example.com"));
                        assert!(props.contains("fullrevenue.apiKey=appl_testkey123"));
                        let paywall = &files_text[&format!(
                            "{root}/app/src/main/java/com/example/fullrevenue/paywall/PaywallConfig.kt"
                        )];
                        assert!(paywall.contains(r#"const val ENTITLEMENT = "premium""#));
                        assert_eq!(
                            files
                                .by_name(&format!("{root}/gradlew"))
                                .expect("gradlew")
                                .unix_mode(),
                            Some(0o100755)
                        );
                    }
                    SamplePlatform::Flutter => {
                        let dart = &files_text[&format!("{root}/lib/fullrevenue.dart")];
                        assert!(dart.contains(r#"const entitlement = "premium";"#));
                    }
                    SamplePlatform::ReactNative => {
                        let config = &files_text[&format!("{root}/config.ts")];
                        assert!(config.contains(r#"entitlement: "premium","#));
                    }
                    SamplePlatform::Web => {
                        let config = &files_text[&format!("{root}/src/fullrevenue.ts")];
                        assert!(config.contains(r#"export const ENTITLEMENT = "premium";"#));
                    }
                }
            }
        }
    }

    #[test]
    fn env_files_carry_the_server_and_the_key_for_the_store() {
        let env = |platform: SamplePlatform, app_type: &str| -> Vec<(String, String)> {
            let download = build(&input(platform, app_type)).expect("builds");
            let mut files = unzip(&download.data);
            let root = bundle().sample_apps[platform.key()]
                .example
                .rsplit('/')
                .next()
                .expect("root");
            let mut entry = files
                .by_name(&format!("{root}/.env"))
                .expect("the env file");
            let mut text = String::new();
            std::io::Read::read_to_string(&mut entry, &mut text).expect("env text");
            assert!(text.ends_with('\n'));
            text.lines()
                .filter_map(|line| line.split_once('='))
                .filter(|(key, _)| {
                    !key.is_empty()
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                })
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect()
        };
        let get = |env: &[(String, String)], key: &str| {
            env.iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };

        let flutter = env(SamplePlatform::Flutter, "app_store");
        assert_eq!(get(&flutter, "FULLREVENUE_URL"), "https://api.example.com");
        assert_eq!(get(&flutter, "FULLREVENUE_API_KEY"), "");
        assert_eq!(get(&flutter, "FULLREVENUE_IOS_KEY"), "appl_testkey123");
        assert_eq!(get(&flutter, "FULLREVENUE_ANDROID_KEY"), "");

        let react_native = env(SamplePlatform::ReactNative, "play_store");
        assert_eq!(
            get(&react_native, "EXPO_PUBLIC_FULLREVENUE_ANDROID_KEY"),
            "appl_testkey123"
        );
        assert_eq!(get(&react_native, "EXPO_PUBLIC_FULLREVENUE_API_KEY"), "");

        let web = env(SamplePlatform::Web, "rc_billing");
        assert_eq!(get(&web, "VITE_FULLREVENUE_URL"), "https://api.example.com");
        assert_eq!(get(&web, "VITE_FULLREVENUE_API_KEY"), "appl_testkey123");

        let test_store = env(SamplePlatform::Flutter, "test_store");
        assert_eq!(get(&test_store, "FULLREVENUE_API_KEY"), "appl_testkey123");
        assert_eq!(
            get(&test_store, "FULLREVENUE_URL"),
            "https://api.example.com"
        );
    }

    #[test]
    fn android_server_url_uses_the_emulator_host_and_keeps_the_port() {
        assert_eq!(
            for_emulator("http://localhost:8787"),
            "http://10.0.2.2:8787"
        );
        assert_eq!(for_emulator("http://127.0.0.1"), "http://10.0.2.2");
        assert_eq!(
            for_emulator("https://localhost/api"),
            "https://10.0.2.2/api"
        );
        assert_eq!(
            for_emulator("https://api.example.com"),
            "https://api.example.com"
        );
        assert_eq!(
            for_emulator("http://localhost.example.com"),
            "http://localhost.example.com"
        );
        let local = SampleInput {
            platform: SamplePlatform::Android,
            server_url: "http://localhost:8787",
            ..input(SamplePlatform::Android, "play_store")
        };
        let download = build(&local).expect("builds");
        let mut files = unzip(&download.data);
        let mut entry = files
            .by_name("android-compose/gradle.properties")
            .expect("gradle");
        let mut props = String::new();
        std::io::Read::read_to_string(&mut entry, &mut props).expect("props");
        assert!(props.contains("fullrevenue.serverUrl=http://10.0.2.2:8787"));
    }

    #[test]
    fn without_an_entitlement_the_example_default_stays() {
        let download = build(&SampleInput {
            entitlement: None,
            ..input(SamplePlatform::Ios, "app_store")
        })
        .expect("builds");
        let mut files = unzip(&download.data);
        let mut entry = files
            .by_name("ios-swiftui/FullRevenuePaywall/FullRevenueConfig.swift")
            .expect("config");
        let mut config = String::new();
        std::io::Read::read_to_string(&mut entry, &mut config).expect("config");
        assert!(config.contains(r#"static let entitlement = "pro""#));
        assert!(config.contains(r#"static let apiKey = "appl_testkey123""#));
    }

    #[test]
    fn filename_is_the_root_and_the_app_slug() {
        assert_eq!(slug("Scanner iOS"), "scanner-ios");
        assert_eq!(slug("  --Hello, World!--  "), "hello-world");
        assert_eq!(slug(""), "app");
        assert_eq!(slug("!!!!"), "app");
        assert_eq!(slug(&"a".repeat(50)).len(), 40);
        let download = build(&input(SamplePlatform::Ios, "app_store")).expect("builds");
        assert_eq!(download.filename, "fullrevenue-ios-swiftui-scanner-ios.zip");
        assert_eq!(download.commit, bundle().commit);
    }

    #[test]
    fn the_archive_opens_with_every_expected_entry_and_a_stable_hash() {
        let download = build(&input(SamplePlatform::Ios, "app_store")).expect("builds");
        let mut files = unzip(&download.data);
        let root = "ios-swiftui";
        let expected = bundle().sample_apps["ios"]
            .files
            .iter()
            .map(|(path, ..)| format!("{root}/{path}"))
            .collect::<Vec<_>>();
        let names = files.file_names().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(names, expected);
        assert_eq!(files.len(), expected.len());
        assert_eq!(
            files
                .by_name("ios-swiftui/README.md")
                .expect("README")
                .unix_mode(),
            Some(0o100644)
        );
        // The bytes are a fixture: compression level, timestamps and the entry order are locked.
        assert_eq!(
            hex(&Sha256::digest(&download.data)),
            "12e1acb1b1c6df45ef228780184d0dce8e24f06d8301cac7256268f229c1a5c2"
        );
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}
