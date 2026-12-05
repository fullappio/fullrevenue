//! Custom roles and the API v2 scope catalogue (`ee/server/access.ts`, `ee/server/util.ts`).
//!
//! A custom role is a named set of scopes (the same names `apps/server/src/routes/v2/common.ts`
//! `scope()` checks). A role with a project id is usable in that project only; without one, in every
//! project of the organization.
//!
//! A custom role can never hold [`ADMIN_ONLY_SCOPES`]: only built-in Admins manage secret API keys.
//! Collaborators stay readable through `project_configuration:collaborators:read`, but the write
//! scopes for invites and members are not in the catalogue at all.

/// One scope in the role editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub scope: &'static str,
    pub label: &'static str,
}

/// A group of scopes as the dashboard's role editor shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeGroup {
    pub group: &'static str,
    pub scopes: &'static [Scope],
}

const fn scope(scope: &'static str, label: &'static str) -> Scope {
    Scope { scope, label }
}

/// Every API v2 scope a route checks, grouped for the role editor, in the TypeScript's order.
pub const SCOPE_GROUPS: &[ScopeGroup] = &[
    ScopeGroup {
        group: "Customers",
        scopes: &[
            scope("customer_information:customers:read", "View customers"),
            scope(
                "customer_information:customers:read_write",
                "Edit customers (attributes, grants, delete)",
            ),
            scope(
                "customer_information:subscriptions:read",
                "View subscriptions",
            ),
            scope(
                "customer_information:subscriptions:read_write",
                "Cancel, refund and extend subscriptions",
            ),
            scope("customer_information:purchases:read", "View purchases"),
            scope(
                "customer_information:purchases:read_write",
                "Refund purchases and make test purchases",
            ),
            scope("customer_information:invoices:read", "View invoices"),
        ],
    },
    ScopeGroup {
        group: "Product catalog",
        scopes: &[
            scope("project_configuration:products:read", "View products"),
            scope("project_configuration:products:read_write", "Edit products"),
            scope(
                "project_configuration:entitlements:read",
                "View entitlements",
            ),
            scope(
                "project_configuration:entitlements:read_write",
                "Edit entitlements",
            ),
            scope(
                "project_configuration:offerings:read",
                "View offerings, paywalls, web and funnels",
            ),
            scope(
                "project_configuration:offerings:read_write",
                "Edit offerings, paywalls, web and funnels",
            ),
            scope("project_configuration:packages:read", "View packages"),
            scope("project_configuration:packages:read_write", "Edit packages"),
            scope(
                "project_configuration:virtual_currencies:read",
                "View in-app currencies",
            ),
            scope(
                "project_configuration:virtual_currencies:read_write",
                "Edit in-app currencies",
            ),
            scope("project_configuration:discounts:read", "View web discounts"),
            scope(
                "project_configuration:discounts:read_write",
                "Edit web discounts",
            ),
        ],
    },
    ScopeGroup {
        group: "Targeting",
        scopes: &[
            scope(
                "audiences:audiences:read",
                "View audiences, targeting and experiments",
            ),
            scope(
                "audiences:audiences:read_write",
                "Edit audiences, targeting and experiments",
            ),
        ],
    },
    ScopeGroup {
        group: "Charts",
        scopes: &[
            scope("charts_metrics:overview:read", "View the overview metrics"),
            scope("charts_metrics:charts:read", "View charts"),
            scope("charts_metrics:charts:read_write", "Save charts"),
        ],
    },
    ScopeGroup {
        group: "Project",
        scopes: &[
            scope(
                "project_configuration:projects:read",
                "View project settings",
            ),
            scope(
                "project_configuration:projects:read_write",
                "Edit project settings",
            ),
            scope(
                "project_configuration:apps:read",
                "View apps and store credentials status",
            ),
            scope(
                "project_configuration:apps:read_write",
                "Edit apps and store credentials",
            ),
            scope(
                "project_configuration:integrations:read",
                "View webhooks, integrations and exports",
            ),
            scope(
                "project_configuration:integrations:read_write",
                "Edit webhooks, integrations and exports",
            ),
            scope(
                "project_configuration:audit_logs:read",
                "View the audit log",
            ),
            scope(
                "project_configuration:collaborators:read",
                "View collaborators",
            ),
            scope("project_configuration:api_keys:read", "View API keys"),
        ],
    },
];

/// Built-in project roles. A role that is not one of these is a custom role id (`role_…`).
pub const BUILTIN_ROLES: &[&str] = &["admin", "developer", "viewer"];

/// Scopes a custom role may never hold: only built-in Admins manage secret API keys.
pub const ADMIN_ONLY_SCOPES: &[&str] = &["project_configuration:api_keys:read_write"];

/// Every scope a custom role may hold, in catalogue order.
pub fn all_scopes() -> impl Iterator<Item = &'static str> {
    SCOPE_GROUPS
        .iter()
        .flat_map(|group| group.scopes.iter().map(|scope| scope.scope))
}

/// `isBuiltin(role)`: `admin`, `developer` or `viewer`.
pub fn is_builtin(role: &str) -> bool {
    BUILTIN_ROLES.contains(&role)
}

/// `isCustomRoleId`: ids the enterprise layer mints start with `role_`.
pub fn is_custom_role_id(role: &str) -> bool {
    role.starts_with("role_")
}

/// Whether a scope may be put in a custom role.
pub fn is_allowed_scope(scope: &str) -> bool {
    all_scopes().any(|known| known == scope) && !ADMIN_ONLY_SCOPES.contains(&scope)
}

/// `checkScopes`: the unknown or admin-only scopes, in input order.
pub fn rejected_scopes(scopes: &[String]) -> Vec<String> {
    scopes
        .iter()
        .filter(|scope| !is_allowed_scope(scope))
        .cloned()
        .collect()
}

/// `[...new Set(scopes)].sort()`: a role's stored scopes, deduplicated and sorted.
pub fn normalize_scopes(scopes: &[String]) -> Vec<String> {
    let mut out: Vec<String> = scopes.to_vec();
    out.sort();
    out.dedup();
    out
}

/// `rank`: how roles compare when several group mappings give one person roles in the same project.
/// Admin, then Developer, then custom roles (the one with more scopes first), then Viewer.
pub fn rank(role: &str, custom_scopes: &dyn Fn(&str) -> Option<usize>) -> usize {
    match role {
        "admin" => 4000,
        "developer" => 3000,
        "viewer" => 1000,
        _ => 2000 + custom_scopes(role).unwrap_or(0).min(999),
    }
}

/// `FEATURES`' display names, as the dashboard and the error messages spell them.
pub fn feature_name(feature: &str) -> String {
    match feature {
        "organizations" => "Organizations".into(),
        "custom_roles" => "Custom roles".into(),
        "sso" => "Single sign-on".into(),
        "scim" => "SCIM provisioning".into(),
        "data_location" => "Data location".into(),
        "audit_retention" => "Audit log retention".into(),
        "compliance_exports" => "Compliance exports".into(),
        other => other.replace('_', " "),
    }
}

/// Features whose name is plural in the locked-feature sentence.
fn is_plural(feature: &str) -> bool {
    matches!(
        feature,
        "organizations" | "custom_roles" | "compliance_exports"
    )
}

/// `lockedMessage`: "Custom roles are part of Pro. …" / "… part of Enterprise. …".
pub fn locked_message(feature: &str, plan: crate::plans::PlanId) -> String {
    let where_ = match plan {
        crate::plans::PlanId::Pro => {
            "Pro, which costs $0 until your apps make $10,000 a month. Start Pro in Billing"
        }
        crate::plans::PlanId::Enterprise => {
            "Enterprise. Contact sales at https://github.com/fullappio/fullrevenue/issues"
        }
    };
    format!(
        "{} {} part of {where_}.",
        feature_name(feature),
        if is_plural(feature) { "are" } else { "is" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plans::PlanId;

    #[test]
    fn the_catalogue_holds_the_33_assignable_scopes() {
        let scopes: Vec<&str> = all_scopes().collect();
        assert_eq!(scopes.len(), 33);
        let mut unique = scopes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 33);
        assert!(!scopes.contains(&"project_configuration:api_keys:read_write"));
        assert!(scopes.contains(&"project_configuration:api_keys:read"));
    }

    #[test]
    fn groups_and_their_order_match_the_role_editor() {
        let groups: Vec<&str> = SCOPE_GROUPS.iter().map(|group| group.group).collect();
        assert_eq!(
            groups,
            [
                "Customers",
                "Product catalog",
                "Targeting",
                "Charts",
                "Project"
            ]
        );
        let counts: Vec<usize> = SCOPE_GROUPS
            .iter()
            .map(|group| group.scopes.len())
            .collect();
        assert_eq!(counts, [7, 12, 2, 3, 9]);
    }

    #[test]
    fn admin_only_and_unknown_scopes_are_refused() {
        let scopes = vec![
            "project_configuration:products:read".to_owned(),
            "project_configuration:api_keys:read_write".to_owned(),
            "nope".to_owned(),
        ];
        assert_eq!(
            rejected_scopes(&scopes),
            [
                "project_configuration:api_keys:read_write".to_owned(),
                "nope".to_owned()
            ]
        );
    }

    #[test]
    fn scopes_are_deduplicated_and_sorted_like_the_typescript() {
        let scopes = vec![
            "project_configuration:products:read".to_owned(),
            "charts_metrics:charts:read".to_owned(),
            "project_configuration:products:read".to_owned(),
        ];
        assert_eq!(
            normalize_scopes(&scopes),
            [
                "charts_metrics:charts:read".to_owned(),
                "project_configuration:products:read".to_owned()
            ]
        );
    }

    #[test]
    fn role_ranking_puts_admins_first_and_custom_roles_by_size() {
        let sizes = |role: &str| match role {
            "role_small" => Some(2),
            "role_big" => Some(9),
            _ => None,
        };
        assert!(rank("admin", &sizes) > rank("developer", &sizes));
        assert!(rank("developer", &sizes) > rank("role_big", &sizes));
        assert!(rank("role_big", &sizes) > rank("role_small", &sizes));
        assert!(rank("role_small", &sizes) > rank("viewer", &sizes));
        assert_eq!(rank("role_unknown", &sizes), 2000);
        // The 999 cap keeps any custom role below Developer.
        let huge = |_: &str| Some(10_000);
        assert!(rank("role_huge", &huge) < rank("developer", &huge));
    }

    #[test]
    fn locked_messages_name_the_plan() {
        assert_eq!(
            locked_message("custom_roles", PlanId::Pro),
            "Custom roles are part of Pro, which costs $0 until your apps make $10,000 a month. Start Pro in Billing."
        );
        assert_eq!(
            locked_message("scim", PlanId::Enterprise),
            "SCIM provisioning is part of Enterprise. Contact sales at https://github.com/fullappio/fullrevenue/issues."
        );
        assert_eq!(
            locked_message("organizations", PlanId::Enterprise),
            "Organizations are part of Enterprise. Contact sales at https://github.com/fullappio/fullrevenue/issues."
        );
    }
}
