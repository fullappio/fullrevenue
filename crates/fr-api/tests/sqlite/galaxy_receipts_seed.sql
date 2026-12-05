-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The Galaxy Store receipt fixture (`POST /v1/receipts` with a Galaxy app's key) for
-- `crates/fr-api/tests/galaxy_receipts.rs`, the Rust side of `apps/server/test/stores3-helpers.ts`
-- `env("galaxy")`.
--
-- `app_galaxy` (package `com.example.galaxy`, public key `galx_rcpt_key`) starts without a service
-- account; each test sets one (a throwaway RSA key) when it needs the subscription API. `pro`
-- unlocks the monthly subscription and the lifetime unlock.
--
-- The clock is 2026-09-01T12:00:00Z (`const T0` in the suite).

insert into projects (id, name, created_at) values
  ('proj_galaxy_rcpt', 'Galaxy', '2026-01-01T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_galaxy', 'proj_galaxy_rcpt', 'Galaxy', 'galaxy', 'com.example.galaxy', 'galx_rcpt_key', '{}', '{}',
   '2026-01-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, created_at) values
  ('p_monthly', 'proj_galaxy_rcpt', 'app_galaxy', 'premium_monthly', 'subscription', 'Premium monthly', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('p_coins', 'proj_galaxy_rcpt', 'app_galaxy', 'coins_100', 'consumable', 'Coins', null, '2026-01-02T00:00:01.000Z'),
  ('p_life', 'proj_galaxy_rcpt', 'app_galaxy', 'lifetime', 'non_consumable', 'Lifetime', null, '2026-01-02T00:00:02.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_galaxy_rcpt', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'p_monthly'),
  ('ent_pro', 'p_life');
