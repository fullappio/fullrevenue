-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The Roku receipt fixture (`POST /v1/receipts` with a Roku app's key) for
-- `crates/fr-api/tests/roku_receipts.rs`, the Rust side of `apps/server/test/roku.test.ts`.
--
-- `app_roku` (public key `roku_rcpt_key`) has a Roku Pay API key in its legacy plain credentials;
-- a test clears it when it needs "no key". `pro` unlocks the monthly subscription and the lifetime
-- unlock. The clock is 2026-09-01T12:00:00Z (`const T0` in the suite).

insert into projects (id, name, created_at) values
  ('proj_roku_rcpt', 'Roku', '2026-01-01T00:00:00.000Z');

insert into apps (id, project_id, name, type, public_key, credentials, secret_hints, created_at) values
  ('app_roku', 'proj_roku_rcpt', 'Roku', 'roku', 'roku_rcpt_key', '{"roku_api_key": " rk/key 1 "}', '{}',
   '2026-01-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, created_at) values
  ('p_monthly', 'proj_roku_rcpt', 'app_roku', 'premium_monthly', 'subscription', 'Premium monthly', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('p_annual', 'proj_roku_rcpt', 'app_roku', 'premium_annual', 'subscription', 'Premium annual', 'P1Y', '2026-01-02T00:00:01.000Z'),
  ('p_life', 'proj_roku_rcpt', 'app_roku', 'lifetime', 'non_consumable', 'Lifetime', null, '2026-01-02T00:00:02.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_roku_rcpt', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'p_monthly'),
  ('ent_pro', 'p_annual'),
  ('ent_pro', 'p_life');
