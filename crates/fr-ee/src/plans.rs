//! Organization plans on FullRevenue Cloud (`ee/server/plans.ts`, `apps/server/src/services/billing/plans.ts`).
//!
//! On Cloud the account's plan, not a licence key, decides which enterprise features an organization
//! has: Pro includes organizations, custom roles and single sign-on; Enterprise includes everything.
//! An account with no plan (`none`) has no organization features. Self-hosted servers never consult
//! this module for gating: their licence lists the features.
//!
//! Only the fields the gates read are modelled: `id`, `ee_features` and `audit_log_days`. The rest of
//! a plan document (pricing, marketing copy) is ignored, exactly as `plansFrom` only reads what it
//! needs. `FULLREVENUE_BILLING_PLANS` replaces the built-in table; anything invalid falls back to the
//! built-in plans instead of opening or closing a gate by accident.

use serde_json::Value;

use crate::license::FEATURES;

/// A plan id that turns features on: `"pro"` or `"enterprise"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlanId {
    Pro,
    Enterprise,
}

impl PlanId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pro => "pro",
            Self::Enterprise => "enterprise",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pro" => Some(Self::Pro),
            "enterprise" => Some(Self::Enterprise),
            _ => None,
        }
    }
}

impl std::fmt::Display for PlanId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An account's plan (`billing_accounts.plan`): a plan, or `none` before it starts Pro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountPlan {
    None,
    Pro,
    Enterprise,
}

impl AccountPlan {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pro => "pro",
            Self::Enterprise => "enterprise",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Pro => 1,
            Self::Enterprise => 2,
        }
    }
}

impl std::fmt::Display for AccountPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The fields of a plan the gates read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// `none` only on [`no_plan`], which is never listed or sold.
    pub id: AccountPlan,
    /// The enterprise features this plan turns on (`"*"` for all).
    pub ee_features: Vec<String>,
    /// Days Cloud keeps audit log entries; `None` lets the organization choose (Enterprise).
    pub audit_log_days: Option<i64>,
}

/// Days FullRevenue Cloud keeps audit log entries on Pro and on accounts with no plan.
pub const CLOUD_AUDIT_LOG_DAYS: i64 = 90;

/// The built-in plans, in `plansFrom`'s order.
pub fn default_plans() -> Vec<Plan> {
    vec![
        Plan {
            id: AccountPlan::Pro,
            ee_features: vec!["organizations".into(), "custom_roles".into(), "sso".into()],
            audit_log_days: Some(CLOUD_AUDIT_LOG_DAYS),
        },
        Plan {
            id: AccountPlan::Enterprise,
            // `ee_features: ["*"]` in the TypeScript.
            ee_features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
            audit_log_days: None,
        },
    ]
}

/// What an account with no plan computes with: no enterprise features, the Pro audit log.
pub fn no_plan() -> Plan {
    Plan {
        id: AccountPlan::None,
        ee_features: Vec::new(),
        audit_log_days: Some(CLOUD_AUDIT_LOG_DAYS),
    }
}

/// `accountPlanOf`: the ids written before 2026-10-05 (`standard` was Pro, `free` was no plan), and
/// anything unknown, are read as no plan.
pub fn account_plan_of(id: Option<&str>) -> AccountPlan {
    match id {
        Some("pro") | Some("standard") => AccountPlan::Pro,
        Some("enterprise") => AccountPlan::Enterprise,
        _ => AccountPlan::None,
    }
}

fn builtin(plan: AccountPlan) -> Plan {
    default_plans()
        .into_iter()
        .find(|p| p.id == plan)
        .expect("both built-in plans exist")
}

fn string_list(value: Option<&Value>) -> Option<Vec<String>> {
    value.and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

/// `plansFrom(FULLREVENUE_BILLING_PLANS)`: the configured table, or the built-in one.
///
/// An older table without `ee_features` or `audit_log_days` keeps the built-in plan's values, so a
/// gate never falls open or shut by accident. A table without a Pro plan is invalid.
pub fn plans_from(json: Option<&str>) -> Vec<Plan> {
    let Some(text) = json.map(str::trim).filter(|text| !text.is_empty()) else {
        return default_plans();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return default_plans();
    };
    let Some(items) = parsed.as_array() else {
        return default_plans();
    };
    let mut plans = Vec::new();
    for item in items {
        let Some(object) = item.as_object() else {
            return default_plans();
        };
        let raw_id = object.get("id").and_then(Value::as_str).unwrap_or("");
        if raw_id == "free" {
            continue;
        }
        let id = account_plan_of(Some(raw_id));
        if id == AccountPlan::None {
            continue;
        }
        let fallback = builtin(id);
        let ee_features = string_list(object.get("ee_features")).unwrap_or(fallback.ee_features);
        let audit_log_days = match object.get("audit_log_days") {
            Some(Value::Null) => None,
            Some(value) => match value.as_i64() {
                Some(days) => Some(days),
                None => fallback.audit_log_days,
            },
            None => fallback.audit_log_days,
        };
        plans.push(Plan {
            id,
            ee_features,
            audit_log_days,
        });
    }
    if !plans.iter().any(|plan| plan.id == AccountPlan::Pro) {
        return default_plans();
    }
    plans
}

/// `planOf`: the plan an account computes with; `none` (or anything unknown) is [`no_plan`].
pub fn plan_of(plans: &[Plan], account: AccountPlan) -> Plan {
    match account {
        AccountPlan::None => no_plan(),
        AccountPlan::Pro => plans
            .iter()
            .find(|plan| plan.id == AccountPlan::Pro)
            .cloned()
            .unwrap_or_else(|| builtin(AccountPlan::Pro)),
        AccountPlan::Enterprise => plans
            .iter()
            .find(|plan| plan.id == AccountPlan::Enterprise)
            .cloned()
            .unwrap_or_else(|| builtin(AccountPlan::Enterprise)),
    }
}

/// `planFeatures`: the features a plan turns on, `"*"` for all. Organizations come with any feature.
///
/// The order is the one `[...features]` serializes: `FEATURES`' order, with organizations first.
pub fn plan_features(plan: &Plan) -> Vec<String> {
    let mut features: Vec<String> = if plan.ee_features.iter().any(|f| f == "*") {
        FEATURES.iter().map(|f| (*f).to_owned()).collect()
    } else {
        FEATURES
            .iter()
            .filter(|f| plan.ee_features.iter().any(|listed| listed == *f))
            .map(|f| (*f).to_owned())
            .collect()
    };
    if !features.is_empty() && !features.iter().any(|f| f == "organizations") {
        features.insert(0, "organizations".to_owned());
    }
    features
}

/// The cheapest plan that includes a feature: what the dashboard and the error messages point to.
pub fn plan_for(plans: &[Plan], feature: &str) -> PlanId {
    for account in [AccountPlan::Pro, AccountPlan::Enterprise] {
        if plan_features(&plan_of(plans, account))
            .iter()
            .any(|f| f == feature)
        {
            return match account {
                AccountPlan::Pro => PlanId::Pro,
                _ => PlanId::Enterprise,
            };
        }
    }
    PlanId::Enterprise
}

/// The best plan among a set of accounts (an organization's active owners), so the owner who pays
/// unlocks the organization for everyone.
pub fn best_plan<'a>(plans: impl IntoIterator<Item = &'a AccountPlan>) -> AccountPlan {
    let mut best = AccountPlan::None;
    for plan in plans {
        if plan.rank() > best.rank() {
            best = *plan;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(features: &[String]) -> Vec<&str> {
        features.iter().map(String::as_str).collect()
    }

    #[test]
    fn pro_turns_on_organizations_roles_and_sso() {
        let plans = default_plans();
        let pro = plan_features(&plan_of(&plans, AccountPlan::Pro));
        assert_eq!(names(&pro), ["organizations", "custom_roles", "sso"]);
        assert_eq!(plan_for(&plans, "organizations"), PlanId::Pro);
        assert_eq!(plan_for(&plans, "custom_roles"), PlanId::Pro);
        assert_eq!(plan_for(&plans, "sso"), PlanId::Pro);
        assert_eq!(plan_for(&plans, "scim"), PlanId::Enterprise);
        assert_eq!(plan_for(&plans, "audit_retention"), PlanId::Enterprise);
        assert_eq!(plan_for(&plans, "compliance_exports"), PlanId::Enterprise);
    }

    #[test]
    fn enterprise_turns_everything_on() {
        let plans = default_plans();
        let enterprise = plan_features(&plan_of(&plans, AccountPlan::Enterprise));
        assert_eq!(
            names(&enterprise),
            names(&FEATURES.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>())
        );
    }

    #[test]
    fn no_plan_has_no_features() {
        let plans = default_plans();
        let none = plan_features(&plan_of(&plans, AccountPlan::None));
        assert!(none.is_empty());
        assert_eq!(plan_of(&plans, AccountPlan::None).audit_log_days, Some(90));
    }

    #[test]
    fn old_and_unknown_ids() {
        assert_eq!(account_plan_of(Some("standard")), AccountPlan::Pro);
        assert_eq!(account_plan_of(Some("free")), AccountPlan::None);
        assert_eq!(account_plan_of(Some("nope")), AccountPlan::None);
        assert_eq!(account_plan_of(None), AccountPlan::None);
    }

    #[test]
    fn a_configured_table_replaces_the_builtin_one() {
        let plans = plans_from(Some(
            r#"[{"id":"pro","ee_features":["custom_roles"],"audit_log_days":30},
                {"id":"enterprise","ee_features":["*"],"audit_log_days":null}]"#,
        ));
        // Every feature brings organizations with it.
        assert_eq!(
            names(&plan_features(&plan_of(&plans, AccountPlan::Pro))),
            ["organizations", "custom_roles"]
        );
        assert_eq!(
            plan_features(&plan_of(&plans, AccountPlan::Enterprise)).len(),
            FEATURES.len()
        );
        assert_eq!(plan_of(&plans, AccountPlan::Pro).audit_log_days, Some(30));
        assert_eq!(
            plan_of(&plans, AccountPlan::Enterprise).audit_log_days,
            None
        );
    }

    #[test]
    fn an_older_table_keeps_the_builtin_feature_defaults() {
        // Before 2026-10-02: no ee_features, no audit_log_days.
        let plans = plans_from(Some(
            r#"[{"id":"standard","name":"Cloud Standard"},{"id":"free"},{"id":"enterprise"}]"#,
        ));
        assert_eq!(
            names(&plan_features(&plan_of(&plans, AccountPlan::Pro))),
            ["organizations", "custom_roles", "sso"]
        );
        assert_eq!(
            plan_of(&plans, AccountPlan::Enterprise).audit_log_days,
            None
        );
    }

    #[test]
    fn invalid_tables_fall_back_to_the_builtin_plans() {
        for json in [
            "{}",
            "[]",
            r#"[{"id":"free"}]"#,
            r#"[{"id":"enterprise"}]"#,
            "not json",
            r#"[{"id":"pro"}, 3]"#,
        ] {
            let plans = plans_from(Some(json));
            assert_eq!(plans, default_plans(), "{json}");
        }
        assert_eq!(plans_from(None), default_plans());
        assert_eq!(plans_from(Some("   ")), default_plans());
    }

    #[test]
    fn the_best_owner_plan_wins() {
        let all = [
            AccountPlan::None,
            AccountPlan::Pro,
            AccountPlan::Enterprise,
            AccountPlan::Pro,
        ];
        assert_eq!(best_plan(all.iter()), AccountPlan::Enterprise);
        assert_eq!(
            best_plan([AccountPlan::None, AccountPlan::Pro].iter()),
            AccountPlan::Pro
        );
        assert_eq!(best_plan(std::iter::empty()), AccountPlan::None);
    }
}
