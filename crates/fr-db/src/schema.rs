//! The public tables of the FullRevenue schema.
//!
//! The schema itself is not redefined here: `packages/db/migrations/*.sql` remains the only source of
//! truth. This is the checklist the migration test uses to prove that the Rust migrator created every
//! table Drizzle's `packages/db/src/schema.ts` declares. Keep it in sync when a migration adds a table;
//! the unit test below fails on duplicates, and `tests/migrate_pg.rs` fails when one is missing from a
//! freshly migrated database.

/// Every `pgTable("…")` in `packages/db/src/schema.ts`, alphabetically.
pub const TABLES: &[&str] = &[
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::TABLES;

    #[test]
    fn lists_all_116_tables() {
        assert_eq!(TABLES.len(), 116);
    }

    #[test]
    fn has_no_duplicates() {
        let unique: BTreeSet<_> = TABLES.iter().copied().collect();
        assert_eq!(unique.len(), TABLES.len(), "duplicate table name in TABLES");
    }

    #[test]
    fn names_are_sorted_lowercase_identifiers() {
        let mut sorted = TABLES.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, TABLES);

        for table in TABLES {
            assert!(!table.is_empty());
            assert!(
                table
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{table} is not a lowercase SQL identifier"
            );
        }
    }
}
