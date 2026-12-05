//! What a full export contains, ported from `apps/server/src/services/archive/tables.ts`: every
//! table that belongs to a project, how its rows are found, which columns are secrets, and which
//! columns stay with the server they are on.
//!
//! `ARCHIVE_TABLES` is the same list, in the same order (foreign keys first). The column names and
//! primary keys themselves come from the database schema in the TypeScript server; this crate does
//! not depend on `fr-db`, so [`check_manifest`](crate::manifest::check_manifest) validates table
//! names and the schema tag but leaves a per-column check to the adapter that knows the schema
//! (see `docs` in the crate root).

/// The last migration of the build that writes archives. A target refuses a newer one.
pub const ARCHIVE_SCHEMA: &str = "0048_pro_live_gate";
/// The manifest's `format`.
pub const ARCHIVE_FORMAT: &str = "fullrevenue-export";
/// The manifest's `version`.
pub const ARCHIVE_VERSION: u32 = 1;

/// How a table's rows are found: its own project column, or through a parent table's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// `table.project_column = project_id`.
    Project(&'static str),
    /// `table.via IN (SELECT key FROM parent WHERE parent is in the project)`.
    Via {
        via: &'static str,
        parent: &'static str,
    },
}

/// What a secret column holds in the table file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretEmpty {
    Null,
    EmptyString,
    EmptyObject,
}

/// A secret column: the placeholder the table file holds, and whether the stored value is sealed
/// with the server key (and so travels open inside the encrypted secrets file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretColumn {
    pub name: &'static str,
    pub empty: SecretEmpty,
    pub sealed: bool,
}

impl SecretColumn {
    const fn open(name: &'static str, empty: SecretEmpty) -> Self {
        Self {
            name,
            empty,
            sealed: false,
        }
    }

    const fn sealed(name: &'static str, empty: SecretEmpty) -> Self {
        Self {
            name,
            empty,
            sealed: true,
        }
    }
}

/// One exported table, as the archive sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveTable {
    pub name: &'static str,
    pub scope: Scope,
    /// Rows per database page (big rows: smaller pages).
    pub page: Option<u32>,
    pub secrets: &'static [SecretColumn],
    /// Columns that stay with the server they are on (move state, the owner, DNS proof).
    pub local: &'static [&'static str],
    /// SQL a new row needs for a local column, over the archive row `r` (target side only).
    pub fill: &'static [(&'static str, &'static str)],
}

macro_rules! table {
    ($name:literal, $scope:expr) => {
        ArchiveTable {
            name: $name,
            scope: $scope,
            page: None,
            secrets: &[],
            local: &[],
            fill: &[],
        }
    };
    ($name:literal, $scope:expr, page = $page:literal) => {
        ArchiveTable {
            name: $name,
            scope: $scope,
            page: Some($page),
            secrets: &[],
            local: &[],
            fill: &[],
        }
    };
}

/// Every table of a project, in foreign-key order (the order an import writes them in).
pub const ARCHIVE_TABLES: &[ArchiveTable] = &[
    // Benchmark sharing is consent given on one server (FullRevenue Cloud): a moved project starts not sharing.
    ArchiveTable {
        local: &[
            "owner_user_id",
            "move_state",
            "moved_to_url",
            "move_updated_at",
            "moved_in_at",
            "moved_in_from",
            "benchmarks_share",
            "benchmarks_category",
            "benchmarks_shared_at",
        ],
        ..table!("projects", Scope::Project("id"))
    },
    ArchiveTable {
        secrets: &[
            SecretColumn::open("credentials", SecretEmpty::EmptyObject),
            SecretColumn::sealed("secrets", SecretEmpty::Null),
            SecretColumn::open("secret_hints", SecretEmpty::EmptyObject),
        ],
        ..table!("apps", Scope::Project("project_id"))
    },
    // Who granted an OAuth key, and to which client, stays on this server (accounts and OAuth clients are not moved).
    ArchiveTable {
        local: &["created_by_user_id", "oauth_client_id"],
        ..table!("api_keys", Scope::Project("project_id"))
    },
    table!("products", Scope::Project("project_id")),
    table!("product_prices", Scope::Project("project_id")),
    table!("entitlements", Scope::Project("project_id")),
    table!(
        "entitlement_products",
        Scope::Via {
            via: "entitlement_id",
            parent: "entitlements"
        }
    ),
    table!("offerings", Scope::Project("project_id")),
    table!(
        "packages",
        Scope::Via {
            via: "offering_id",
            parent: "offerings"
        }
    ),
    table!(
        "package_products",
        Scope::Via {
            via: "package_id",
            parent: "packages"
        }
    ),
    table!("customers", Scope::Project("project_id")),
    table!("customer_aliases", Scope::Project("project_id")),
    table!(
        "customer_attributes",
        Scope::Via {
            via: "customer_id",
            parent: "customers"
        }
    ),
    table!("customer_attribution", Scope::Project("project_id")),
    table!("subscriptions", Scope::Project("project_id")),
    table!("non_subscriptions", Scope::Project("project_id")),
    table!("transactions", Scope::Project("project_id")),
    table!("events", Scope::Project("project_id"), page = 500),
    ArchiveTable {
        secrets: &[
            SecretColumn::open("signing_secret", SecretEmpty::EmptyString),
            SecretColumn::open("authorization_header", SecretEmpty::Null),
        ],
        ..table!("webhooks", Scope::Project("project_id"))
    },
    table!(
        "webhook_deliveries",
        Scope::Via {
            via: "webhook_id",
            parent: "webhooks"
        }
    ),
    table!("sdk_versions", Scope::Project("project_id")),
    table!(
        "store_notifications",
        Scope::Project("project_id"),
        page = 200
    ),
    table!("alerts", Scope::Project("project_id")),
    table!("virtual_currencies", Scope::Project("project_id")),
    table!(
        "virtual_currency_balances",
        Scope::Via {
            via: "customer_id",
            parent: "customers"
        }
    ),
    table!(
        "virtual_currency_transactions",
        Scope::Project("project_id")
    ),
    table!("audit_logs", Scope::Project("project_id")),
    table!("paywalls", Scope::Project("project_id"), page = 50),
    table!(
        "paywall_versions",
        Scope::Via {
            via: "paywall_id",
            parent: "paywalls"
        },
        page = 50
    ),
    table!("media_assets", Scope::Project("project_id"), page = 10),
    table!("saved_charts", Scope::Project("project_id")),
    // Chart annotations and share links (prd/charts/PRD.md, migration 0028). A share link keeps its token, so it opens
    // on the target once its host serves the project; its snapshot and PNG make big rows.
    table!("chart_annotations", Scope::Project("project_id")),
    table!("chart_shares", Scope::Project("project_id"), page = 50),
    table!("audiences", Scope::Project("project_id")),
    table!("targeting_rules", Scope::Project("project_id")),
    table!("experiments", Scope::Project("project_id")),
    table!(
        "experiment_enrollments",
        Scope::Via {
            via: "experiment_id",
            parent: "experiments"
        }
    ),
    table!("sdk_events", Scope::Project("project_id"), page = 500),
    table!("customer_activity", Scope::Project("project_id")),
    ArchiveTable {
        secrets: &[
            SecretColumn::sealed("secrets", SecretEmpty::Null),
            SecretColumn::open("secret_hints", SecretEmpty::EmptyObject),
        ],
        ..table!("integrations", Scope::Project("project_id"))
    },
    table!(
        "integration_deliveries",
        Scope::Via {
            via: "integration_id",
            parent: "integrations"
        },
        page = 200
    ),
    ArchiveTable {
        secrets: &[
            SecretColumn::sealed("secrets", SecretEmpty::Null),
            SecretColumn::open("secret_hints", SecretEmpty::EmptyObject),
        ],
        ..table!("export_jobs", Scope::Project("project_id"))
    },
    table!(
        "export_runs",
        Scope::Via {
            via: "job_id",
            parent: "export_jobs"
        }
    ),
    table!("refund_policies", Scope::Project("project_id")),
    table!("refund_requests", Scope::Project("project_id")),
    table!("retention_offers", Scope::Project("project_id")),
    table!("support_tickets", Scope::Project("project_id")),
    table!("winback_campaigns", Scope::Project("project_id")),
    table!("winback_sends", Scope::Project("project_id")),
    table!("email_suppressions", Scope::Project("project_id")),
    table!("web_configs", Scope::Project("project_id")),
    table!("web_products", Scope::Project("project_id")),
    // A custom domain is proven per server (its TXT record names this server's token, its CNAME points here): the target
    // never takes "verified" from an archive. It gets its own token, and the domain waits for Verify there.
    ArchiveTable {
        local: &[
            "verification_token",
            "status",
            "verified_at",
            "checked_at",
            "error",
        ],
        fill: &[
            (
                "verification_token",
                "replace(gen_random_uuid()::text, '-', '')",
            ),
            (
                "status",
                "CASE WHEN r.custom_domain IS NULL THEN 'none' ELSE 'pending' END",
            ),
        ],
        ..table!("web_domains", Scope::Project("project_id"))
    },
    table!("purchase_links", Scope::Project("project_id")),
    table!("funnels", Scope::Project("project_id"), page = 100),
    table!("funnel_events", Scope::Project("project_id")),
    ArchiveTable {
        secrets: &[SecretColumn::open("redemption_seed", SecretEmpty::Null)],
        ..table!("web_checkouts", Scope::Project("project_id"))
    },
    table!("discounts", Scope::Project("project_id")),
    table!("discount_codes", Scope::Project("project_id")),
    table!("ad_reward_rules", Scope::Project("project_id")),
    table!("ad_reward_verifications", Scope::Project("project_id")),
    table!("ad_units", Scope::Project("project_id")),
    table!("ai_share_cards", Scope::Project("project_id")),
    table!("auth_providers", Scope::Project("project_id")),
    table!("identity_links", Scope::Project("project_id")),
    table!("identity_sessions", Scope::Project("project_id")),
    table!("blocked_customers", Scope::Project("project_id")),
    // A custom domain arrives unproven: the new server checks its DNS again, and never inherits a certificate's hostname.
    ArchiveTable {
        local: &[
            "domain_token",
            "domain_status",
            "domain_verified_at",
            "domain_checked_at",
            "domain_error",
            "domain_hostname_id",
            "domain_ssl_status",
        ],
        fill: &[
            (
                "domain_token",
                "CASE WHEN r.custom_domain IS NULL THEN NULL ELSE replace(gen_random_uuid()::text, '-', '') END",
            ),
            (
                "domain_status",
                "CASE WHEN r.custom_domain IS NULL THEN 'none' ELSE 'pending' END",
            ),
        ],
        ..table!("verified_pages", Scope::Project("project_id"))
    },
    // Connect with Stripe (prd/web-billing/PRD.md §8): the sealed account id travels in apps.secrets, so its routing row comes
    // too. On a server with another Connect platform the app then says to connect again. A sign-in in progress stays here.
    ArchiveTable {
        local: &[
            "pending_state_hash",
            "pending_nonce_hash",
            "pending_until",
            "pending_mode",
            "redirect_uri",
            "connected_by",
        ],
        ..table!("stripe_connections", Scope::Project("project_id"))
    },
    // Payment recovery (prd/payment-recovery/PRD.md): cases keep their link tokens, so emails already sent keep working.
    table!("recovery_cases", Scope::Project("project_id")),
    table!("recovery_messages", Scope::Project("project_id")),
];

/// Tables that are not in an archive, and why (the manifest's `excluded`).
pub const NOT_EXPORTED: &[(&str, &str)] = &[
    (
        "chart_rollups",
        "Daily chart rollups are derived from the ledger; the target builds its own.",
    ),
    (
        "chart_rollup_state",
        "Where the rollups stand on this server; the target builds its own.",
    ),
    (
        "users",
        "Accounts stay on their server; members.json lists collaborators by email and role.",
    ),
    (
        "memberships",
        "Collaborators come over by email (members.json); people with an account on the target are added with their role.",
    ),
    ("sessions", "Dashboard sign-ins belong to one server."),
    (
        "subscriber_tokens",
        "Subscriber access tokens last one hour; apps ask for new ones.",
    ),
    (
        "oauth_clients",
        "MCP clients register again with the new server.",
    ),
    ("oauth_codes", "One-time codes that last minutes."),
    (
        "fx_rates",
        "Exchange rates are shared by every project; the target has or downloads them.",
    ),
    (
        "auth_tokens",
        "Password reset and verification links belong to one server.",
    ),
    ("invites", "Pending invites are sent again from the target."),
    ("rate_limits", "Counters of one server."),
    (
        "customer_counts",
        "A cache of counts, made again on the target from its own customers.",
    ),
    (
        "config_blobs",
        "Remote-config blobs are shared and rebuilt by the target on the first request.",
    ),
    (
        "ai_conversations",
        "FullRevenue AI conversations belong to one person (and on Cloud live in Durable Objects).",
    ),
    ("ai_messages", "Part of FullRevenue AI conversations."),
    ("ai_streams", "Part of FullRevenue AI conversations."),
    ("ai_stream_chunks", "Part of FullRevenue AI conversations."),
    (
        "ai_files",
        "Files attached to FullRevenue AI conversations.",
    ),
    ("ai_tool_runs", "Part of FullRevenue AI conversations."),
    ("ai_usage", "Daily model usage counters of one server."),
    ("project_exports", "Exports of this server."),
    ("archive_blobs", "Archive files of this server."),
    ("project_imports", "Imports into this server."),
    ("project_moves", "Moves this server runs."),
    (
        "billing_accounts",
        "FullRevenue Cloud billing is per account and server.",
    ),
    (
        "billing_usage",
        "FullRevenue Cloud billing is per account and server.",
    ),
    (
        "billing_meter_reports",
        "FullRevenue Cloud billing is per account and server.",
    ),
    (
        "billing_invoices",
        "FullRevenue Cloud billing is per account and server.",
    ),
    (
        "billing_notices",
        "FullRevenue Cloud billing is per account and server.",
    ),
    (
        "recovery_portal_links",
        "One-time payment links that last 30 minutes.",
    ),
    (
        "two_factor_recovery_codes",
        "Two-factor recovery codes belong to one account on one server.",
    ),
    (
        "notification_prefs",
        "Each person's email choices stay with their account; they choose again on the target.",
    ),
    (
        "notification_sends",
        "Which summary and alert emails this server already sent.",
    ),
    (
        "journey_sends",
        "Which onboarding and growth emails FullRevenue Cloud already sent to this account.",
    ),
    (
        "journey_feedback",
        "Answers to FullRevenue Cloud's own emails (ratings, reasons for leaving).",
    ),
    (
        "anomaly_checks",
        "Daily revenue anomaly results of this server; the target checks again.",
    ),
    (
        "store_listings",
        "A cache of App Store and Google Play prices; the target reads them from the stores again.",
    ),
    (
        "store_listing_syncs",
        "When this server last read each app's store prices.",
    ),
    (
        "product_edits",
        "Product editor files describe changes already made in the stores; the audit log, which is exported, records every store write.",
    ),
    ("product_edit_rows", "Part of product editor files."),
    (
        "benchmark_project_values",
        "Benchmarks are computed on FullRevenue Cloud from projects that share there; rebuilt nightly.",
    ),
    (
        "benchmark_aggregates",
        "Peer percentiles across projects, not one project's data.",
    ),
    (
        "benchmark_runs",
        "Runs of this server's nightly benchmark job.",
    ),
    (
        "ai_insights",
        "This week's growth insights are written again by the target (they are a cache of the project's numbers).",
    ),
];

/// The archive table with this name, if it is exported.
pub fn archive_table(name: &str) -> Option<&'static ArchiveTable> {
    ARCHIVE_TABLES.iter().find(|t| t.name == name)
}

/// Whether an archive carries this table.
pub fn is_exported(name: &str) -> bool {
    archive_table(name).is_some()
}

/// Why this table is not exported, if it is one of them.
pub fn not_exported_why(name: &str) -> Option<&'static str> {
    NOT_EXPORTED
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, why)| *why)
}

/// Whether a column stays with the server it is on (it never appears in an archive's table files).
pub fn is_local_column(table: &str, column: &str) -> bool {
    archive_table(table).is_some_and(|t| t.local.contains(&column))
}

/// Every secret column in `table.column` form, for the manifest's `secrets.columns`.
pub fn secret_columns() -> Vec<String> {
    ARCHIVE_TABLES
        .iter()
        .flat_map(|t| {
            t.secrets
                .iter()
                .map(move |c| format!("{}.{}", t.name, c.name))
        })
        .collect()
}

/// The tables the manifest lists as excluded: every not-exported table except billing and this
/// server's own archives, as `export.ts` filters them.
pub fn excluded_tables() -> Vec<(&'static str, &'static str)> {
    NOT_EXPORTED
        .iter()
        .copied()
        .filter(|(name, _)| {
            !name.starts_with("billing_")
                && !matches!(
                    *name,
                    "project_exports" | "archive_blobs" | "project_imports" | "project_moves"
                )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn tables_and_the_excluded_list_do_not_overlap() {
        let exported: BTreeSet<&str> = ARCHIVE_TABLES.iter().map(|t| t.name).collect();
        let excluded: BTreeSet<&str> = NOT_EXPORTED.iter().map(|(n, _)| *n).collect();
        assert!(exported.is_disjoint(&excluded));
        assert_eq!(exported.len(), ARCHIVE_TABLES.len());
        assert_eq!(excluded.len(), NOT_EXPORTED.len());
    }

    #[test]
    fn the_excluded_list_matches_the_export_filter() {
        let names: Vec<&str> = excluded_tables().iter().map(|(n, _)| *n).collect();
        assert!(!names.iter().any(|n| n.starts_with("billing_")));
        assert!(!names.contains(&"project_exports"));
        assert!(names.contains(&"users"));
        assert!(names.contains(&"chart_rollups"));
    }

    #[test]
    fn scopes_reach_every_table() {
        assert_eq!(
            archive_table("customers").unwrap().scope,
            Scope::Project("project_id")
        );
        assert_eq!(
            archive_table("packages").unwrap().scope,
            Scope::Via {
                via: "offering_id",
                parent: "offerings"
            }
        );
        assert!(is_exported("apps"));
        assert!(!is_exported("users"));
        assert!(is_local_column("projects", "owner_user_id"));
        assert!(!is_local_column("projects", "name"));
        assert_eq!(
            not_exported_why("users").unwrap(),
            "Accounts stay on their server; members.json lists collaborators by email and role."
        );
    }

    #[test]
    fn secret_columns_cover_apps_webhooks_and_integrations() {
        let cols = secret_columns();
        assert!(cols.contains(&"apps.credentials".to_string()));
        assert!(cols.contains(&"apps.secrets".to_string()));
        assert!(cols.contains(&"webhooks.signing_secret".to_string()));
        assert!(cols.contains(&"web_checkouts.redemption_seed".to_string()));
        let apps = archive_table("apps").unwrap();
        assert!(
            apps.secrets
                .iter()
                .find(|c| c.name == "secrets")
                .unwrap()
                .sealed
        );
        let hooks = archive_table("webhooks").unwrap();
        assert_eq!(hooks.secrets[0].empty, SecretEmpty::EmptyString);
    }

    #[test]
    fn the_exported_tables_match_tables_ts_in_order() {
        let expected = [
            "projects",
            "apps",
            "api_keys",
            "products",
            "product_prices",
            "entitlements",
            "entitlement_products",
            "offerings",
            "packages",
            "package_products",
            "customers",
            "customer_aliases",
            "customer_attributes",
            "customer_attribution",
            "subscriptions",
            "non_subscriptions",
            "transactions",
            "events",
            "webhooks",
            "webhook_deliveries",
            "sdk_versions",
            "store_notifications",
            "alerts",
            "virtual_currencies",
            "virtual_currency_balances",
            "virtual_currency_transactions",
            "audit_logs",
            "paywalls",
            "paywall_versions",
            "media_assets",
            "saved_charts",
            "chart_annotations",
            "chart_shares",
            "audiences",
            "targeting_rules",
            "experiments",
            "experiment_enrollments",
            "sdk_events",
            "customer_activity",
            "integrations",
            "integration_deliveries",
            "export_jobs",
            "export_runs",
            "refund_policies",
            "refund_requests",
            "retention_offers",
            "support_tickets",
            "winback_campaigns",
            "winback_sends",
            "email_suppressions",
            "web_configs",
            "web_products",
            "web_domains",
            "purchase_links",
            "funnels",
            "funnel_events",
            "web_checkouts",
            "discounts",
            "discount_codes",
            "ad_reward_rules",
            "ad_reward_verifications",
            "ad_units",
            "ai_share_cards",
            "auth_providers",
            "identity_links",
            "identity_sessions",
            "blocked_customers",
            "verified_pages",
            "stripe_connections",
            "recovery_cases",
            "recovery_messages",
        ];
        let actual: Vec<&str> = ARCHIVE_TABLES.iter().map(|t| t.name).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn the_excluded_list_matches_not_exported_in_order() {
        let expected = [
            "chart_rollups",
            "chart_rollup_state",
            "users",
            "memberships",
            "sessions",
            "subscriber_tokens",
            "oauth_clients",
            "oauth_codes",
            "fx_rates",
            "auth_tokens",
            "invites",
            "rate_limits",
            "customer_counts",
            "config_blobs",
            "ai_conversations",
            "ai_messages",
            "ai_streams",
            "ai_stream_chunks",
            "ai_files",
            "ai_tool_runs",
            "ai_usage",
            "project_exports",
            "archive_blobs",
            "project_imports",
            "project_moves",
            "billing_accounts",
            "billing_usage",
            "billing_meter_reports",
            "billing_invoices",
            "billing_notices",
            "recovery_portal_links",
            "two_factor_recovery_codes",
            "notification_prefs",
            "notification_sends",
            "journey_sends",
            "journey_feedback",
            "anomaly_checks",
            "store_listings",
            "store_listing_syncs",
            "product_edits",
            "product_edit_rows",
            "benchmark_project_values",
            "benchmark_aggregates",
            "benchmark_runs",
            "ai_insights",
        ];
        let actual: Vec<&str> = NOT_EXPORTED.iter().map(|(name, _)| *name).collect();
        assert_eq!(actual, expected);
    }
}
