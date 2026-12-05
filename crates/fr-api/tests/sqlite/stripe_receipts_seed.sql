-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The Stripe receipt fixture (`POST /v1/receipts` with a Stripe app's key) for
-- `crates/fr-api/tests/stripe_receipts.rs`, the Rust side of `apps/server/test/stripe-helpers.ts`
-- `env()`.
--
-- `app_stripe` (public key `strp_rcpt_key`) has a plaintext test-mode restricted key. The catalog
-- names Stripe products by product id or price id (the price id wins); `pro` unlocks both
-- subscriptions and the lifetime purchase.
--
-- The clock is 2026-09-01T12:00:00Z (`const T0` in the suite).

insert into projects (id, name, created_at) values
  ('proj_stripe_rcpt', 'Web', '2026-01-01T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_stripe', 'proj_stripe_rcpt', 'Web billing', 'stripe', null, 'strp_rcpt_key',
   '{"stripe_secret_key": "rk_test_receiptsfixturekey"}', '{}', '2026-01-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, created_at) values
  ('p_monthly', 'proj_stripe_rcpt', 'app_stripe', 'prod_ProMonthly', 'subscription', 'Pro monthly', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('p_annual', 'proj_stripe_rcpt', 'app_stripe', 'price_1PyAnnual', 'subscription', 'Pro annual', 'P1Y', '2026-01-02T00:00:01.000Z'),
  ('p_coins', 'proj_stripe_rcpt', 'app_stripe', 'prod_Coins', 'consumable', 'Coins', null, '2026-01-02T00:00:02.000Z'),
  ('p_life', 'proj_stripe_rcpt', 'app_stripe', 'prod_Lifetime', 'non_consumable', 'Lifetime', null, '2026-01-02T00:00:03.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_stripe_rcpt', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'p_monthly'),
  ('ent_pro', 'p_annual'),
  ('ent_pro', 'p_life');
