-- FullRevenue Enterprise (EE) SQLite schema (ee/LICENSE), for Cloudflare D1 and self-hosted SQLite.
--
-- GENERATED FILE — do not edit. Regenerate with: node tools/d1/schema.mjs
--
-- Part 2 of 2: apply after `0000_init.sql`. These 17 `ee_*` tables are declared in
-- ee/server/schema.ts and created by migration 0025_enterprise.sql. They reference core tables
-- (users, projects, sessions), so the core file must come first; among themselves they are in
-- dependency order. The same translation rules as the core file apply.
--
-- 17 tables, 113 columns, 16 indexes (0 partial), 27 foreign keys.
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
-- Defaults rewritten while replaying the migrations (counts cover the core and EE tables; a table
-- recreated by a later migration is counted once per definition):
--   15x '[]'::jsonb -> '[]'
--   29x '{}'::jsonb -> '{}'
--   2x '{}'::text[] -> '[]'
--   27x false -> 0
--   138x now() -> (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
--   1x replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', '') -> (lower(hex(randomblob(16)) || hex(randomblob(16))))
--   15x true -> 1

-- Tables are in dependency order (a referenced table is created before its referrers).

CREATE TABLE "ee_job_runs" (
  "name" TEXT NOT NULL,
  "last_run_at" TEXT NOT NULL,
  PRIMARY KEY ("name")
);

CREATE TABLE "ee_membership_sources" (
  "project_id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "source" TEXT NOT NULL,
  "role" TEXT,
  CONSTRAINT "ee_membership_sources_project_id_user_id_pk" PRIMARY KEY ("project_id", "user_id"),
  CONSTRAINT "ee_membership_sources_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_membership_sources_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_organizations" (
  "id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "region" TEXT NOT NULL DEFAULT 'us',
  "audit_retention_days" INTEGER,
  "sso_enforced" INTEGER NOT NULL DEFAULT 0,
  "seats" INTEGER,
  "billing_email" TEXT,
  "created_by" TEXT,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_organizations_created_by_users_id_fk" FOREIGN KEY ("created_by") REFERENCES "users" ("id") ON DELETE SET NULL
);

CREATE TABLE "ee_custom_roles" (
  "id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "project_id" TEXT,
  "name" TEXT NOT NULL,
  "description" TEXT,
  "scopes" TEXT NOT NULL DEFAULT '[]',
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_custom_roles_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_custom_roles_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_org_audit_logs" (
  "id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "action" TEXT NOT NULL,
  "actor_type" TEXT NOT NULL,
  "actor_id" TEXT,
  "target_type" TEXT NOT NULL,
  "target_id" TEXT,
  "data" TEXT NOT NULL DEFAULT '{}',
  "occurred_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_org_audit_logs_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_org_members" (
  "org_id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "role" TEXT NOT NULL DEFAULT 'member',
  "source" TEXT NOT NULL DEFAULT 'manual',
  "sso_groups" TEXT NOT NULL DEFAULT '[]',
  "active" INTEGER NOT NULL DEFAULT 1,
  "last_sso_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  CONSTRAINT "ee_org_members_org_id_user_id_pk" PRIMARY KEY ("org_id", "user_id"),
  CONSTRAINT "ee_org_members_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_org_members_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_org_projects" (
  "project_id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "region" TEXT NOT NULL DEFAULT 'us',
  "added_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("project_id"),
  CONSTRAINT "ee_org_projects_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_org_projects_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_role_mappings" (
  "id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "group_name" TEXT NOT NULL,
  "group_key" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "role" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_role_mappings_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_role_mappings_project_id_projects_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_scim_groups" (
  "id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "display_name" TEXT NOT NULL,
  "display_key" TEXT NOT NULL,
  "external_id" TEXT,
  "version" INTEGER NOT NULL DEFAULT 1,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_scim_groups_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_scim_tokens" (
  "id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "token_hash" TEXT NOT NULL,
  "prefix" TEXT NOT NULL,
  "created_by" TEXT,
  "last_used_at" TEXT,
  "revoked_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_scim_tokens_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_scim_tokens_created_by_users_id_fk" FOREIGN KEY ("created_by") REFERENCES "users" ("id") ON DELETE SET NULL
);

CREATE TABLE "ee_scim_users" (
  "id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "user_id" TEXT NOT NULL,
  "user_name" TEXT NOT NULL,
  "user_name_key" TEXT NOT NULL,
  "external_id" TEXT,
  "active" INTEGER NOT NULL DEFAULT 1,
  "data" TEXT NOT NULL DEFAULT '{}',
  "version" INTEGER NOT NULL DEFAULT 1,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_scim_users_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_scim_users_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_scim_group_members" (
  "group_id" TEXT NOT NULL,
  "scim_user_id" TEXT NOT NULL,
  CONSTRAINT "ee_scim_group_members_group_id_scim_user_id_pk" PRIMARY KEY ("group_id", "scim_user_id"),
  CONSTRAINT "ee_scim_group_members_group_id_ee_scim_groups_id_fk" FOREIGN KEY ("group_id") REFERENCES "ee_scim_groups" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_scim_group_members_scim_user_id_ee_scim_users_id_fk" FOREIGN KEY ("scim_user_id") REFERENCES "ee_scim_users" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_sso_connections" (
  "id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "kind" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "enabled" INTEGER NOT NULL DEFAULT 0,
  "config" TEXT NOT NULL,
  "secret" TEXT,
  "jit" INTEGER NOT NULL DEFAULT 1,
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_sso_connections_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_saml_assertions" (
  "connection_id" TEXT NOT NULL,
  "assertion_id" TEXT NOT NULL,
  "expires_at" TEXT NOT NULL,
  CONSTRAINT "ee_saml_assertions_connection_id_assertion_id_pk" PRIMARY KEY ("connection_id", "assertion_id"),
  CONSTRAINT "ee_saml_assertions_connection_id_ee_sso_connections_id_fk" FOREIGN KEY ("connection_id") REFERENCES "ee_sso_connections" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_sso_domains" (
  "domain" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "token" TEXT NOT NULL,
  "verified_at" TEXT,
  "last_checked_at" TEXT,
  "last_error" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("domain"),
  CONSTRAINT "ee_sso_domains_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_sso_requests" (
  "id" TEXT NOT NULL,
  "connection_id" TEXT NOT NULL,
  "value" TEXT NOT NULL,
  "return_to" TEXT,
  "expires_at" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "ee_sso_requests_connection_id_ee_sso_connections_id_fk" FOREIGN KEY ("connection_id") REFERENCES "ee_sso_connections" ("id") ON DELETE CASCADE
);

CREATE TABLE "ee_sso_sessions" (
  "session_id" TEXT NOT NULL,
  "org_id" TEXT NOT NULL,
  "connection_id" TEXT,
  "user_id" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("session_id"),
  CONSTRAINT "ee_sso_sessions_session_id_sessions_id_fk" FOREIGN KEY ("session_id") REFERENCES "sessions" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_sso_sessions_org_id_ee_organizations_id_fk" FOREIGN KEY ("org_id") REFERENCES "ee_organizations" ("id") ON DELETE CASCADE,
  CONSTRAINT "ee_sso_sessions_connection_id_ee_sso_connections_id_fk" FOREIGN KEY ("connection_id") REFERENCES "ee_sso_connections" ("id") ON DELETE SET NULL,
  CONSTRAINT "ee_sso_sessions_user_id_users_id_fk" FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE
);

-- Indexes, after every table exists.

CREATE UNIQUE INDEX "ee_custom_roles_name" ON "ee_custom_roles" ("org_id", "name");
CREATE INDEX "ee_org_audit_logs_org_time" ON "ee_org_audit_logs" ("org_id", "occurred_at");
CREATE INDEX "ee_org_members_user" ON "ee_org_members" ("user_id");
CREATE INDEX "ee_org_projects_org" ON "ee_org_projects" ("org_id");
CREATE UNIQUE INDEX "ee_role_mappings_unique" ON "ee_role_mappings" ("org_id", "group_key", "project_id");
CREATE UNIQUE INDEX "ee_scim_groups_name" ON "ee_scim_groups" ("org_id", "display_key");
CREATE UNIQUE INDEX "ee_scim_tokens_hash" ON "ee_scim_tokens" ("token_hash");
CREATE INDEX "ee_scim_tokens_org" ON "ee_scim_tokens" ("org_id");
CREATE UNIQUE INDEX "ee_scim_users_name" ON "ee_scim_users" ("org_id", "user_name_key");
CREATE UNIQUE INDEX "ee_scim_users_user" ON "ee_scim_users" ("org_id", "user_id");
CREATE INDEX "ee_scim_group_members_user" ON "ee_scim_group_members" ("scim_user_id");
CREATE INDEX "ee_sso_connections_org" ON "ee_sso_connections" ("org_id");
CREATE INDEX "ee_saml_assertions_expiry" ON "ee_saml_assertions" ("expires_at");
CREATE INDEX "ee_sso_domains_org" ON "ee_sso_domains" ("org_id");
CREATE INDEX "ee_sso_requests_expiry" ON "ee_sso_requests" ("expires_at");
CREATE INDEX "ee_sso_sessions_user" ON "ee_sso_sessions" ("user_id");
