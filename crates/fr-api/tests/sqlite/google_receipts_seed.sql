-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The Google Play receipt fixture (`POST /v1/receipts` with an Android app's key) for
-- `crates/fr-api/tests/google_receipts.rs`, the Rust side of `apps/server/test/google-helpers.ts`
-- `env()`.
--
-- `app_play` (package `com.example.scanner`, public key `goog_rcpt_key`) has a plaintext service
-- account (the fake token source accepts any). The catalog has two monthly subscriptions, a
-- consumable and a lifetime unlock; `pro` unlocks both subscriptions and the lifetime unlock.
--
-- The clock is 2026-09-01T12:00:00Z (`const T0` in the suite).

insert into projects (id, name, created_at) values
  ('proj_play_rcpt', 'Scanner', '2026-01-01T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_play', 'proj_play_rcpt', 'Scanner Android', 'play_store', 'com.example.scanner', 'goog_rcpt_key',
   '{"service_account": {"client_email": "rd@scanner.iam.gserviceaccount.com", "private_key": "test-key"}}',
   '{}', '2026-01-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, created_at) values
  ('prod_pro', 'proj_play_rcpt', 'app_play', 'pro', 'subscription', 'pro', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('prod_premium', 'proj_play_rcpt', 'app_play', 'premium', 'subscription', 'premium', 'P1M', '2026-01-02T00:00:01.000Z'),
  ('prod_coins', 'proj_play_rcpt', 'app_play', 'coins_100', 'consumable', 'coins_100', null, '2026-01-02T00:00:02.000Z'),
  ('prod_life', 'proj_play_rcpt', 'app_play', 'lifetime_unlock', 'non_consumable', 'lifetime_unlock', null, '2026-01-02T00:00:03.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_play_rcpt', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'prod_pro'),
  ('ent_pro', 'prod_premium'),
  ('ent_pro', 'prod_life');
