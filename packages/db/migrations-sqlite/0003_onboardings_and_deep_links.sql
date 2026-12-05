-- Adapty-style Onboardings and Grovs-style Deep Links & First-Party Attribution.

CREATE TABLE "onboardings" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "identifier" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "placement" TEXT,
  "status" TEXT NOT NULL DEFAULT 'draft',
  "revision" INTEGER NOT NULL DEFAULT 1,
  "audience_id" TEXT,
  "priority" INTEGER NOT NULL DEFAULT 0,
  "draft" TEXT,
  "published" TEXT,
  "published_at" TEXT,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "onboardings_project_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "onboardings_audience_id_fk" FOREIGN KEY ("audience_id") REFERENCES "audiences" ("id") ON DELETE SET NULL
);
CREATE UNIQUE INDEX "onboardings_project_identifier_idx" ON "onboardings" ("project_id", "identifier");
CREATE INDEX "onboardings_project_placement_idx" ON "onboardings" ("project_id", "placement", "status", "priority");

CREATE TABLE "onboarding_versions" (
  "id" TEXT NOT NULL,
  "onboarding_id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "revision" INTEGER NOT NULL,
  "state" TEXT NOT NULL,
  "doc_json" TEXT NOT NULL,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "onboarding_versions_onboarding_id_fk" FOREIGN KEY ("onboarding_id") REFERENCES "onboardings" ("id") ON DELETE CASCADE,
  CONSTRAINT "onboarding_versions_project_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);
CREATE INDEX "onboarding_versions_onboarding_idx" ON "onboarding_versions" ("onboarding_id", "revision");

CREATE TABLE "onboarding_events" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "app_id" TEXT,
  "onboarding_id" TEXT NOT NULL,
  "revision" INTEGER,
  "customer_id" TEXT,
  "app_user_id" TEXT NOT NULL,
  "session_id" TEXT NOT NULL,
  "event_type" TEXT NOT NULL,
  "screen_id" TEXT,
  "payload" TEXT NOT NULL DEFAULT '{}',
  "environment" TEXT NOT NULL DEFAULT 'production',
  "occurred_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "onboarding_events_project_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "onboarding_events_onboarding_id_fk" FOREIGN KEY ("onboarding_id") REFERENCES "onboardings" ("id") ON DELETE CASCADE
);
CREATE INDEX "onboarding_events_onboarding_time_idx" ON "onboarding_events" ("project_id", "onboarding_id", "occurred_at");
CREATE INDEX "onboarding_events_session_idx" ON "onboarding_events" ("onboarding_id", "session_id");

CREATE TABLE "link_domains" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "domain" TEXT,
  "subdomain_slug" TEXT,
  "apple_team_id" TEXT,
  "android_sha256_fingerprints" TEXT NOT NULL DEFAULT '[]',
  "default_scheme" TEXT,
  "fallback_url" TEXT,
  "probabilistic_matching" INTEGER NOT NULL DEFAULT 1,
  "attribution_window_minutes" INTEGER NOT NULL DEFAULT 30,
  "verified" INTEGER NOT NULL DEFAULT 0,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "link_domains_project_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);
CREATE UNIQUE INDEX "link_domains_project_idx" ON "link_domains" ("project_id");
CREATE UNIQUE INDEX "link_domains_domain_idx" ON "link_domains" ("domain");

CREATE TABLE "deep_links" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "slug" TEXT NOT NULL,
  "name" TEXT NOT NULL,
  "route_path" TEXT NOT NULL DEFAULT '/',
  "payload" TEXT NOT NULL DEFAULT '{}',
  "utm_source" TEXT,
  "utm_medium" TEXT,
  "utm_campaign" TEXT,
  "utm_term" TEXT,
  "utm_content" TEXT,
  "og_title" TEXT,
  "og_description" TEXT,
  "og_image_url" TEXT,
  "ios_fallback_url" TEXT,
  "android_fallback_url" TEXT,
  "web_fallback_url" TEXT,
  "created_by_user_id" TEXT,
  "referrer_app_user_id" TEXT,
  "max_clicks" INTEGER,
  "expires_at" TEXT,
  "disabled" INTEGER NOT NULL DEFAULT 0,
  "created_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  "updated_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "deep_links_project_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE
);
CREATE UNIQUE INDEX "deep_links_project_slug_idx" ON "deep_links" ("project_id", "slug");

CREATE TABLE "link_clicks" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "deep_link_id" TEXT NOT NULL,
  "slug" TEXT NOT NULL,
  "ip_hash" TEXT,
  "fingerprint_hash" TEXT,
  "platform" TEXT,
  "os_version" TEXT,
  "country" TEXT,
  "user_agent_kind" TEXT NOT NULL DEFAULT 'other',
  "referrer" TEXT,
  "query" TEXT NOT NULL DEFAULT '{}',
  "clicked_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "link_clicks_project_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "link_clicks_deep_link_id_fk" FOREIGN KEY ("deep_link_id") REFERENCES "deep_links" ("id") ON DELETE CASCADE
);
CREATE INDEX "link_clicks_link_time_idx" ON "link_clicks" ("deep_link_id", "clicked_at");
CREATE INDEX "link_clicks_fp_time_idx" ON "link_clicks" ("project_id", "fingerprint_hash", "clicked_at");

CREATE TABLE "link_attributions" (
  "id" TEXT NOT NULL,
  "project_id" TEXT NOT NULL,
  "customer_id" TEXT NOT NULL,
  "app_user_id" TEXT NOT NULL,
  "deep_link_id" TEXT NOT NULL,
  "click_id" TEXT,
  "match_type" TEXT NOT NULL,
  "is_first_touch" INTEGER NOT NULL DEFAULT 0,
  "is_install" INTEGER NOT NULL DEFAULT 0,
  "attributed_at" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  PRIMARY KEY ("id"),
  CONSTRAINT "link_attributions_project_id_fk" FOREIGN KEY ("project_id") REFERENCES "projects" ("id") ON DELETE CASCADE,
  CONSTRAINT "link_attributions_customer_id_fk" FOREIGN KEY ("customer_id") REFERENCES "customers" ("id") ON DELETE CASCADE,
  CONSTRAINT "link_attributions_deep_link_id_fk" FOREIGN KEY ("deep_link_id") REFERENCES "deep_links" ("id") ON DELETE CASCADE
);
CREATE INDEX "link_attributions_link_idx" ON "link_attributions" ("deep_link_id", "attributed_at");
CREATE INDEX "link_attributions_customer_idx" ON "link_attributions" ("customer_id", "attributed_at");
