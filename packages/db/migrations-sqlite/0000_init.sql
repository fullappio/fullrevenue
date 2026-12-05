-- FullRevenue SQLite schema (Cloudflare D1 and self-hosted SQLite).
--
-- GENERATED FILE — do not edit. Regenerate with: node tools/d1/schema.mjs
--
-- Part 1 of 2: the 116 core tables. Part 2 (`0001_ee.sql`) adds the 17 `ee_*` Enterprise
-- tables from ee/server/schema.ts and is applied after this file.
--
-- Source: packages/db/migrations/*.sql (47 Drizzle migrations, replayed in journal order and folded:
-- every ALTER TABLE and every CREATE/DROP INDEX is applied before this file is written).
-- Cross-checked at generation time against packages/db/src/schema.ts (116 pgTables),
-- ee/server/schema.ts (17 pgTables, written to 0001_ee.sql) and the Drizzle snapshot
-- 0049 (133 tables).
--
-- 116 tables, 1241 columns, 147 indexes (10 partial), 166 foreign keys.
-- Data statements in the migrations and COMMENT ON COLUMN are intentionally not translated; see tools/d1/README.md.
--
-- Translation rules applied here (all verified by node tools/d1/schema.mjs):
--   - now()/CURRENT_TIMESTAMP -> (strftime('%Y-%m-%dT%H:%M:%fZ','now')) (millisecond ISO-8601 UTC, the format fr-db writes)
--   - boolean literals true/false -> 1/0 (INTEGER); columns are INTEGER, not SQLite's TRUE/FALSE keywords, so raw i64 reads work
--   - jsonb/json defaults '{}'::jsonb and '[]'::jsonb -> '{}' and '[]' TEXT (the JSON text fr-api stores)
--   - text[] defaults '{}'::text[] -> '[]' TEXT (JSON array text); text[] columns are TEXT
--   - replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', '') -> (lower(hex(randomblob(16)) || hex(randomblob(16)))) : same 32-char hex token shape
--   - numeric/double precision -> REAL (SQLite has no decimal); integer/bigint -> INTEGER
--   - timestamptz/timestamp -> TEXT ISO-8601; no DEFAULT CURRENT_TIMESTAMP anywhere, so comparisons stay ISO-vs-ISO
--   - uuid -> TEXT, bytea -> BLOB (no column in this file uses them today; the mapping is here for completeness)
--   - single-column and composite PRIMARY KEYs are table constraints, so a TEXT key never becomes a rowid alias
--   - FKs are declared with their Postgres ON DELETE actions (CASCADE/RESTRICT/SET NULL); ON UPDATE NO ACTION is the SQLite default and is omitted
--   - partial indexes keep their WHERE clause with table qualifiers and casts removed
--   - ALTER TABLE ADD/DROP COLUMN, SET/DROP DEFAULT, SET/DROP NOT NULL, ADD/DROP CONSTRAINT are folded into the CREATE TABLE
--   - CREATE/DROP INDEX are folded: only indexes that survive all migrations are emitted
--   - COMMENT ON COLUMN is dropped (SQLite has no comments on columns; the text survives in schema.ts)
--   - data statements (UPDATE/INSERT in later migrations) are not translated: the SQLite database starts empty; the data copy is a separate step
--
-- Defaults rewritten while replaying the migrations (a table recreated by a later migration is
-- counted once per definition, so these are rewrite counts, not final column counts):
--   15x '[]'::jsonb -> '[]'
--   29x '{}'::jsonb -> '{}'
--   2x '{}'::text[] -> '[]'
--   27x false -> 0
--   138x now() -> (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
--   1x replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', '') -> (lower(hex(randomblob(16)) || hex(randomblob(16))))
--   15x true -> 1
--
-- Statements not carried over (count from the migrations): 2 COMMENT ON, 2 INSERT, 10 UPDATE, 1 WITH.
-- Indexes dropped by a later migration (and therefore absent): customers_project, events_customer.

-- Tables are in dependency order (a referenced table is created before its referrers).

CREATE TABLE "ai_usage" (
  "key" TEXT NOT NULL,
  "day" TEXT NOT NULL,
  "turns" INTEGER NOT NULL DEFAULT 0,
  "input_tokens" INTEGER NOT NULL DEFAULT 0,
  "output_tokens" INTEGER NOT NULL DEFAULT 0,
  CONSTRAINT "ai_usage_key_day_pk" PRIMARY KEY ("key", "day")
);

CREATE TABLE "archive_blobs" (
  "key" TEXT NOT NULL,
  "data_base64" TEXT NOT NULL,
  "size" INTEGER NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("key")
);

CREATE TABLE "benchmark_aggregates" (
  "category" TEXT NOT NULL,
  "platform" TEXT NOT NULL,
  "country" TEXT NOT NULL,
  "metric" TEXT NOT NULL,
  "projects" INTEGER NOT NULL,
  "p10" REAL,
  "p25" REAL NOT NULL,
  "p50" REAL NOT NULL,
  "p75" REAL NOT NULL,
  "p90" REAL,
  "computed_on" TEXT NOT NULL,
  CONSTRAINT "benchmark_aggregates_category_platform_country_metric_pk" PRIMARY KEY ("category", "platform", "country", "metric")
);

CREATE TABLE "benchmark_runs" (
  "day" TEXT NOT NULL,
  "started_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "aggregated_at" TEXT,
  "projects" INTEGER NOT NULL DEFAULT 0,
  "groups" INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY ("day")
);

CREATE TABLE "billing_meter_reports" (
  "user_id" TEXT NOT NULL,
  "month" TEXT NOT NULL,
  "cents" INTEGER NOT NULL,
  "identifier" TEXT NOT NULL,
  "reported_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "billing_meter_reports_user_id_month_pk" PRIMARY KEY ("user_id", "month")
);

CREATE TABLE "billing_notices" (
  "user_id" TEXT NOT NULL,
  "key" TEXT NOT NULL,
  "sent_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "billing_notices_user_id_key_pk" PRIMARY KEY ("user_id", "key")
);

CREATE TABLE "billing_usage" (
  "project_id" TEXT NOT NULL,
  "month" TEXT NOT NULL,
  "owner_user_id" TEXT,
  "project_name" TEXT,
  "tracked_revenue_usd" REAL NOT NULL DEFAULT 0,
  "transactions" INTEGER NOT NULL DEFAULT 0,
  "computed_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "billing_usage_project_id_month_pk" PRIMARY KEY ("project_id", "month")
);

CREATE TABLE "config_blobs" (
  "ref" TEXT NOT NULL,
  "data" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("ref")
);

CREATE TABLE "fx_rates" (
  "date" TEXT NOT NULL,
  "rates" TEXT NOT NULL,
  "fetched_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "source" TEXT NOT NULL DEFAULT 'ecb',
  CONSTRAINT "fx_rates_source_date_pk" PRIMARY KEY ("source", "date")
);

CREATE TABLE "oauth_clients" (
  "id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "redirect_uris" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id")
);

CREATE TABLE "rate_limits" (
  "key" TEXT NOT NULL,
  "window_start" TEXT NOT NULL,
  "count" INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY ("key")
);

CREATE TABLE "users" (
  "id" TEXT NOT NULL,
  "email" TEXT NOT NULL,
  "name" TEXT,
  "password_hash" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "plan" TEXT NOT NULL DEFAULT 'none',
  "email_verified_at" TEXT,
  "alert_emails" INTEGER NOT NULL DEFAULT 1,
  "insights_emails" INTEGER NOT NULL DEFAULT 1,
  "theme" TEXT NOT NULL DEFAULT 'system',
  "tint" TEXT,
  "week_start" INTEGER NOT NULL DEFAULT 1,
  "display_currency" TEXT NOT NULL DEFAULT 'USD',
  "totp_secret" TEXT,
  "totp_enabled_at" TEXT,
  "totp_last_step" INTEGER,
  "password_changed_at" TEXT,
  "integration_alert_emails" INTEGER NOT NULL DEFAULT 1,
  "product_emails" INTEGER NOT NULL DEFAULT 1,
  "time_zone" TEXT,
  "journey_path" TEXT,
  "referral_code" TEXT,
  "referred_by" TEXT,
  PRIMARY KEY ("id")
);

CREATE TABLE "auth_tokens" (
  "hash" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "email" TEXT NOT NULL,
  "expires_at" TEXT NOT NULL,
  "used_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "new_email" TEXT,
  PRIMARY KEY ("hash"),
  CONSTRAINT "auth_tokens_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "billing_accounts" (
  "user_id" TEXT NOT NULL,
  "plan" TEXT NOT NULL DEFAULT 'none',
  "status" TEXT NOT NULL DEFAULT 'none',
  "stripe_customer_id" TEXT,
  "stripe_subscription_id" TEXT,
  "current_period_end" TEXT,
  "cancel_at" TEXT,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "standard_started_at" TEXT,
  "live_at" TEXT,
  "grace_ends_at" TEXT,
  PRIMARY KEY ("user_id"),
  CONSTRAINT "billing_accounts_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "billing_invoices" (
  "id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "number" TEXT,
  "status" TEXT NOT NULL,
  "amount_due" INTEGER NOT NULL DEFAULT 0,
  "amount_paid" INTEGER NOT NULL DEFAULT 0,
  "currency" TEXT NOT NULL DEFAULT 'usd',
  "period_start" TEXT,
  "period_end" TEXT,
  "hosted_invoice_url" TEXT,
  "invoice_pdf" TEXT,
  "created_at" TEXT NOT NULL,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "billing_invoices_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "journey_feedback" (
  "user_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "value" TEXT NOT NULL,
  "comment" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "journey_feedback_user_id_kind_pk" PRIMARY KEY ("user_id", "kind"),
  CONSTRAINT "journey_feedback_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "journey_sends" (
  "user_id" TEXT NOT NULL,
  "step" TEXT NOT NULL,
  "token_hash" TEXT,
  "sent_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "journey_sends_user_id_step_pk" PRIMARY KEY ("user_id", "step"),
  CONSTRAINT "journey_sends_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "project_imports" (
  "id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "token_hash" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'open',
  "project_id" TEXT,
  "source_url" TEXT,
  "manifest" TEXT,
  "files_done" TEXT NOT NULL DEFAULT '{}',
  "secret_key" TEXT,
  "report" TEXT NOT NULL DEFAULT '{}',
  "verify" TEXT,
  "expires_at" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "finished_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "project_imports_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "projects" (
  "id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "transfer_behavior" TEXT NOT NULL DEFAULT 'transfer',
  "sandbox_transfer_behavior" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "customer_center" TEXT,
  "refund_settings" TEXT,
  "ai_access" TEXT NOT NULL DEFAULT 'read_write',
  "first_sale_dismissed_at" TEXT,
  "sandbox_testing_access" TEXT NOT NULL DEFAULT 'anybody',
  "sandbox_testers" TEXT NOT NULL DEFAULT '[]',
  "owner_user_id" TEXT,
  "brand" TEXT,
  "auth_settings" TEXT,
  "move_state" TEXT,
  "moved_to_url" TEXT,
  "move_updated_at" TEXT,
  "moved_in_at" TEXT,
  "moved_in_from" TEXT,
  "recovery_settings" TEXT,
  "benchmarks_share" INTEGER NOT NULL DEFAULT 0,
  "benchmarks_category" TEXT,
  "benchmarks_shared_at" TEXT,
  "rc_import_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "projects_owner_user_id_users_id_fk" FOREIGN KEY ("owner_user_id") REFERENCES "users" ("id") ON DELETE SET NULL
);

CREATE TABLE "ad_reward_rules" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "enabled" INTEGER NOT NULL DEFAULT 1,
  "position" INTEGER NOT NULL,
  "app_id" TEXT,
  "ad_unit_id" TEXT,
  "reward_item" TEXT,
  "kind" TEXT NOT NULL,
  "currency_code" TEXT,
  "amount" INTEGER,
  "multiplier" REAL,
  "entitlement_id" TEXT,
  "duration_minutes" INTEGER,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "ad_reward_rules_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "ad_units" (
  "project_id" TEXT NOT NULL,
  "network" TEXT NOT NULL,
  "ad_unit_id" TEXT NOT NULL,
  "account_id" TEXT,
  "network_app_id" TEXT,
  "display_name" TEXT NOT NULL,
  "format" TEXT,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "ad_units_project_id_network_ad_unit_id_pk" PRIMARY KEY ("project_id", "network", "ad_unit_id"),
  CONSTRAINT "ad_units_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_conversations" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "title" TEXT NOT NULL DEFAULT 'New conversation',
  "runtime" TEXT NOT NULL DEFAULT 'postgres',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ai_conversations_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "ai_conversations_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_files" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "media_type" TEXT NOT NULL,
  "size" INTEGER NOT NULL,
  "data_base64" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ai_files_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "ai_files_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_insights" (
  "project_id" TEXT NOT NULL,
  "week" TEXT NOT NULL,
  "status" TEXT NOT NULL,
  "insights" TEXT NOT NULL DEFAULT '[]',
  "data" TEXT,
  "provider" TEXT,
  "model" TEXT,
  "error" TEXT,
  "generated_by" TEXT,
  "generated_at" TEXT,
  "emailed_at" TEXT,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "ai_insights_project_id_week_pk" PRIMARY KEY ("project_id", "week"),
  CONSTRAINT "ai_insights_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_messages" (
  "conversation_id" TEXT NOT NULL,
  "id" TEXT NOT NULL,
  "position" INTEGER NOT NULL,
  "role" TEXT NOT NULL,
  "message" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "ai_messages_conversation_id_id_pk" PRIMARY KEY ("conversation_id", "id"),
  CONSTRAINT "ai_messages_conversation_id_ai_conversations_id_fk" FOREIGN KEY ("conversation_id") REFERENCES "ai_conversations" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_share_cards" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "data" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ai_share_cards_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_streams" (
  "id" TEXT NOT NULL,
  "conversation_id" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'streaming',
  "error" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ai_streams_conversation_id_ai_conversations_id_fk" FOREIGN KEY ("conversation_id") REFERENCES "ai_conversations" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_stream_chunks" (
  "stream_id" TEXT NOT NULL,
  "seq" INTEGER NOT NULL,
  "chunk" TEXT NOT NULL,
  CONSTRAINT "ai_stream_chunks_stream_id_seq_pk" PRIMARY KEY ("stream_id", "seq"),
  CONSTRAINT "ai_stream_chunks_stream_id_ai_streams_id_fk" FOREIGN KEY ("stream_id") REFERENCES "ai_streams" ("id") ON DELETE CASCADE
);

CREATE TABLE "ai_tool_runs" (
  "conversation_id" TEXT NOT NULL,
  "tool_call_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "tool_name" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "ai_tool_runs_conversation_id_tool_call_id_pk" PRIMARY KEY ("conversation_id", "tool_call_id"),
  CONSTRAINT "ai_tool_runs_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "alerts" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "subject_id" TEXT NOT NULL,
  "status" TEXT NOT NULL,
  "message" TEXT,
  "opened_at" TEXT NOT NULL,
  "last_notified_at" TEXT,
  "resolved_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "alerts_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "anomaly_checks" (
  "project_id" TEXT NOT NULL,
  "day" TEXT NOT NULL,
  "result" TEXT NOT NULL,
  "checked_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "anomaly_checks_project_id_day_pk" PRIMARY KEY ("project_id", "day"),
  CONSTRAINT "anomaly_checks_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "api_keys" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "version" INTEGER NOT NULL DEFAULT 2,
  "hash" TEXT NOT NULL,
  "prefix" TEXT NOT NULL,
  "permissions" TEXT NOT NULL DEFAULT '[]',
  "last_used_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_by_user_id" TEXT,
  "oauth_client_id" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "api_keys_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "api_keys_created_by_user_id_users_id_fk" FOREIGN KEY ("created_by_user_id") REFERENCES "users" ("id") ON DELETE SET NULL,
  CONSTRAINT "api_keys_oauth_client_id_oauth_clients_id_fk" FOREIGN KEY ("oauth_client_id") REFERENCES "oauth_clients" ("id") ON DELETE SET NULL
);

CREATE TABLE "apps" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "type" TEXT NOT NULL,
  "bundle_id" TEXT,
  "public_key" TEXT NOT NULL,
  "credentials" TEXT NOT NULL DEFAULT '{}',
  "notification_forward_url" TEXT,
  "last_notification_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "voided_purchases_checked_at" TEXT,
  "credentials_status" TEXT,
  "credentials_error" TEXT,
  "credentials_checked_at" TEXT,
  "secrets" TEXT,
  "secret_hints" TEXT NOT NULL DEFAULT '{}',
  "retention_messaging" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "apps_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "audiences" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "rules" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "audiences_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "audit_logs" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "action_type" TEXT NOT NULL,
  "target_type" TEXT NOT NULL,
  "target_identifier" TEXT NOT NULL,
  "actor_type" TEXT NOT NULL,
  "actor_identifier" TEXT NOT NULL,
  "additional_data" TEXT NOT NULL DEFAULT '{}',
  "occurred_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "audit_logs_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "auth_providers" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "issuer" TEXT NOT NULL,
  "audiences" TEXT NOT NULL,
  "jwks_url" TEXT,
  "firebase_project_id" TEXT,
  "app_user_id_claim" TEXT NOT NULL DEFAULT 'sub',
  "app_user_id_prefix" TEXT NOT NULL DEFAULT '',
  "enabled" INTEGER NOT NULL DEFAULT 1,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "auth_providers_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "benchmark_project_values" (
  "project_id" TEXT NOT NULL,
  "platform" TEXT NOT NULL,
  "country" TEXT NOT NULL,
  "category" TEXT NOT NULL,
  "metrics" TEXT NOT NULL,
  "computed_on" TEXT NOT NULL,
  "computed_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "benchmark_project_values_project_id_platform_country_pk" PRIMARY KEY ("project_id", "platform", "country"),
  CONSTRAINT "benchmark_project_values_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "blocked_customers" (
  "project_id" TEXT NOT NULL,
  "app_user_id" TEXT NOT NULL,
  "note" TEXT,
  "blocked_by" TEXT,
  "blocked_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "blocked_customers_project_id_app_user_id_pk" PRIMARY KEY ("project_id", "app_user_id"),
  CONSTRAINT "blocked_customers_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "chart_annotations" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "start_date" TEXT NOT NULL,
  "end_date" TEXT NOT NULL,
  "title" TEXT NOT NULL,
  "description" TEXT,
  "created_by" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "chart_annotations_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "chart_rollup_state" (
  "project_id" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL,
  "generation" INTEGER,
  "version" TEXT,
  "computed_at" TEXT,
  "switched_at" TEXT,
  "rows_at" TEXT,
  "build_generation" INTEGER,
  "build_version" TEXT,
  "build_now" TEXT,
  "build_rows_at" TEXT,
  "build_from_ms" INTEGER,
  "build_runs" INTEGER NOT NULL DEFAULT 0,
  "build_ms" INTEGER NOT NULL DEFAULT 0,
  "viewed_at" TEXT,
  "lease_token" TEXT,
  "lease_until" TEXT,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "chart_rollup_state_project_id_is_sandbox_pk" PRIMARY KEY ("project_id", "is_sandbox"),
  CONSTRAINT "chart_rollup_state_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "chart_rollups" (
  "project_id" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL,
  "generation" INTEGER NOT NULL,
  "day_ms" INTEGER NOT NULL,
  "data" TEXT NOT NULL,
  CONSTRAINT "chart_rollups_project_id_is_sandbox_generation_day_ms_pk" PRIMARY KEY ("project_id", "is_sandbox", "generation", "day_ms"),
  CONSTRAINT "chart_rollups_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "chart_shares" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "token" TEXT NOT NULL,
  "token_hash" TEXT NOT NULL,
  "chart_name" TEXT NOT NULL,
  "view" TEXT NOT NULL DEFAULT '{}',
  "snapshot" TEXT NOT NULL,
  "image" TEXT,
  "created_by" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "revoked_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "chart_shares_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "customer_counts" (
  "key" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "spec" TEXT NOT NULL,
  "result" TEXT,
  "counted_at" TEXT,
  "state" TEXT NOT NULL DEFAULT 'pending',
  "as_of" TEXT,
  "cursor" TEXT,
  "partial" TEXT,
  "lease_until" TEXT,
  "requested_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "read_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("key"),
  CONSTRAINT "customer_counts_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "customers" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "original_app_user_id" TEXT NOT NULL,
  "first_seen" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "last_seen" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "last_seen_app_version" TEXT,
  "last_seen_platform" TEXT,
  "last_seen_country" TEXT,
  "original_application_version" TEXT,
  "original_purchase_date" TEXT,
  "offering_override_id" TEXT,
  "last_seen_sdk_version" TEXT,
  "last_seen_sdk_flavor" TEXT,
  "last_seen_platform_version" TEXT,
  "last_seen_app_build" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "customers_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "ad_reward_verifications" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT,
  "customer_id" TEXT,
  "app_user_id" TEXT NOT NULL,
  "client_transaction_id" TEXT NOT NULL,
  "network" TEXT NOT NULL,
  "network_transaction_id" TEXT NOT NULL,
  "ad_unit_id" TEXT,
  "impression_id" TEXT,
  "reward_item" TEXT,
  "reward_amount" INTEGER,
  "status" TEXT NOT NULL,
  "failure_reason" TEXT,
  "rule_id" TEXT,
  "rewards" TEXT NOT NULL DEFAULT '[]',
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "occurred_at" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ad_reward_verifications_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "ad_reward_verifications_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "customer_activity" (
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "day" TEXT NOT NULL,
  CONSTRAINT "customer_activity_customer_id_day_pk" PRIMARY KEY ("customer_id", "day"),
  CONSTRAINT "customer_activity_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "customer_activity_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "customer_aliases" (
  "project_id" TEXT NOT NULL,
  "app_user_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "customer_aliases_project_id_app_user_id_pk" PRIMARY KEY ("project_id", "app_user_id"),
  CONSTRAINT "customer_aliases_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "customer_aliases_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "customer_attributes" (
  "customer_id" TEXT NOT NULL,
  "key" TEXT NOT NULL,
  "value" TEXT,
  "updated_at_ms" INTEGER NOT NULL,
  CONSTRAINT "customer_attributes_customer_id_key_pk" PRIMARY KEY ("customer_id", "key"),
  CONSTRAINT "customer_attributes_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "customer_attribution" (
  "customer_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "media_source" TEXT,
  "campaign" TEXT,
  "campaign_id" TEXT,
  "ad_group" TEXT,
  "ad_group_id" TEXT,
  "ad" TEXT,
  "ad_id" TEXT,
  "keyword" TEXT,
  "keyword_id" TEXT,
  "creative" TEXT,
  "claim_type" TEXT,
  "conversion_type" TEXT,
  "attribution_country" TEXT,
  "partner_ids" TEXT NOT NULL DEFAULT '{}',
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("customer_id"),
  CONSTRAINT "customer_attribution_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE,
  CONSTRAINT "customer_attribution_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "discounts" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "identifier" TEXT NOT NULL,
  "customer_facing_name" TEXT NOT NULL,
  "type" TEXT NOT NULL,
  "percentage" INTEGER,
  "fixed_amounts" TEXT,
  "duration_mode" TEXT NOT NULL,
  "time_window" TEXT,
  "eligibility" TEXT NOT NULL DEFAULT 'everyone',
  "product_identifiers" TEXT,
  "max_redemptions" INTEGER,
  "expires_at" TEXT,
  "disabled_at" TEXT,
  "times_redeemed" INTEGER NOT NULL DEFAULT 0,
  "stripe" TEXT NOT NULL DEFAULT '{}',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "discounts_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "discount_codes" (
  "project_id" TEXT NOT NULL,
  "code_key" TEXT NOT NULL,
  "code" TEXT NOT NULL,
  "discount_id" TEXT NOT NULL,
  "times_redeemed" INTEGER NOT NULL DEFAULT 0,
  "stripe" TEXT NOT NULL DEFAULT '{}',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "discount_codes_project_id_code_key_pk" PRIMARY KEY ("project_id", "code_key"),
  CONSTRAINT "discount_codes_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "discount_codes_discount_id_discounts_id_fk" FOREIGN KEY ("discount_id") REFERENCES "discounts" ("id") ON DELETE CASCADE
);

CREATE TABLE "email_suppressions" (
  "project_id" TEXT NOT NULL,
  "email" TEXT NOT NULL,
  "reason" TEXT NOT NULL DEFAULT 'unsubscribed',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "email_suppressions_project_id_email_pk" PRIMARY KEY ("project_id", "email"),
  CONSTRAINT "email_suppressions_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "entitlements" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "lookup_key" TEXT NOT NULL,
  "display_name" TEXT NOT NULL,
  "state" TEXT NOT NULL DEFAULT 'active',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "entitlements_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "events" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT,
  "type" TEXT NOT NULL,
  "environment" TEXT NOT NULL,
  "app_id" TEXT,
  "payload" TEXT NOT NULL,
  "event_timestamp_ms" INTEGER NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "events_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "events_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "export_jobs" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "enabled" INTEGER NOT NULL DEFAULT 1,
  "destination" TEXT NOT NULL,
  "destination_config" TEXT NOT NULL DEFAULT '{}',
  "secrets" TEXT,
  "secret_hints" TEXT NOT NULL DEFAULT '{}',
  "format" TEXT NOT NULL DEFAULT 'csv',
  "compression" TEXT NOT NULL DEFAULT 'gzip',
  "schedule" TEXT NOT NULL DEFAULT 'daily',
  "hour_utc" INTEGER NOT NULL DEFAULT 3,
  "weekday" INTEGER,
  "mode" TEXT NOT NULL DEFAULT 'incremental',
  "tables" TEXT NOT NULL,
  "environment" TEXT NOT NULL DEFAULT 'both',
  "cursor" TEXT NOT NULL DEFAULT '{}',
  "next_run_at" TEXT,
  "last_run_at" TEXT,
  "consecutive_failures" INTEGER NOT NULL DEFAULT 0,
  "last_error" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT,
  "interval_hours" INTEGER,
  "columns" TEXT NOT NULL DEFAULT '{}',
  "split_files" INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY ("id"),
  CONSTRAINT "export_jobs_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "export_runs" (
  "id" TEXT NOT NULL,
  "job_id" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'queued',
  "trigger" TEXT NOT NULL,
  "mode" TEXT NOT NULL,
  "window_start" TEXT,
  "window_end" TEXT NOT NULL,
  "attempts" INTEGER NOT NULL DEFAULT 0,
  "next_attempt_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "files" TEXT NOT NULL DEFAULT '[]',
  "progress" TEXT,
  "rows" INTEGER NOT NULL DEFAULT 0,
  "bytes" INTEGER NOT NULL DEFAULT 0,
  "error" TEXT,
  "started_at" TEXT,
  "finished_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "notified_at" TEXT,
  "files_deleted_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "export_runs_job_id_export_jobs_id_fk" FOREIGN KEY ("job_id") REFERENCES "export_jobs" ("id") ON DELETE CASCADE
);

CREATE TABLE "funnels" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT,
  "name" TEXT NOT NULL,
  "slug" TEXT NOT NULL,
  "draft" TEXT NOT NULL,
  "published" TEXT,
  "published_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "funnels_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "funnels_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE SET NULL
);

CREATE TABLE "funnel_events" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "funnel_id" TEXT NOT NULL,
  "session_id" TEXT NOT NULL,
  "type" TEXT NOT NULL,
  "step_id" TEXT,
  "step_index" INTEGER,
  "app_user_id" TEXT,
  "properties" TEXT NOT NULL DEFAULT '{}',
  "revenue_usd" REAL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "funnel_events_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "funnel_events_funnel_id_funnels_id_fk" FOREIGN KEY ("funnel_id") REFERENCES "funnels" ("id") ON DELETE CASCADE
);

CREATE TABLE "identity_links" (
  "project_id" TEXT NOT NULL,
  "provider_id" TEXT NOT NULL,
  "subject" TEXT NOT NULL,
  "app_user_id" TEXT NOT NULL,
  "logins" INTEGER NOT NULL DEFAULT 1,
  "last_login_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "identity_links_provider_id_subject_pk" PRIMARY KEY ("provider_id", "subject"),
  CONSTRAINT "identity_links_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "identity_links_provider_id_auth_providers_id_fk" FOREIGN KEY ("provider_id") REFERENCES "auth_providers" ("id") ON DELETE CASCADE
);

CREATE TABLE "identity_sessions" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "app_user_id" TEXT NOT NULL,
  "provider_id" TEXT,
  "subject" TEXT,
  "method" TEXT NOT NULL,
  "refresh_hash" TEXT NOT NULL,
  "previous_refresh_hash" TEXT,
  "expires_at" TEXT NOT NULL,
  "revoked_at" TEXT,
  "last_used_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "identity_sessions_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "identity_sessions_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE,
  CONSTRAINT "identity_sessions_provider_id_auth_providers_id_fk" FOREIGN KEY ("provider_id") REFERENCES "auth_providers" ("id") ON DELETE CASCADE
);

CREATE TABLE "integrations" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "enabled" INTEGER NOT NULL DEFAULT 1,
  "environment" TEXT NOT NULL DEFAULT 'production',
  "app_id" TEXT,
  "event_types" TEXT,
  "settings" TEXT NOT NULL DEFAULT '{}',
  "secrets" TEXT,
  "secret_hints" TEXT NOT NULL DEFAULT '{}',
  "event_names" TEXT NOT NULL DEFAULT '{}',
  "consecutive_failures" INTEGER NOT NULL DEFAULT 0,
  "last_error" TEXT,
  "last_delivered_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT,
  "failed_deliveries_in_row" INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY ("id"),
  CONSTRAINT "integrations_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "integration_deliveries" (
  "id" TEXT NOT NULL,
  "integration_id" TEXT NOT NULL,
  "event_id" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'pending',
  "attempts" INTEGER NOT NULL DEFAULT 0,
  "next_attempt_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "sent_as" TEXT,
  "request" TEXT,
  "request_body" TEXT,
  "response_status" INTEGER,
  "response_ms" INTEGER,
  "response_body" TEXT,
  "last_error" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "attempt_log" TEXT NOT NULL DEFAULT '[]',
  PRIMARY KEY ("id"),
  CONSTRAINT "integration_deliveries_integration_id_integrations_id_fk" FOREIGN KEY ("integration_id") REFERENCES "integrations" ("id") ON DELETE CASCADE,
  CONSTRAINT "integration_deliveries_event_id_events_id_fk" FOREIGN KEY ("event_id") REFERENCES "events" ("id") ON DELETE CASCADE
);

CREATE TABLE "invites" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "email" TEXT NOT NULL,
  "role" TEXT NOT NULL,
  "token_hash" TEXT NOT NULL,
  "invited_by" TEXT,
  "expires_at" TEXT NOT NULL,
  "last_sent_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "accepted_at" TEXT,
  "accepted_by" TEXT,
  "revoked_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "invites_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "invites_invited_by_users_id_fk" FOREIGN KEY ("invited_by") REFERENCES "users" ("id") ON DELETE SET NULL,
  CONSTRAINT "invites_accepted_by_users_id_fk" FOREIGN KEY ("accepted_by") REFERENCES "users" ("id") ON DELETE SET NULL
);

CREATE TABLE "media_assets" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "object_name" TEXT NOT NULL,
  "original_name" TEXT NOT NULL,
  "content_type" TEXT NOT NULL,
  "size" INTEGER NOT NULL,
  "width" INTEGER,
  "height" INTEGER,
  "alt_text" TEXT,
  "meta" TEXT NOT NULL DEFAULT '{}',
  "data_base64" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "media_assets_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "memberships" (
  "user_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "role" TEXT NOT NULL DEFAULT 'admin',
  CONSTRAINT "memberships_user_id_project_id_pk" PRIMARY KEY ("user_id", "project_id"),
  CONSTRAINT "memberships_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE,
  CONSTRAINT "memberships_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "non_subscriptions" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "app_id" TEXT,
  "store" TEXT NOT NULL,
  "product_identifier" TEXT NOT NULL,
  "store_transaction_id" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "is_consumable" INTEGER NOT NULL DEFAULT 0,
  "purchase_date" TEXT NOT NULL,
  "refunded_at" TEXT,
  "price_amount" REAL,
  "price_currency" TEXT,
  "price_usd" REAL,
  "country_code" TEXT,
  "presented_offering_id" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "non_subscriptions_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "non_subscriptions_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE,
  CONSTRAINT "non_subscriptions_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE SET NULL
);

CREATE TABLE "notification_prefs" (
  "user_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "weekly_summary" INTEGER NOT NULL DEFAULT 0,
  "experiment_results" INTEGER NOT NULL DEFAULT 0,
  "anomaly_alerts" INTEGER NOT NULL DEFAULT 0,
  "anomaly_sensitivity" TEXT NOT NULL DEFAULT 'medium',
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "notification_prefs_user_id_project_id_pk" PRIMARY KEY ("user_id", "project_id"),
  CONSTRAINT "notification_prefs_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE,
  CONSTRAINT "notification_prefs_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "notification_sends" (
  "user_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "key" TEXT NOT NULL,
  "token_hash" TEXT,
  "sent_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "notification_sends_user_id_project_id_kind_key_pk" PRIMARY KEY ("user_id", "project_id", "kind", "key"),
  CONSTRAINT "notification_sends_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE,
  CONSTRAINT "notification_sends_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "oauth_codes" (
  "hash" TEXT NOT NULL,
  "client_id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "redirect_uri" TEXT NOT NULL,
  "code_challenge" TEXT NOT NULL,
  "scope" TEXT NOT NULL,
  "permissions" TEXT NOT NULL,
  "resource" TEXT,
  "expires_at" TEXT NOT NULL,
  PRIMARY KEY ("hash"),
  CONSTRAINT "oauth_codes_client_id_oauth_clients_id_fk" FOREIGN KEY ("client_id") REFERENCES "oauth_clients" ("id") ON DELETE CASCADE,
  CONSTRAINT "oauth_codes_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE,
  CONSTRAINT "oauth_codes_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "offerings" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "lookup_key" TEXT NOT NULL,
  "display_name" TEXT NOT NULL,
  "is_current" INTEGER NOT NULL DEFAULT 0,
  "metadata" TEXT,
  "state" TEXT NOT NULL DEFAULT 'active',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "offerings_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "experiments" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'draft',
  "audience_id" TEXT,
  "enrollment_percent" INTEGER NOT NULL DEFAULT 100,
  "offering_a" TEXT,
  "offering_b" TEXT,
  "started_at" TEXT,
  "stopped_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "type" TEXT NOT NULL DEFAULT 'other',
  "primary_metric" TEXT NOT NULL DEFAULT 'initial_conversion_rate',
  "secondary_metrics" TEXT NOT NULL DEFAULT '[]',
  "notes" TEXT NOT NULL DEFAULT '',
  "enrollment" TEXT NOT NULL DEFAULT 'new_and_existing',
  "track_paywall_views" INTEGER NOT NULL DEFAULT 0,
  "audience_rules" TEXT,
  "variants" TEXT NOT NULL DEFAULT '[]',
  "priority" INTEGER NOT NULL DEFAULT 0,
  "paused_at" TEXT,
  "updated_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "experiments_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "experiments_audience_id_audiences_id_fk" FOREIGN KEY ("audience_id") REFERENCES "audiences" ("id") ON DELETE RESTRICT,
  CONSTRAINT "experiments_offering_a_offerings_id_fk" FOREIGN KEY ("offering_a") REFERENCES "offerings" ("id") ON DELETE SET NULL,
  CONSTRAINT "experiments_offering_b_offerings_id_fk" FOREIGN KEY ("offering_b") REFERENCES "offerings" ("id") ON DELETE SET NULL
);

CREATE TABLE "experiment_enrollments" (
  "experiment_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "variant" TEXT NOT NULL,
  "enrolled_at" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  CONSTRAINT "experiment_enrollments_experiment_id_customer_id_pk" PRIMARY KEY ("experiment_id", "customer_id"),
  CONSTRAINT "experiment_enrollments_experiment_id_experiments_id_fk" FOREIGN KEY ("experiment_id") REFERENCES "experiments" ("id") ON DELETE CASCADE,
  CONSTRAINT "experiment_enrollments_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "packages" (
  "id" TEXT NOT NULL,
  "offering_id" TEXT NOT NULL,
  "lookup_key" TEXT NOT NULL,
  "display_name" TEXT NOT NULL,
  "position" INTEGER NOT NULL DEFAULT 0,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "packages_offering_id_offerings_id_fk" FOREIGN KEY ("offering_id") REFERENCES "offerings" ("id") ON DELETE CASCADE
);

CREATE TABLE "paywalls" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT,
  "offering_id" TEXT,
  "automatically_scale_font_size" INTEGER NOT NULL DEFAULT 1,
  "revision" INTEGER NOT NULL DEFAULT 1,
  "draft" TEXT,
  "published" TEXT,
  "published_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "template" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "paywalls_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "paywalls_offering_id_offerings_id_fk" FOREIGN KEY ("offering_id") REFERENCES "offerings" ("id") ON DELETE SET NULL
);

CREATE TABLE "paywall_versions" (
  "id" TEXT NOT NULL,
  "paywall_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "revision" INTEGER NOT NULL,
  "content" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "paywall_versions_paywall_id_paywalls_id_fk" FOREIGN KEY ("paywall_id") REFERENCES "paywalls" ("id") ON DELETE CASCADE
);

CREATE TABLE "product_edits" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "store" TEXT NOT NULL,
  "status" TEXT NOT NULL,
  "file_name" TEXT NOT NULL,
  "csv" TEXT NOT NULL,
  "errors" TEXT NOT NULL DEFAULT '[]',
  "warnings" TEXT NOT NULL DEFAULT '[]',
  "summary" TEXT NOT NULL DEFAULT '{}',
  "options" TEXT NOT NULL DEFAULT '{}',
  "created" TEXT NOT NULL DEFAULT '{}',
  "created_by" TEXT,
  "locked_until" TEXT,
  "committed_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "product_edits_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "product_edits_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE
);

CREATE TABLE "product_edit_rows" (
  "edit_id" TEXT NOT NULL,
  "idx" INTEGER NOT NULL,
  "kind" TEXT NOT NULL,
  "line" INTEGER,
  "store_identifier" TEXT NOT NULL,
  "territory" TEXT NOT NULL,
  "currency" TEXT NOT NULL,
  "old_micros" INTEGER,
  "new_micros" INTEGER NOT NULL,
  "product" TEXT,
  "status" TEXT NOT NULL DEFAULT 'pending',
  "error" TEXT,
  "attempts" INTEGER NOT NULL DEFAULT 0,
  "updated_at" TEXT,
  CONSTRAINT "product_edit_rows_edit_id_idx_pk" PRIMARY KEY ("edit_id", "idx"),
  CONSTRAINT "product_edit_rows_edit_id_product_edits_id_fk" FOREIGN KEY ("edit_id") REFERENCES "product_edits" ("id") ON DELETE CASCADE
);

CREATE TABLE "products" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "store_identifier" TEXT NOT NULL,
  "type" TEXT NOT NULL DEFAULT 'subscription',
  "display_name" TEXT,
  "duration" TEXT,
  "state" TEXT NOT NULL DEFAULT 'active',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "test_store_price_micros" INTEGER,
  "test_store_price_currency" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "products_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "products_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE
);

CREATE TABLE "entitlement_products" (
  "entitlement_id" TEXT NOT NULL,
  "product_id" TEXT NOT NULL,
  CONSTRAINT "entitlement_products_entitlement_id_product_id_pk" PRIMARY KEY ("entitlement_id", "product_id"),
  CONSTRAINT "entitlement_products_entitlement_id_entitlements_id_fk" FOREIGN KEY ("entitlement_id") REFERENCES "entitlements" ("id") ON DELETE CASCADE,
  CONSTRAINT "entitlement_products_product_id_products_id_fk" FOREIGN KEY ("product_id") REFERENCES "products" ("id") ON DELETE CASCADE
);

CREATE TABLE "package_products" (
  "package_id" TEXT NOT NULL,
  "product_id" TEXT NOT NULL,
  "eligibility_criteria" TEXT NOT NULL DEFAULT 'all',
  CONSTRAINT "package_products_package_id_product_id_pk" PRIMARY KEY ("package_id", "product_id"),
  CONSTRAINT "package_products_package_id_packages_id_fk" FOREIGN KEY ("package_id") REFERENCES "packages" ("id") ON DELETE CASCADE,
  CONSTRAINT "package_products_product_id_products_id_fk" FOREIGN KEY ("product_id") REFERENCES "products" ("id") ON DELETE CASCADE
);

CREATE TABLE "product_prices" (
  "id" TEXT NOT NULL,
  "product_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "currency" TEXT NOT NULL,
  "amount_micros" INTEGER NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "product_prices_product_id_products_id_fk" FOREIGN KEY ("product_id") REFERENCES "products" ("id") ON DELETE CASCADE,
  CONSTRAINT "product_prices_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "project_exports" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'queued',
  "purpose" TEXT NOT NULL DEFAULT 'download',
  "include_secrets" INTEGER NOT NULL DEFAULT 0,
  "secret_key" TEXT,
  "secret_salt" TEXT,
  "storage" TEXT NOT NULL,
  "tables" TEXT NOT NULL DEFAULT '[]',
  "progress" TEXT,
  "manifest" TEXT,
  "rows" INTEGER NOT NULL DEFAULT 0,
  "bytes" INTEGER NOT NULL DEFAULT 0,
  "attempts" INTEGER NOT NULL DEFAULT 0,
  "next_attempt_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "error" TEXT,
  "requested_by" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "started_at" TEXT,
  "finished_at" TEXT,
  "expires_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "project_exports_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "project_moves" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "target_url" TEXT NOT NULL,
  "secrets" TEXT NOT NULL,
  "status" TEXT NOT NULL,
  "state" TEXT NOT NULL DEFAULT '{}',
  "error" TEXT,
  "lease_until" TEXT,
  "requested_by" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "project_moves_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "purchase_links" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "offering_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "slug" TEXT NOT NULL,
  "discount_id" TEXT,
  "expires_at" TEXT,
  "disabled_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "purchase_links_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "purchase_links_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE,
  CONSTRAINT "purchase_links_offering_id_offerings_id_fk" FOREIGN KEY ("offering_id") REFERENCES "offerings" ("id") ON DELETE CASCADE
);

CREATE TABLE "refund_policies" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "template" TEXT NOT NULL DEFAULT 'custom',
  "rules" TEXT NOT NULL,
  "preference" TEXT NOT NULL,
  "position" INTEGER NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "refund_policies_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "refund_requests" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT,
  "customer_id" TEXT,
  "app_user_id" TEXT,
  "store" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "transaction_id" TEXT NOT NULL,
  "original_transaction_id" TEXT,
  "product_id" TEXT,
  "amount_usd" REAL,
  "reason" TEXT,
  "requested_at" TEXT NOT NULL,
  "deadline_at" TEXT,
  "policy_id" TEXT,
  "policy_name" TEXT,
  "preference" TEXT,
  "consumption_status" TEXT NOT NULL,
  "consumption" TEXT,
  "attempts" INTEGER NOT NULL DEFAULT 0,
  "next_attempt_at" TEXT,
  "last_error" TEXT,
  "sent_at" TEXT,
  "outcome" TEXT NOT NULL DEFAULT 'pending',
  "outcome_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "refund_requests_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "refund_requests_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE SET NULL
);

CREATE TABLE "retention_offers" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "trigger" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "title" TEXT NOT NULL,
  "subtitle" TEXT NOT NULL DEFAULT '',
  "store" TEXT NOT NULL,
  "product_mapping" TEXT NOT NULL DEFAULT '{}',
  "active" INTEGER NOT NULL DEFAULT 1,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "retention_offers_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "saved_charts" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "chart_name" TEXT NOT NULL,
  "view" TEXT NOT NULL DEFAULT '{}',
  "created_by" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "saved_charts_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "sdk_events" (
  "project_id" TEXT NOT NULL,
  "id" TEXT NOT NULL,
  "app_id" TEXT,
  "customer_id" TEXT,
  "app_user_id" TEXT,
  "type" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "occurred_at" TEXT NOT NULL,
  "payload" TEXT NOT NULL,
  "received_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "sdk_events_project_id_id_pk" PRIMARY KEY ("project_id", "id"),
  CONSTRAINT "sdk_events_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "sdk_events_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "sdk_versions" (
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL DEFAULT '',
  "platform" TEXT NOT NULL,
  "platform_flavor" TEXT NOT NULL DEFAULT 'native',
  "platform_flavor_version" TEXT NOT NULL DEFAULT '',
  "sdk_version" TEXT NOT NULL,
  "last_platform_version" TEXT,
  "last_app_version" TEXT,
  "last_app_build" TEXT,
  "last_bundle_id" TEXT,
  "last_app_user_id" TEXT,
  "first_seen_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "last_seen_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "sdk_versions_pk" PRIMARY KEY ("project_id", "app_id", "platform", "platform_flavor", "platform_flavor_version", "sdk_version"),
  CONSTRAINT "sdk_versions_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "sessions" (
  "id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "expires_at" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "last_seen_at" TEXT,
  "user_agent" TEXT,
  "ip" TEXT,
  "method" TEXT NOT NULL DEFAULT 'password',
  PRIMARY KEY ("id"),
  CONSTRAINT "sessions_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "store_listing_syncs" (
  "app_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "status" TEXT NOT NULL,
  "error" TEXT,
  "item_count" INTEGER NOT NULL DEFAULT 0,
  "refreshed_at" TEXT NOT NULL,
  PRIMARY KEY ("app_id"),
  CONSTRAINT "store_listing_syncs_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE,
  CONSTRAINT "store_listing_syncs_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "store_listings" (
  "app_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "store_identifier" TEXT NOT NULL,
  "type" TEXT NOT NULL,
  "display_name" TEXT,
  "duration" TEXT,
  "store_state" TEXT,
  "group_id" TEXT,
  "group_name" TEXT,
  "store_ref" TEXT,
  "base_territory" TEXT,
  "base_currency" TEXT,
  "base_price_micros" INTEGER,
  "prices" TEXT NOT NULL DEFAULT '[]',
  "editable" INTEGER NOT NULL DEFAULT 1,
  "note" TEXT,
  "refreshed_at" TEXT NOT NULL,
  CONSTRAINT "store_listings_app_id_store_identifier_pk" PRIMARY KEY ("app_id", "store_identifier"),
  CONSTRAINT "store_listings_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE,
  CONSTRAINT "store_listings_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "store_notifications" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "store" TEXT NOT NULL,
  "type" TEXT,
  "subtype" TEXT,
  "environment" TEXT,
  "body" TEXT NOT NULL,
  "processed_at" TEXT,
  "error" TEXT,
  "forward_status" INTEGER,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "rejected" INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY ("id"),
  CONSTRAINT "store_notifications_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "stripe_connections" (
  "app_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'not_connected',
  "method" TEXT,
  "mode" TEXT NOT NULL DEFAULT 'live',
  "account_hash" TEXT,
  "pending_state_hash" TEXT,
  "pending_nonce_hash" TEXT,
  "pending_until" TEXT,
  "pending_mode" TEXT,
  "redirect_uri" TEXT,
  "charges_enabled" INTEGER,
  "details_submitted" INTEGER,
  "connected_at" TEXT,
  "connected_by" TEXT,
  "disconnected_at" TEXT,
  "disconnect_reason" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("app_id"),
  CONSTRAINT "stripe_connections_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE,
  CONSTRAINT "stripe_connections_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "subscriber_tokens" (
  "hash" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "app_user_id" TEXT NOT NULL,
  "expires_at" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "session_id" TEXT,
  PRIMARY KEY ("hash"),
  CONSTRAINT "subscriber_tokens_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "subscriber_tokens_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE,
  CONSTRAINT "subscriber_tokens_session_id_identity_sessions_id_fk" FOREIGN KEY ("session_id") REFERENCES "identity_sessions" ("id") ON DELETE CASCADE
);

CREATE TABLE "subscriptions" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "app_id" TEXT,
  "store" TEXT NOT NULL,
  "store_key" TEXT NOT NULL,
  "product_identifier" TEXT NOT NULL,
  "product_plan_identifier" TEXT,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "purchase_date" TEXT NOT NULL,
  "original_purchase_date" TEXT NOT NULL,
  "expires_date" TEXT,
  "period_type" TEXT NOT NULL DEFAULT 'normal',
  "ownership_type" TEXT NOT NULL DEFAULT 'PURCHASED',
  "unsubscribe_detected_at" TEXT,
  "billing_issues_detected_at" TEXT,
  "grace_period_expires_date" TEXT,
  "refunded_at" TEXT,
  "auto_resume_date" TEXT,
  "store_transaction_id" TEXT,
  "original_transaction_id" TEXT,
  "price_amount" REAL,
  "price_currency" TEXT,
  "price_usd" REAL,
  "country_code" TEXT,
  "auto_renew_product_id" TEXT,
  "entitlement_identifier" TEXT,
  "expired_event_at" TEXT,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "cancel_reason" TEXT,
  "price_increase_status" TEXT,
  "presented_offering_id" TEXT,
  "cancel_survey_reason" TEXT,
  "offer_type" TEXT,
  "offer_id" TEXT,
  "eligible_win_back_offer_ids" TEXT,
  "win_back_offers_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "subscriptions_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "subscriptions_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE,
  CONSTRAINT "subscriptions_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE SET NULL
);

CREATE TABLE "recovery_cases" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "subscription_id" TEXT,
  "app_id" TEXT,
  "store" TEXT NOT NULL,
  "store_key" TEXT NOT NULL,
  "product_id" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "status" TEXT NOT NULL DEFAULT 'open',
  "detected_at" TEXT NOT NULL,
  "grace_expires_at" TEXT,
  "at_risk_usd" REAL,
  "email" TEXT,
  "steps_sent" INTEGER NOT NULL DEFAULT 0,
  "next_step_at" TEXT,
  "first_sent_at" TEXT,
  "last_sent_at" TEXT,
  "skip_reason" TEXT,
  "token" TEXT NOT NULL,
  "center_token" TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)) || hex(randomblob(16)))),
  "clicked_at" TEXT,
  "unsubscribed_at" TEXT,
  "resolved_at" TEXT,
  "recovered_transaction_id" TEXT,
  "recovered_usd" REAL,
  "attributed" INTEGER NOT NULL DEFAULT 0,
  "lost_reason" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "recovery_cases_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "recovery_cases_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE,
  CONSTRAINT "recovery_cases_subscription_id_subscriptions_id_fk" FOREIGN KEY ("subscription_id") REFERENCES "subscriptions" ("id") ON DELETE SET NULL
);

CREATE TABLE "recovery_messages" (
  "id" TEXT NOT NULL,
  "case_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "step" INTEGER NOT NULL,
  "channel" TEXT NOT NULL DEFAULT 'email',
  "email" TEXT,
  "sent_at" TEXT NOT NULL,
  "error" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "recovery_messages_case_id_recovery_cases_id_fk" FOREIGN KEY ("case_id") REFERENCES "recovery_cases" ("id") ON DELETE CASCADE,
  CONSTRAINT "recovery_messages_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "recovery_portal_links" (
  "id" TEXT NOT NULL,
  "case_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "token_hash" TEXT NOT NULL,
  "email" TEXT NOT NULL,
  "expires_at" TEXT NOT NULL,
  "used_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "recovery_portal_links_case_id_recovery_cases_id_fk" FOREIGN KEY ("case_id") REFERENCES "recovery_cases" ("id") ON DELETE CASCADE,
  CONSTRAINT "recovery_portal_links_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "support_tickets" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT,
  "customer_id" TEXT,
  "app_user_id" TEXT NOT NULL,
  "customer_email" TEXT NOT NULL,
  "description" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'open',
  "emailed_to" TEXT,
  "emailed" INTEGER NOT NULL DEFAULT 0,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "closed_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "support_tickets_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "support_tickets_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE SET NULL
);

CREATE TABLE "targeting_rules" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "audience_id" TEXT,
  "offering_id" TEXT NOT NULL,
  "placements" TEXT NOT NULL DEFAULT '{}',
  "position" INTEGER NOT NULL,
  "state" TEXT NOT NULL DEFAULT 'inactive',
  "starts_at" TEXT,
  "ends_at" TEXT,
  "revision" INTEGER NOT NULL DEFAULT 1,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "targeting_rules_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "targeting_rules_audience_id_audiences_id_fk" FOREIGN KEY ("audience_id") REFERENCES "audiences" ("id") ON DELETE RESTRICT,
  CONSTRAINT "targeting_rules_offering_id_offerings_id_fk" FOREIGN KEY ("offering_id") REFERENCES "offerings" ("id") ON DELETE CASCADE
);

CREATE TABLE "transactions" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "app_id" TEXT,
  "store" TEXT NOT NULL,
  "store_transaction_id" TEXT NOT NULL,
  "product_identifier" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "purchased_at" TEXT NOT NULL,
  "expires_at" TEXT,
  "revenue_usd" REAL NOT NULL DEFAULT 0,
  "price_amount" REAL,
  "price_currency" TEXT,
  "country_code" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "offer_type" TEXT,
  "offer_id" TEXT,
  "tax_amount" REAL,
  "tax_source" TEXT,
  "source" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "transactions_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "transactions_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "two_factor_recovery_codes" (
  "user_id" TEXT NOT NULL,
  "hash" TEXT NOT NULL,
  "used_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "two_factor_recovery_codes_user_id_hash_pk" PRIMARY KEY ("user_id", "hash"),
  CONSTRAINT "two_factor_recovery_codes_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "verified_pages" (
  "project_id" TEXT NOT NULL,
  "slug" TEXT NOT NULL,
  "display_name" TEXT NOT NULL,
  "chart_type" TEXT NOT NULL DEFAULT 'number_sparkline',
  "metrics" TEXT NOT NULL,
  "show_icon" INTEGER NOT NULL DEFAULT 0,
  "icon_asset_id" TEXT,
  "show_store_links" INTEGER NOT NULL DEFAULT 0,
  "app_store_url" TEXT,
  "play_store_url" TEXT,
  "status" TEXT NOT NULL DEFAULT 'never_published',
  "published_at" TEXT,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "custom_domain" TEXT,
  "domain_token" TEXT,
  "domain_status" TEXT NOT NULL DEFAULT 'none',
  "domain_verified_at" TEXT,
  "domain_checked_at" TEXT,
  "domain_error" TEXT,
  "domain_hostname_id" TEXT,
  "domain_ssl_status" TEXT,
  PRIMARY KEY ("project_id"),
  CONSTRAINT "verified_pages_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "virtual_currencies" (
  "project_id" TEXT NOT NULL,
  "code" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "description" TEXT,
  "state" TEXT NOT NULL DEFAULT 'active',
  "product_grants" TEXT NOT NULL DEFAULT '[]',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "virtual_currencies_project_id_code_pk" PRIMARY KEY ("project_id", "code"),
  CONSTRAINT "virtual_currencies_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "virtual_currency_balances" (
  "customer_id" TEXT NOT NULL,
  "code" TEXT NOT NULL,
  "balance" INTEGER NOT NULL DEFAULT 0,
  CONSTRAINT "virtual_currency_balances_customer_id_code_pk" PRIMARY KEY ("customer_id", "code"),
  CONSTRAINT "virtual_currency_balances_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "virtual_currency_transactions" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "code" TEXT NOT NULL,
  "amount" INTEGER NOT NULL,
  "source" TEXT NOT NULL,
  "source_key" TEXT,
  "reference" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "virtual_currency_transactions_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "virtual_currency_transactions_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE
);

CREATE TABLE "web_checkouts" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "source_type" TEXT NOT NULL,
  "source_id" TEXT,
  "offering_id" TEXT,
  "package_id" TEXT,
  "product_id" TEXT,
  "app_user_id" TEXT NOT NULL,
  "anonymous" INTEGER NOT NULL DEFAULT 0,
  "email" TEXT,
  "discount_id" TEXT,
  "discount_code" TEXT,
  "funnel_session_id" TEXT,
  "stripe_session_id" TEXT,
  "status" TEXT NOT NULL DEFAULT 'created',
  "completed_at" TEXT,
  "is_sandbox" INTEGER NOT NULL DEFAULT 0,
  "amount_usd" REAL,
  "attributes" TEXT NOT NULL DEFAULT '{}',
  "redemption_seed" TEXT,
  "redemption_generation" INTEGER NOT NULL DEFAULT 0,
  "redemption_token_hash" TEXT,
  "previous_token_hashes" TEXT NOT NULL DEFAULT '[]',
  "redemption_expires_at" TEXT,
  "redemption_sent_at" TEXT,
  "redeemed_at" TEXT,
  "redeemed_customer_id" TEXT,
  "redeemed_app_user_id" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "web_checkouts_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "web_checkouts_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE
);

CREATE TABLE "web_configs" (
  "app_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "config" TEXT NOT NULL DEFAULT '{}',
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("app_id"),
  CONSTRAINT "web_configs_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE,
  CONSTRAINT "web_configs_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "web_domains" (
  "project_id" TEXT NOT NULL,
  "slug" TEXT NOT NULL,
  "custom_domain" TEXT,
  "verification_token" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'none',
  "verified_at" TEXT,
  "checked_at" TEXT,
  "error" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "domain_hostname_id" TEXT,
  "domain_ssl_status" TEXT,
  PRIMARY KEY ("project_id"),
  CONSTRAINT "web_domains_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "web_products" (
  "product_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT NOT NULL,
  "stripe_product_id" TEXT NOT NULL,
  "stripe_price_id" TEXT NOT NULL,
  "amount_minor" INTEGER NOT NULL,
  "currency" TEXT NOT NULL,
  "interval" TEXT,
  "interval_count" INTEGER,
  "trial_days" INTEGER,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("product_id"),
  CONSTRAINT "web_products_product_id_products_id_fk" FOREIGN KEY ("product_id") REFERENCES "products" ("id") ON DELETE CASCADE,
  CONSTRAINT "web_products_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "web_products_app_id_apps_id_fk" FOREIGN KEY ("app_id") REFERENCES "apps" ("id") ON DELETE CASCADE
);

CREATE TABLE "webhooks" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "url" TEXT NOT NULL,
  "authorization_header" TEXT,
  "signing_secret" TEXT NOT NULL,
  "environment" TEXT NOT NULL DEFAULT 'both',
  "app_id" TEXT,
  "event_types" TEXT,
  "enabled" INTEGER NOT NULL DEFAULT 1,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "consecutive_failures" INTEGER NOT NULL DEFAULT 0,
  "last_error" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "webhooks_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "webhook_deliveries" (
  "id" TEXT NOT NULL,
  "webhook_id" TEXT NOT NULL,
  "event_id" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'pending',
  "attempts" INTEGER NOT NULL DEFAULT 0,
  "next_attempt_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "response_status" INTEGER,
  "response_ms" INTEGER,
  "last_error" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "attempt_log" TEXT NOT NULL DEFAULT '[]',
  PRIMARY KEY ("id"),
  CONSTRAINT "webhook_deliveries_webhook_id_webhooks_id_fk" FOREIGN KEY ("webhook_id") REFERENCES "webhooks" ("id") ON DELETE CASCADE,
  CONSTRAINT "webhook_deliveries_event_id_events_id_fk" FOREIGN KEY ("event_id") REFERENCES "events" ("id") ON DELETE CASCADE
);

CREATE TABLE "winback_campaigns" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "status" TEXT NOT NULL DEFAULT 'draft',
  "audience" TEXT NOT NULL,
  "email" TEXT NOT NULL,
  "offer" TEXT NOT NULL,
  "send_hour_utc" INTEGER NOT NULL DEFAULT 16,
  "track_opens" INTEGER NOT NULL DEFAULT 0,
  "last_run_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "winback_campaigns_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "winback_sends" (
  "id" TEXT NOT NULL,
  "campaign_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT,
  "email" TEXT NOT NULL,
  "token" TEXT NOT NULL,
  "offer_url" TEXT NOT NULL,
  "sent_at" TEXT NOT NULL,
  "opened_at" TEXT,
  "clicked_at" TEXT,
  "unsubscribed_at" TEXT,
  "error" TEXT,
  PRIMARY KEY ("id"),
  CONSTRAINT "winback_sends_campaign_id_winback_campaigns_id_fk" FOREIGN KEY ("campaign_id") REFERENCES "winback_campaigns" ("id") ON DELETE CASCADE,
  CONSTRAINT "winback_sends_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "winback_sends_customer_id_customers_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE SET NULL
);

-- Indexes, after every table exists.

CREATE INDEX "billing_usage_owner" ON "billing_usage" ("owner_user_id", "month");
CREATE UNIQUE INDEX "users_email" ON "users" ("email");
CREATE UNIQUE INDEX "users_referral_code" ON "users" ("referral_code");
CREATE INDEX "users_referred_by" ON "users" ("referred_by");
CREATE INDEX "auth_tokens_user" ON "auth_tokens" ("user_id", "kind");
CREATE UNIQUE INDEX "billing_accounts_customer" ON "billing_accounts" ("stripe_customer_id");
CREATE INDEX "billing_invoices_user" ON "billing_invoices" ("user_id", "created_at");
CREATE INDEX "journey_sends_time" ON "journey_sends" ("user_id", "sent_at");
CREATE UNIQUE INDEX "journey_sends_token" ON "journey_sends" ("token_hash");
CREATE INDEX "project_imports_project" ON "project_imports" ("project_id");
CREATE UNIQUE INDEX "project_imports_token" ON "project_imports" ("token_hash");
CREATE INDEX "ad_reward_rules_project" ON "ad_reward_rules" ("project_id", "position");
CREATE INDEX "ai_conversations_owner" ON "ai_conversations" ("project_id", "user_id", "updated_at");
CREATE INDEX "ai_files_project" ON "ai_files" ("project_id", "created_at");
CREATE INDEX "ai_messages_order" ON "ai_messages" ("conversation_id", "position");
CREATE UNIQUE INDEX "ai_share_cards_kind" ON "ai_share_cards" ("project_id", "kind");
CREATE INDEX "ai_streams_conversation" ON "ai_streams" ("conversation_id", "created_at");
CREATE UNIQUE INDEX "ai_streams_one_running" ON "ai_streams" ("conversation_id") WHERE "status" = 'streaming';
CREATE INDEX "alerts_project" ON "alerts" ("project_id", "status");
CREATE UNIQUE INDEX "alerts_subject" ON "alerts" ("kind", "subject_id");
CREATE INDEX "api_keys_created_by" ON "api_keys" ("created_by_user_id");
CREATE UNIQUE INDEX "api_keys_hash" ON "api_keys" ("hash");
CREATE INDEX "apps_project" ON "apps" ("project_id");
CREATE UNIQUE INDEX "apps_public_key" ON "apps" ("public_key");
CREATE INDEX "audit_logs_project_time" ON "audit_logs" ("project_id", "occurred_at");
CREATE INDEX "auth_providers_project" ON "auth_providers" ("project_id");
CREATE INDEX "blocked_customers_time" ON "blocked_customers" ("project_id", "blocked_at");
CREATE INDEX "chart_annotations_project" ON "chart_annotations" ("project_id", "start_date");
CREATE INDEX "chart_shares_project" ON "chart_shares" ("project_id", "created_at");
CREATE UNIQUE INDEX "chart_shares_token_hash" ON "chart_shares" ("token_hash");
CREATE INDEX "customer_counts_due" ON "customer_counts" ("state", "requested_at");
CREATE INDEX "customer_counts_project" ON "customer_counts" ("project_id");
CREATE INDEX "customers_project" ON "customers" ("project_id", "last_seen", "id");
CREATE INDEX "customers_project_first_seen" ON "customers" ("project_id", "first_seen", "id");
CREATE INDEX "customers_project_id" ON "customers" ("project_id", "id");
CREATE INDEX "customers_project_sdk_seen" ON "customers" ("project_id") WHERE "last_seen_sdk_version" IS NOT NULL;
CREATE UNIQUE INDEX "ad_reward_verifications_client_tx" ON "ad_reward_verifications" ("project_id", "client_transaction_id");
CREATE UNIQUE INDEX "ad_reward_verifications_network_tx" ON "ad_reward_verifications" ("network", "network_transaction_id");
CREATE INDEX "ad_reward_verifications_project" ON "ad_reward_verifications" ("project_id", "created_at");
CREATE INDEX "customer_activity_project_day" ON "customer_activity" ("project_id", "day");
CREATE INDEX "aliases_customer" ON "customer_aliases" ("customer_id");
CREATE INDEX "customer_attribution_campaign" ON "customer_attribution" ("project_id", "campaign");
CREATE INDEX "customer_attribution_media" ON "customer_attribution" ("project_id", "media_source");
CREATE UNIQUE INDEX "discounts_identifier" ON "discounts" ("project_id", "identifier");
CREATE INDEX "discount_codes_discount" ON "discount_codes" ("discount_id");
CREATE UNIQUE INDEX "entitlements_lookup" ON "entitlements" ("project_id", "lookup_key");
CREATE INDEX "events_customer_time" ON "events" ("customer_id", "event_timestamp_ms", "id");
CREATE INDEX "events_project_created" ON "events" ("project_id", "created_at", "id");
CREATE INDEX "events_project_time" ON "events" ("project_id", "event_timestamp_ms");
CREATE INDEX "export_jobs_due" ON "export_jobs" ("enabled", "next_run_at");
CREATE INDEX "export_jobs_project" ON "export_jobs" ("project_id");
CREATE INDEX "export_runs_due" ON "export_runs" ("status", "next_attempt_at");
CREATE INDEX "export_runs_job" ON "export_runs" ("job_id", "created_at");
CREATE UNIQUE INDEX "funnels_slug" ON "funnels" ("project_id", "slug");
CREATE INDEX "funnel_events_funnel" ON "funnel_events" ("funnel_id", "created_at");
CREATE INDEX "identity_links_recent" ON "identity_links" ("project_id", "last_login_at");
CREATE INDEX "identity_links_user" ON "identity_links" ("project_id", "app_user_id");
CREATE INDEX "identity_sessions_previous_refresh" ON "identity_sessions" ("previous_refresh_hash");
CREATE UNIQUE INDEX "identity_sessions_refresh" ON "identity_sessions" ("refresh_hash");
CREATE INDEX "identity_sessions_user" ON "identity_sessions" ("project_id", "app_user_id");
CREATE INDEX "integrations_project" ON "integrations" ("project_id");
CREATE INDEX "integration_deliveries_attempt_log_age" ON "integration_deliveries" ("created_at") WHERE "attempt_log" <> '[]';
CREATE INDEX "integration_deliveries_due" ON "integration_deliveries" ("status", "next_attempt_at");
CREATE INDEX "integration_deliveries_log" ON "integration_deliveries" ("integration_id", "created_at");
CREATE UNIQUE INDEX "integration_deliveries_unique" ON "integration_deliveries" ("integration_id", "event_id");
CREATE INDEX "invites_project" ON "invites" ("project_id", "email");
CREATE UNIQUE INDEX "invites_token" ON "invites" ("token_hash");
CREATE UNIQUE INDEX "media_assets_object" ON "media_assets" ("project_id", "object_name");
CREATE INDEX "media_assets_project" ON "media_assets" ("project_id");
CREATE INDEX "non_subs_customer" ON "non_subscriptions" ("customer_id");
CREATE UNIQUE INDEX "non_subs_store_tx" ON "non_subscriptions" ("project_id", "store", "store_transaction_id");
CREATE UNIQUE INDEX "notification_sends_token" ON "notification_sends" ("token_hash");
CREATE UNIQUE INDEX "offerings_lookup" ON "offerings" ("project_id", "lookup_key");
CREATE INDEX "experiments_project" ON "experiments" ("project_id");
CREATE INDEX "experiments_project_priority" ON "experiments" ("project_id", "priority");
CREATE INDEX "experiment_enrollments_customer" ON "experiment_enrollments" ("customer_id");
CREATE UNIQUE INDEX "packages_lookup" ON "packages" ("offering_id", "lookup_key");
CREATE UNIQUE INDEX "paywalls_offering" ON "paywalls" ("offering_id");
CREATE INDEX "paywalls_project" ON "paywalls" ("project_id");
CREATE INDEX "product_edits_project" ON "product_edits" ("project_id", "created_at");
CREATE UNIQUE INDEX "products_app_store_id" ON "products" ("app_id", "store_identifier");
CREATE UNIQUE INDEX "product_prices_currency" ON "product_prices" ("product_id", "currency");
CREATE INDEX "project_exports_due" ON "project_exports" ("status", "next_attempt_at");
CREATE INDEX "project_exports_project" ON "project_exports" ("project_id", "created_at");
CREATE INDEX "project_moves_project" ON "project_moves" ("project_id", "created_at");
CREATE UNIQUE INDEX "purchase_links_slug" ON "purchase_links" ("project_id", "slug");
CREATE INDEX "refund_policies_project" ON "refund_policies" ("project_id", "position");
CREATE INDEX "refund_requests_customer" ON "refund_requests" ("customer_id");
CREATE INDEX "refund_requests_due" ON "refund_requests" ("consumption_status", "next_attempt_at");
CREATE INDEX "refund_requests_project_time" ON "refund_requests" ("project_id", "requested_at");
CREATE UNIQUE INDEX "refund_requests_tx" ON "refund_requests" ("project_id", "store", "transaction_id");
CREATE INDEX "retention_offers_project" ON "retention_offers" ("project_id");
CREATE INDEX "saved_charts_project" ON "saved_charts" ("project_id");
CREATE INDEX "sdk_events_customer" ON "sdk_events" ("customer_id");
CREATE INDEX "sdk_events_project_received" ON "sdk_events" ("project_id", "received_at");
CREATE INDEX "sdk_events_project_time" ON "sdk_events" ("project_id", "occurred_at");
CREATE INDEX "sdk_events_project_type_time" ON "sdk_events" ("project_id", "type", "occurred_at");
CREATE INDEX "sessions_user" ON "sessions" ("user_id");
CREATE INDEX "store_listing_syncs_project" ON "store_listing_syncs" ("project_id");
CREATE INDEX "store_listings_project" ON "store_listings" ("project_id");
CREATE INDEX "notifications_app_time" ON "store_notifications" ("app_id", "created_at");
CREATE INDEX "notifications_rejected_time" ON "store_notifications" ("created_at") WHERE "rejected";
CREATE INDEX "stripe_connections_account" ON "stripe_connections" ("account_hash");
CREATE INDEX "subscriber_tokens_expiry" ON "subscriber_tokens" ("expires_at");
CREATE INDEX "subscriptions_customer" ON "subscriptions" ("customer_id");
CREATE INDEX "subscriptions_project_updated" ON "subscriptions" ("project_id", "updated_at", "id");
CREATE UNIQUE INDEX "subscriptions_store_key" ON "subscriptions" ("project_id", "store", "store_key");
CREATE UNIQUE INDEX "recovery_cases_center_token" ON "recovery_cases" ("center_token");
CREATE INDEX "recovery_cases_customer" ON "recovery_cases" ("customer_id");
CREATE INDEX "recovery_cases_due" ON "recovery_cases" ("status", "next_step_at");
CREATE UNIQUE INDEX "recovery_cases_one_open" ON "recovery_cases" ("project_id", "store", "store_key") WHERE status = 'open';
CREATE INDEX "recovery_cases_project" ON "recovery_cases" ("project_id", "detected_at");
CREATE UNIQUE INDEX "recovery_cases_token" ON "recovery_cases" ("token");
CREATE INDEX "recovery_messages_case" ON "recovery_messages" ("case_id");
CREATE INDEX "recovery_messages_project" ON "recovery_messages" ("project_id", "sent_at");
CREATE INDEX "recovery_portal_links_case" ON "recovery_portal_links" ("case_id");
CREATE UNIQUE INDEX "recovery_portal_links_token" ON "recovery_portal_links" ("token_hash");
CREATE INDEX "support_tickets_customer" ON "support_tickets" ("customer_id");
CREATE INDEX "support_tickets_project" ON "support_tickets" ("project_id", "created_at");
CREATE INDEX "targeting_rules_project" ON "targeting_rules" ("project_id", "position");
CREATE INDEX "transactions_customer" ON "transactions" ("customer_id", "purchased_at");
CREATE INDEX "transactions_live_sales" ON "transactions" ("project_id", "created_at") WHERE "source" IS NULL AND NOT "is_sandbox" AND "revenue_usd" > 0 AND "kind" IN ('purchase', 'renewal', 'one_time');
CREATE INDEX "transactions_project_created" ON "transactions" ("project_id", "created_at", "id");
CREATE INDEX "transactions_sandbox" ON "transactions" ("project_id", "created_at") WHERE "is_sandbox";
CREATE UNIQUE INDEX "transactions_store_tx" ON "transactions" ("project_id", "store", "store_transaction_id", "kind");
CREATE INDEX "transactions_time" ON "transactions" ("project_id", "purchased_at");
CREATE UNIQUE INDEX "verified_pages_custom" ON "verified_pages" ("custom_domain") WHERE "domain_status" = 'verified';
CREATE UNIQUE INDEX "verified_pages_slug" ON "verified_pages" ("slug");
CREATE INDEX "vc_tx_customer" ON "virtual_currency_transactions" ("customer_id");
CREATE INDEX "vc_tx_project_created" ON "virtual_currency_transactions" ("project_id", "created_at", "id");
CREATE UNIQUE INDEX "vc_tx_source_key" ON "virtual_currency_transactions" ("project_id", "customer_id", "code", "source_key");
CREATE INDEX "web_checkouts_project" ON "web_checkouts" ("project_id", "created_at");
CREATE UNIQUE INDEX "web_checkouts_session" ON "web_checkouts" ("stripe_session_id");
CREATE UNIQUE INDEX "web_checkouts_token" ON "web_checkouts" ("redemption_token_hash");
CREATE INDEX "web_configs_project" ON "web_configs" ("project_id");
CREATE UNIQUE INDEX "web_domains_custom" ON "web_domains" ("custom_domain") WHERE "status" = 'verified';
CREATE UNIQUE INDEX "web_domains_slug" ON "web_domains" ("slug");
CREATE UNIQUE INDEX "web_products_price" ON "web_products" ("app_id", "stripe_price_id");
CREATE INDEX "web_products_project" ON "web_products" ("project_id");
CREATE INDEX "deliveries_attempt_log_age" ON "webhook_deliveries" ("created_at") WHERE "attempt_log" <> '[]';
CREATE INDEX "deliveries_due" ON "webhook_deliveries" ("status", "next_attempt_at");
CREATE UNIQUE INDEX "deliveries_unique" ON "webhook_deliveries" ("webhook_id", "event_id");
CREATE INDEX "winback_campaigns_project" ON "winback_campaigns" ("project_id");
CREATE INDEX "winback_sends_customer" ON "winback_sends" ("customer_id");
CREATE UNIQUE INDEX "winback_sends_once" ON "winback_sends" ("campaign_id", "customer_id");
CREATE INDEX "winback_sends_project" ON "winback_sends" ("project_id", "sent_at");
CREATE UNIQUE INDEX "winback_sends_token" ON "winback_sends" ("token");
