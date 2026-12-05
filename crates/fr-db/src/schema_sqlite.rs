//! The SQLite schema (Cloudflare D1 and self-hosted SQLite).
//!
//! `packages/db/migrations-sqlite/0000_init.sql` (116 core tables) and `0001_ee.sql` (17 Enterprise
//! tables) are generated from the Postgres Drizzle migrations by `tools/d1/schema.mjs`; this module
//! embeds both so a native rusqlite connection can create the schema without a migrations directory
//! on disk, and so a test can assert the embedded copies are current.
//!
//! Translation rules and the list of Postgres-only constructs that were dropped are in
//! `tools/d1/README.md` and at the top of the SQL file. The file has no `PRAGMA` statements: the
//! driver owns connection settings (the D1 binding enforces foreign keys already, and [`apply`]
//! enables them for rusqlite).

/// The core schema (116 tables), one statement per table followed by the indexes.
pub const SCHEMA: &str = include_str!("../../../packages/db/migrations-sqlite/0000_init.sql");

/// The Enterprise schema (17 `ee_*` tables, `ee/LICENSE`), applied after [`SCHEMA`]. It references
/// core tables (`users`, `projects`, `sessions`), so it must be applied second.
pub const SCHEMA_EE: &str = include_str!("../../../packages/db/migrations-sqlite/0001_ee.sql");

/// Every table the schema creates, alphabetically. Kept in sync by `tools/d1/schema.mjs`, which
/// refuses to write the DDL when this list and `packages/db/src/schema.ts` disagree.
pub const TABLE_NAMES: &[&str] = &[
    "ad_reward_rules",
    "ad_reward_verifications",
    "ad_units",
    "ai_conversations",
    "ai_files",
    "ai_insights",
    "ai_messages",
    "ai_share_cards",
    "ai_stream_chunks",
    "ai_streams",
    "ai_tool_runs",
    "ai_usage",
    "alerts",
    "anomaly_checks",
    "api_keys",
    "apps",
    "archive_blobs",
    "audiences",
    "audit_logs",
    "auth_providers",
    "auth_tokens",
    "benchmark_aggregates",
    "benchmark_project_values",
    "benchmark_runs",
    "billing_accounts",
    "billing_invoices",
    "billing_meter_reports",
    "billing_notices",
    "billing_usage",
    "blocked_customers",
    "chart_annotations",
    "chart_rollup_state",
    "chart_rollups",
    "chart_shares",
    "config_blobs",
    "customer_activity",
    "customer_aliases",
    "customer_attributes",
    "customer_attribution",
    "customer_counts",
    "customers",
    "discount_codes",
    "discounts",
    "email_suppressions",
    "entitlement_products",
    "entitlements",
    "events",
    "experiment_enrollments",
    "experiments",
    "export_jobs",
    "export_runs",
    "funnel_events",
    "funnels",
    "fx_rates",
    "identity_links",
    "identity_sessions",
    "integration_deliveries",
    "integrations",
    "invites",
    "journey_feedback",
    "journey_sends",
    "media_assets",
    "memberships",
    "non_subscriptions",
    "notification_prefs",
    "notification_sends",
    "oauth_clients",
    "oauth_codes",
    "offerings",
    "package_products",
    "packages",
    "paywall_versions",
    "paywalls",
    "product_edit_rows",
    "product_edits",
    "product_prices",
    "products",
    "project_exports",
    "project_imports",
    "project_moves",
    "projects",
    "purchase_links",
    "rate_limits",
    "recovery_cases",
    "recovery_messages",
    "recovery_portal_links",
    "refund_policies",
    "refund_requests",
    "retention_offers",
    "saved_charts",
    "sdk_events",
    "sdk_versions",
    "sessions",
    "store_listing_syncs",
    "store_listings",
    "store_notifications",
    "stripe_connections",
    "subscriber_tokens",
    "subscriptions",
    "support_tickets",
    "targeting_rules",
    "transactions",
    "two_factor_recovery_codes",
    "users",
    "verified_pages",
    "virtual_currencies",
    "virtual_currency_balances",
    "virtual_currency_transactions",
    "web_checkouts",
    "web_configs",
    "web_domains",
    "web_products",
    "webhook_deliveries",
    "webhooks",
    "winback_campaigns",
    "winback_sends",
];

/// Every `ee_*` table [`SCHEMA_EE`] creates, alphabetically. Kept in sync by
/// `tools/d1/schema.mjs` against `ee/server/schema.ts`.
pub const TABLE_NAMES_EE: &[&str] = &[
    "ee_custom_roles",
    "ee_job_runs",
    "ee_membership_sources",
    "ee_org_audit_logs",
    "ee_org_members",
    "ee_org_projects",
    "ee_organizations",
    "ee_role_mappings",
    "ee_saml_assertions",
    "ee_scim_group_members",
    "ee_scim_groups",
    "ee_scim_tokens",
    "ee_scim_users",
    "ee_sso_connections",
    "ee_sso_domains",
    "ee_sso_requests",
    "ee_sso_sessions",
];

/// Every core table the SQLite schema creates, alphabetically.
pub fn table_names() -> Vec<&'static str> {
    TABLE_NAMES.to_vec()
}

/// Every Enterprise table [`SCHEMA_EE`] creates, alphabetically.
pub fn table_names_ee() -> Vec<&'static str> {
    TABLE_NAMES_EE.to_vec()
}

/// Create the whole schema on a native rusqlite connection.
///
/// Foreign keys are enabled on the connection first: D1 enforces them already, and the SQLite
/// driver in `fr_db::db::sqlite` does the same in `open`. The DDL itself carries no `PRAGMA`, so
/// `wrangler d1 migrations apply` sees only `CREATE` statements.
#[cfg(not(target_arch = "wasm32"))]
pub fn apply(client: &mut rusqlite::Connection) -> rusqlite::Result<()> {
    client.execute_batch("PRAGMA foreign_keys = ON;")?;
    client.execute_batch(SCHEMA)
}

/// Create the Enterprise tables on a native rusqlite connection. Call [`apply`] first: the EE schema
/// has foreign keys to core tables.
#[cfg(not(target_arch = "wasm32"))]
pub fn apply_ee(client: &mut rusqlite::Connection) -> rusqlite::Result<()> {
    client.execute_batch(SCHEMA_EE)
}
