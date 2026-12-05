//! Enterprise configuration: the licence or the Cloud plans, the region settings and the feature
//! gates (`ee/server/{index,license,plans,region,util}.ts`).
//!
//! The extension is *loaded* when the environment asks for it: `FULLREVENUE_EDITION=cloud` always,
//! a self-hosted server with `FULLREVENUE_LICENSE_KEY` or `FULLREVENUE_EE_DEV=true`. A loaded
//! extension always answers `GET /v2/enterprise`; the organization routes are mounted only when it
//! has features (an invalid or expired licence has none, exactly like `on = features.size > 0`).
//!
//! Self-hosted servers take their features from the licence. FullRevenue Cloud ignores the licence
//! and lets each organization's plan decide (`ee/server/plans.ts`): Pro includes organizations,
//! custom roles and single sign-on; Enterprise includes everything; no plan includes nothing.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::state::Edition;
use crate::v2::V2Error;

/// What `GET /v2/enterprise` reports: the licence state, or Cloud.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EeMode {
    Licensed,
    Development,
    Invalid,
    Cloud,
}

impl EeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Licensed => "licensed",
            Self::Development => "development",
            Self::Invalid => "invalid",
            Self::Cloud => "cloud",
        }
    }
}

/// One deployment of a region (`FULLREVENUE_REGIONS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionDeployment {
    pub api: String,
    pub app: String,
}

/// `RegionConfig`: this deployment's region and the origins of every region that has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionConfig {
    pub current: String,
    pub regions: BTreeMap<String, RegionDeployment>,
}

impl Default for RegionConfig {
    fn default() -> Self {
        Self {
            current: "us".into(),
            regions: BTreeMap::new(),
        }
    }
}

impl RegionConfig {
    /// `enforced`: the server routes by region (more than one region has a deployment).
    pub fn enforced(&self) -> bool {
        self.regions.len() > 1
    }
}

/// The region's display name (`REGION_NAMES`).
pub fn region_name(region: &str) -> String {
    match region {
        "us" => "United States".into(),
        "eu" => "European Union".into(),
        other => other.to_owned(),
    }
}

/// `regionConfigFrom(env)`: `FULLREVENUE_REGION` (default `us`) and `FULLREVENUE_REGIONS`, a JSON
/// object such as `{"us":{"api":"…","app":"…"}}`. An entry without both origins is ignored, and
/// invalid JSON turns enforcement off with a log line, like the TypeScript.
pub fn region_config_from(env: &dyn Fn(&str) -> Option<String>) -> RegionConfig {
    let read = |name: &str| {
        env(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let current = match read("FULLREVENUE_REGION")
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "eu" => "eu".to_owned(),
        _ => "us".to_owned(),
    };
    let mut regions = BTreeMap::new();
    if let Some(raw) = read("FULLREVENUE_REGIONS") {
        match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(map)) => {
                for region in ["us", "eu"] {
                    let Some(entry) = map.get(region) else {
                        continue;
                    };
                    let api = entry
                        .get("api")
                        .and_then(Value::as_str)
                        .map(|value| value.trim_end_matches('/'))
                        .filter(|value| !value.is_empty());
                    let app = entry
                        .get("app")
                        .and_then(Value::as_str)
                        .map(|value| value.trim_end_matches('/'))
                        .filter(|value| !value.is_empty());
                    if let (Some(api), Some(app)) = (api, app) {
                        regions.insert(
                            region.to_owned(),
                            RegionDeployment {
                                api: api.to_owned(),
                                app: app.to_owned(),
                            },
                        );
                    }
                }
            }
            _ => {
                eprintln!("FULLREVENUE_REGIONS is not valid JSON; data location is not enforced.");
            }
        }
    }
    RegionConfig { current, regions }
}

/// `selectableRegions`: self-hosted servers may record either region; Cloud with several regions
/// only this deployment's, because a region is where the rows physically are.
pub fn selectable_regions(ee: &EeConfig) -> Vec<String> {
    if ee.is_cloud() || ee.regions.enforced() {
        vec![ee.regions.current.clone()]
    } else {
        vec!["us".to_owned(), "eu".to_owned()]
    }
}

/// The loaded enterprise extension's configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct EeConfig {
    pub mode: EeMode,
    /// The licence's features on a self-hosted server; every feature on Cloud.
    pub features: Vec<String>,
    /// The Cloud plan table (`FULLREVENUE_BILLING_PLANS`, or the built-in one). Unused on self-host.
    pub plans: Vec<fr_ee::plans::Plan>,
    pub regions: RegionConfig,
    /// Organizations the licence allows on this server (`None`: any number).
    pub max_orgs: Option<i64>,
    pub licensee: Option<String>,
    pub expires_at: Option<i64>,
    pub message: Option<String>,
}

impl EeConfig {
    /// Every feature, for tests and the development mode.
    fn all_features() -> Vec<String> {
        fr_ee::FEATURES.iter().map(|f| (*f).to_owned()).collect()
    }

    /// `FULLREVENUE_EE_DEV=true` on a self-hosted server: every feature, for development only.
    pub fn development() -> Self {
        Self {
            mode: EeMode::Development,
            features: Self::all_features(),
            plans: fr_ee::plans::default_plans(),
            regions: RegionConfig::default(),
            max_orgs: None,
            licensee: None,
            expires_at: None,
            message: Some(
                "Development mode: for development and testing only, not for production \
                 (ee/LICENSE)."
                    .into(),
            ),
        }
    }

    /// A signed licence with an explicit feature list (tests).
    pub fn licensed(features: Vec<String>) -> Self {
        Self {
            mode: EeMode::Licensed,
            features,
            plans: fr_ee::plans::default_plans(),
            regions: RegionConfig::default(),
            max_orgs: None,
            licensee: None,
            expires_at: None,
            message: None,
        }
    }

    /// FullRevenue Cloud: every feature exists on the server and the plans decide who may use it.
    pub fn cloud(plans: Vec<fr_ee::plans::Plan>) -> Self {
        Self {
            mode: EeMode::Cloud,
            features: Self::all_features(),
            plans,
            regions: RegionConfig::default(),
            max_orgs: None,
            licensee: None,
            expires_at: None,
            message: None,
        }
    }

    pub fn with_regions(mut self, regions: RegionConfig) -> Self {
        self.regions = regions;
        self
    }

    pub fn with_max_orgs(mut self, max_orgs: Option<i64>) -> Self {
        self.max_orgs = max_orgs;
        self
    }

    pub fn is_cloud(&self) -> bool {
        self.mode == EeMode::Cloud
    }

    /// Whether the extension was built with this feature (`features.has(f)` in the TypeScript).
    pub fn has_feature(&self, feature: &str) -> bool {
        self.features.iter().any(|listed| listed == feature)
    }

    /// `on`: the extension has features and its routes are mounted.
    pub fn enabled(&self) -> bool {
        self.is_cloud() || !self.features.is_empty()
    }

    /// The features every organization of a self-hosted server has (the licence's).
    pub fn server_features(&self) -> &[String] {
        &self.features
    }

    /// `extensionsRequested`: Cloud always; a self-hosted server only when asked for.
    pub fn requested(env: &dyn Fn(&str) -> Option<String>, edition: Edition) -> bool {
        if edition == Edition::Cloud {
            return true;
        }
        let set = |name: &str| {
            env(name)
                .map(|value| {
                    let value = value.trim().to_owned();
                    !value.is_empty()
                })
                .unwrap_or(false)
        };
        set("FULLREVENUE_LICENSE_KEY") || env("FULLREVENUE_EE_DEV").as_deref() == Some("true")
    }

    /// `createEnterprise`: the licence state on a self-hosted server, Cloud's plan mode on Cloud.
    pub fn from_env(
        env: &dyn Fn(&str) -> Option<String>,
        edition: Edition,
        now_ms: i64,
    ) -> Option<Self> {
        if !Self::requested(env, edition) {
            return None;
        }
        let regions = region_config_from(env);
        if edition == Edition::Cloud {
            return Some(Self {
                mode: EeMode::Cloud,
                features: Self::all_features(),
                plans: fr_ee::plans::plans_from(env("FULLREVENUE_BILLING_PLANS").as_deref()),
                regions,
                max_orgs: None,
                licensee: None,
                expires_at: None,
                message: None,
            });
        }
        let key = env("FULLREVENUE_LICENSE_KEY");
        let dev = env("FULLREVENUE_EE_DEV").as_deref() == Some("true");
        let state = fr_ee::check_license(key.as_deref(), dev, Some("self-hosted"), now_ms, None);
        Some(Self {
            mode: match state.mode {
                fr_ee::LicenseMode::Licensed => EeMode::Licensed,
                fr_ee::LicenseMode::Development => EeMode::Development,
                fr_ee::LicenseMode::Invalid => EeMode::Invalid,
            },
            features: state.features,
            plans: fr_ee::plans::default_plans(),
            regions,
            max_orgs: state.max_orgs,
            licensee: state.licensee,
            expires_at: state.expires_at,
            message: state.message,
        })
    }
}

/// An account's plan (`accountPlanOf`), from the stored string.
pub fn account_plan(stored: Option<&str>) -> fr_ee::plans::AccountPlan {
    fr_ee::plans::account_plan_of(stored)
}

/// `orgPlan`: the best plan among the organization's active owners.
pub async fn org_plan(
    client: &fr_db::Client,
    org_id: &str,
) -> Result<fr_ee::plans::AccountPlan, V2Error> {
    let rows = fr_db::ee::owner_billing_plans(client, org_id).await?;
    let plans: Vec<_> = rows
        .iter()
        .map(|plan| account_plan(Some(plan.as_str())))
        .collect();
    Ok(fr_ee::plans::best_plan(plans.iter()))
}

/// `userPlan`: an account's own plan (their account's billing row).
pub async fn user_plan(
    client: &fr_db::Client,
    user_id: &str,
) -> Result<fr_ee::plans::AccountPlan, V2Error> {
    Ok(account_plan(
        fr_db::ee::user_billing_plan(client, user_id)
            .await?
            .as_deref(),
    ))
}

/// `orgFeatures`: the licence's features on a self-hosted server; the plan's on Cloud.
pub async fn org_features(
    client: &fr_db::Client,
    ee: &EeConfig,
    org_id: &str,
) -> Result<Vec<String>, V2Error> {
    if !ee.is_cloud() {
        return Ok(ee.features.clone());
    }
    let plan = org_plan(client, org_id).await?;
    Ok(fr_ee::plans::plan_features(&fr_ee::plans::plan_of(
        &ee.plans, plan,
    )))
}

/// `userFeatures`: what an account may create on Cloud; the licence's features on self-host.
pub async fn user_features(
    client: &fr_db::Client,
    ee: &EeConfig,
    user_id: &str,
) -> Result<Vec<String>, V2Error> {
    if !ee.is_cloud() {
        return Ok(ee.features.clone());
    }
    let plan = user_plan(client, user_id).await?;
    Ok(fr_ee::plans::plan_features(&fr_ee::plans::plan_of(
        &ee.plans, plan,
    )))
}

/// `needFeature`: 403 with the plan's message on Cloud, the licence's on a self-hosted server.
pub fn need_feature<F: AsRef<str>>(
    ee: &EeConfig,
    feature: &str,
    features: &[F],
) -> Result<(), V2Error> {
    if features.iter().any(|listed| listed.as_ref() == feature) {
        return Ok(());
    }
    let message = if ee.is_cloud() {
        fr_ee::access::locked_message(feature, fr_ee::plans::plan_for(&ee.plans, feature))
    } else {
        format!(
            "Your FullRevenue Enterprise licence does not include {}.",
            feature.replace('_', " ")
        )
    };
    Err(V2Error::new(
        StatusCode::FORBIDDEN,
        "authorization_error",
        message,
    ))
}

/// `planFields`: `locked` everywhere, plus `plan` on Cloud.
pub fn plan_fields(
    ee: &EeConfig,
    plan: Option<fr_ee::plans::AccountPlan>,
    features: &[String],
) -> Value {
    let locked: Vec<Value> = fr_ee::FEATURES
        .iter()
        .filter(|feature| !features.iter().any(|listed| listed == *feature))
        .map(|feature| {
            let plan = if ee.is_cloud() {
                fr_ee::plans::plan_for(&ee.plans, feature).as_str()
            } else {
                "enterprise"
            };
            json!({ "feature": feature, "plan": plan })
        })
        .collect();
    if ee.is_cloud() {
        json!({ "plan": plan.unwrap_or(fr_ee::plans::AccountPlan::None).as_str(), "locked": locked })
    } else {
        json!({ "locked": locked })
    }
}

/// `statusFor`: `GET /v2/enterprise` (the licence on self-host; the person's plan on Cloud).
pub async fn status_json(
    client: &fr_db::Client,
    ee: &EeConfig,
    user_id: &str,
) -> Result<Value, V2Error> {
    if !ee.is_cloud() {
        let locked: Vec<Value> = fr_ee::FEATURES
            .iter()
            .filter(|feature| !ee.features.iter().any(|listed| listed == *feature))
            .map(|feature| json!({ "feature": feature, "plan": "enterprise" }))
            .collect();
        return Ok(json!({
            "object": "enterprise",
            "mode": ee.mode.as_str(),
            "features": ee.features,
            "licensee": ee.licensee,
            "expires_at": ee.expires_at,
            "message": ee.message,
            "locked": locked,
        }));
    }
    let plan = user_plan(client, user_id).await?;
    let features = fr_ee::plans::plan_features(&fr_ee::plans::plan_of(&ee.plans, plan));
    Ok(json!({
        "object": "enterprise",
        "mode": "cloud",
        "features": features,
        "licensee": Value::Null,
        "expires_at": Value::Null,
        "message": Value::Null,
        "plan": plan.as_str(),
        "locked": plan_fields(ee, Some(plan), &features)["locked"].clone(),
    }))
}

/// `enterpriseTick` (`ee/server/retention.ts`): drops expired sign-in state, then, once an hour
/// when the extension has `audit_retention`, deletes audit log rows past each organization's
/// retention and, on Cloud, past the plan's `audit_log_days`. When older rows are left the job is
/// due again on the next tick. Answers the rows deleted.
pub async fn run_enterprise_tick(
    state: &crate::AppState,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<i64, String> {
    let Some(ee) = state.enterprise() else {
        return Ok(0);
    };
    if !ee.enabled() {
        return Ok(0);
    }
    let Some(database_url) = state.database_url() else {
        return Ok(0);
    };
    let client = fr_db::connect(database_url)
        .await
        .map_err(|error| error.to_string())?;
    let db = |error: fr_db::models::QueryError| error.to_string();
    fr_db::settings::delete_expired_sign_ins(&client, now)
        .await
        .map_err(db)?;
    if !ee.has_feature("audit_retention")
        || !fr_db::settings::due(&client, "audit_retention", now, 3_600_000)
            .await
            .map_err(db)?
    {
        return Ok(0);
    }
    let batch = fr_db::settings::PURGE_BATCH;
    let cloud = ee.is_cloud();
    let choose_own = if cloud {
        let ids: Vec<String> = ee
            .plans
            .iter()
            .filter(|plan| {
                fr_ee::plans::plan_features(plan)
                    .iter()
                    .any(|feature| feature == "audit_retention")
            })
            .map(|plan| plan.id.as_str().to_owned())
            .collect();
        Some(
            fr_db::settings::orgs_with_plans(&client, &ids)
                .await
                .map_err(db)?,
        )
    } else {
        None
    };
    let (own, own_more) =
        fr_db::settings::purge_audit_logs(&client, now, batch, choose_own.as_deref())
            .await
            .map_err(db)?;
    let limited: Vec<i64> = ee
        .plans
        .iter()
        .filter_map(|plan| plan.audit_log_days)
        .collect();
    let (plan, plan_more) = match limited.iter().max() {
        Some(&days) if cloud && own < batch => {
            let keep: Vec<String> = ee
                .plans
                .iter()
                .filter(|plan| plan.audit_log_days.is_none())
                .map(|plan| plan.id.as_str().to_owned())
                .collect();
            fr_db::settings::purge_cloud_audit_logs(&client, now, days, &keep, batch - own)
                .await
                .map_err(db)?
        }
        _ => (0, false),
    };
    if own_more || plan_more || (cloud && own >= batch) {
        fr_db::settings::reset_job(&client, "audit_retention")
            .await
            .map_err(db)?;
    }
    Ok(own + plan)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn a_server_without_the_variable_is_not_loaded() {
        assert!(!EeConfig::requested(&env(&[]), Edition::SelfHosted));
        assert!(EeConfig::requested(
            &env(&[("FULLREVENUE_EE_DEV", "true")]),
            Edition::SelfHosted
        ));
        assert!(EeConfig::requested(
            &env(&[("FULLREVENUE_LICENSE_KEY", "frl1_x.y")]),
            Edition::SelfHosted
        ));
        assert!(EeConfig::requested(&env(&[]), Edition::Cloud));
        assert_eq!(EeConfig::from_env(&env(&[]), Edition::SelfHosted, 0), None);
    }

    #[test]
    fn development_mode_has_every_feature() {
        let ee = EeConfig::from_env(
            &env(&[("FULLREVENUE_EE_DEV", "true")]),
            Edition::SelfHosted,
            0,
        )
        .expect("loaded");
        assert_eq!(ee.mode, EeMode::Development);
        assert_eq!(ee.features.len(), fr_ee::FEATURES.len());
        assert!(ee.enabled());
        assert!(!ee.is_cloud());
    }

    #[test]
    fn an_invalid_licence_is_loaded_but_has_no_routes() {
        let ee = EeConfig::from_env(
            &env(&[("FULLREVENUE_LICENSE_KEY", "nope")]),
            Edition::SelfHosted,
            0,
        )
        .expect("loaded");
        assert_eq!(ee.mode, EeMode::Invalid);
        assert!(!ee.enabled());
    }

    #[test]
    fn cloud_has_every_feature_and_the_plans_gate() {
        let ee = EeConfig::from_env(&env(&[]), Edition::Cloud, 0).expect("loaded");
        assert_eq!(ee.mode, EeMode::Cloud);
        assert!(ee.enabled());
        assert_eq!(ee.plans, fr_ee::plans::default_plans());
    }

    #[test]
    fn regions_parse_like_the_typescript() {
        let cfg = region_config_from(&env(&[
            ("FULLREVENUE_REGION", "eu"),
            (
                "FULLREVENUE_REGIONS",
                r#"{"us":{"api":"https://api.example","app":"https://app.example"},
                    "eu":{"api":"https://api.eu.example","app":"https://app.eu.example"}}"#,
            ),
        ]));
        assert_eq!(cfg.current, "eu");
        assert_eq!(cfg.regions.len(), 2);
        assert!(cfg.enforced());
        let one = region_config_from(&env(&[(
            "FULLREVENUE_REGIONS",
            r#"{"us":{"api":"https://api.example","app":"https://app.example"}}"#,
        )]));
        assert!(!one.enforced());
        assert_eq!(one.current, "us");
        let broken = region_config_from(&env(&[("FULLREVENUE_REGIONS", "{")]));
        assert!(broken.regions.is_empty());
    }

    #[test]
    fn selectable_regions_depend_on_enforcement_and_cloud() {
        let self_host =
            EeConfig::licensed(fr_ee::FEATURES.iter().map(|f| (*f).to_owned()).collect());
        assert_eq!(selectable_regions(&self_host), ["us", "eu"]);
        let mut enforced = self_host.clone();
        enforced.regions.regions.insert(
            "us".into(),
            RegionDeployment {
                api: "https://api.example".into(),
                app: "https://app.example".into(),
            },
        );
        enforced.regions.regions.insert(
            "eu".into(),
            RegionDeployment {
                api: "https://api.eu.example".into(),
                app: "https://app.eu.example".into(),
            },
        );
        assert_eq!(selectable_regions(&enforced), ["us"]);
        let cloud = EeConfig::cloud(fr_ee::plans::default_plans());
        assert_eq!(selectable_regions(&cloud), ["us"]);
    }

    #[test]
    fn locked_features_name_the_cheapest_plan() {
        let plans = fr_ee::plans::default_plans();
        let ee = EeConfig::cloud(plans);
        let pro = fr_ee::plans::plan_features(&fr_ee::plans::plan_of(
            &ee.plans,
            fr_ee::plans::AccountPlan::Pro,
        ));
        let fields = plan_fields(&ee, Some(fr_ee::plans::AccountPlan::Pro), &pro);
        assert_eq!(fields["plan"], "pro");
        let locked = fields["locked"].as_array().unwrap();
        assert_eq!(locked.len(), 4);
        assert_eq!(locked[0]["feature"], "scim");
        assert_eq!(locked[0]["plan"], "enterprise");

        let self_host = EeConfig::licensed(vec!["organizations".into()]);
        let fields = plan_fields(&self_host, None, &["organizations".into()]);
        assert!(fields.get("plan").is_none());
        assert_eq!(fields["locked"][0]["plan"], "enterprise");
    }

    #[test]
    fn a_missing_feature_is_the_plan_message_on_cloud_and_the_licence_message_elsewhere() {
        let cloud = EeConfig::cloud(fr_ee::plans::default_plans());
        let error = need_feature(&cloud, "custom_roles", &["organizations".to_owned()])
            .expect_err("locked");
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(
            error.message,
            "Custom roles are part of Pro, which costs $0 until your apps make $10,000 a month. \
             Start Pro in Billing."
        );
        let self_host = EeConfig::licensed(vec!["organizations".into()]);
        let error = need_feature(&self_host, "audit_retention", &["organizations".to_owned()])
            .expect_err("locked");
        assert_eq!(
            error.message,
            "Your FullRevenue Enterprise licence does not include audit retention."
        );
        need_feature(&cloud, "custom_roles", &["custom_roles".to_owned()]).expect("granted");
    }
}
