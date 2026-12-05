-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The App Store receipt fixture (`POST /v1/receipts` with an iOS app's key) for
-- `crates/fr-api/tests/apple_receipts.rs`, the Rust side of `apps/server/test/apple-fixtures.ts`
-- `appleHarness()`.
--
-- `app_ios` (bundle `com.example.scanner`, public key `appl_rcpt_key`) starts without credentials;
-- each test sets the ones it needs (an In-App Purchase key, `allow_unsigned_receipts`, an Xcode
-- certificate). The catalog has a monthly and an annual subscription, a consumable and a lifetime
-- unlock; `pro` unlocks both subscriptions and the lifetime product.
--
-- The clock is 2026-09-01T12:00:00Z (`const T0` in the suite).

insert into projects (id, name, created_at) values
  ('proj_apple_rcpt', 'Scanner', '2026-01-01T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_ios', 'proj_apple_rcpt', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_rcpt_key', '{}', '{}', '2026-01-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, created_at) values
  ('p1', 'proj_apple_rcpt', 'app_ios', 'pro_monthly', 'subscription', 'pro_monthly', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('p2', 'proj_apple_rcpt', 'app_ios', 'pro_annual', 'subscription', 'pro_annual', 'P1Y', '2026-01-02T00:00:01.000Z'),
  ('p3', 'proj_apple_rcpt', 'app_ios', 'coins_100', 'consumable', 'coins_100', null, '2026-01-02T00:00:02.000Z'),
  ('p4', 'proj_apple_rcpt', 'app_ios', 'lifetime', 'non_consumable', 'lifetime', null, '2026-01-02T00:00:03.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_apple_rcpt', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'p1'),
  ('ent_pro', 'p2'),
  ('ent_pro', 'p4');
