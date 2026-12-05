//! Generators for Apple Universal Links (`apple-app-site-association`) and
//! Android App Links (`assetlinks.json`).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppleLinkApp {
    pub team_id: String,
    pub bundle_id: String,
    /// Optional path components; defaults to `["/l/*", "/*"]` excluding well-known/API paths.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidLinkApp {
    pub package_name: String,
    pub sha256_cert_fingerprints: Vec<String>,
}

/// Builds the Apple `/.well-known/apple-app-site-association` JSON payload (iOS 13+ format).
pub fn build_aasa(apps: &[AppleLinkApp]) -> Value {
    let details: Vec<Value> = apps
        .iter()
        .filter(|a| !a.team_id.is_empty() && !a.bundle_id.is_empty())
        .map(|a| {
            let app_id = format!("{}.{}", a.team_id, a.bundle_id);
            let components: Vec<Value> = if a.paths.is_empty() {
                vec![
                    json!({ "/": "/.well-known/*", "exclude": true }),
                    json!({ "/": "/v1/*", "exclude": true }),
                    json!({ "/": "/v2/*", "exclude": true }),
                    json!({ "/": "/l/*" }),
                    json!({ "/": "/*" }),
                ]
            } else {
                a.paths.iter().map(|p| json!({ "/": p })).collect()
            };
            json!({
                "appIDs": [app_id],
                "components": components,
            })
        })
        .collect();
    json!({
        "applinks": {
            "details": details
        }
    })
}

/// Builds the Google Digital Asset Links `/.well-known/assetlinks.json` payload.
pub fn build_assetlinks(apps: &[AndroidLinkApp]) -> Value {
    let entries: Vec<Value> = apps
        .iter()
        .filter(|a| !a.package_name.is_empty() && !a.sha256_cert_fingerprints.is_empty())
        .map(|a| {
            json!({
                "relation": ["delegate_permission/common.handle_all_urls"],
                "target": {
                    "namespace": "android_app",
                    "package_name": a.package_name,
                    "sha256_cert_fingerprints": a.sha256_cert_fingerprints,
                }
            })
        })
        .collect();
    Value::Array(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_aasa_and_assetlinks() {
        let aasa = build_aasa(&[AppleLinkApp {
            team_id: "TEAM123456".into(),
            bundle_id: "io.fullapp.demo".into(),
            paths: vec![],
        }]);
        assert_eq!(
            aasa["applinks"]["details"][0]["appIDs"][0],
            "TEAM123456.io.fullapp.demo"
        );

        let assetlinks = build_assetlinks(&[AndroidLinkApp {
            package_name: "io.fullapp.demo".into(),
            sha256_cert_fingerprints: vec!["AA:BB".into()],
        }]);
        assert_eq!(assetlinks[0]["target"]["package_name"], "io.fullapp.demo");
        assert_eq!(
            assetlinks[0]["relation"][0],
            "delegate_permission/common.handle_all_urls"
        );
    }
}
