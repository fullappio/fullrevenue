-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The Paddle receipt fixture (`POST /v1/receipts` with a Paddle app's key) for
-- `crates/fr-api/tests/paddle_receipts.rs`.
--
-- `app_paddle_rcpt` has a sandbox key and the destination's secret (for the refund webhook);
-- `app_paddle_rcpt_live` a live key; `app_paddle_rcpt_revoked` a key the fake Paddle refuses (403
-- `invalid_token`); `app_paddle_rcpt_nokey` no key at all. Each app's public key is its SDK key.
-- The catalog has the monthly, trial, consumable and lifetime prices the fake answers with, and the
-- `pro` entitlement unlocks the monthly and lifetime products.
--
-- The clock is 2026-09-01T12:00:00Z (`const T0` in the suite).

insert into projects (id, name, created_at) values
  ('proj_paddle_rcpt', 'Paddle receipts', '2026-01-01T00:00:00.000Z');

insert into apps (id, project_id, name, type, public_key, credentials, secret_hints, created_at) values
  ('app_paddle_rcpt', 'proj_paddle_rcpt', 'Paddle', 'paddle', 'paddle_rcpt_key',
   '{"paddle_api_key": "pdl_sdbx_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc",
     "paddle_webhook_secret": "pdl_ntfset_testonlysecret000000000000"}',
   '{}', '2026-01-01T00:00:00.000Z'),
  ('app_paddle_rcpt_live', 'proj_paddle_rcpt', 'Paddle live', 'paddle', 'paddle_rcpt_live_key',
   '{"paddle_api_key": "pdl_live_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc"}',
   '{}', '2026-01-01T00:00:01.000Z'),
  ('app_paddle_rcpt_revoked', 'proj_paddle_rcpt', 'Paddle revoked', 'paddle', 'paddle_rcpt_revoked_key',
   '{"paddle_api_key": "pdl_sdbx_apikey_01testonlyfullrevenuerevk_00testonlysecret0000000000_xyz"}',
   '{}', '2026-01-01T00:00:02.000Z'),
  ('app_paddle_rcpt_nokey', 'proj_paddle_rcpt', 'Paddle without a key', 'paddle', 'paddle_rcpt_nokey_key',
   '{}', '{}', '2026-01-01T00:00:03.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_rcpt_monthly', 'proj_paddle_rcpt', 'app_paddle_rcpt', 'pri_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_rcpt_trial', 'proj_paddle_rcpt', 'app_paddle_rcpt', 'pri_trial', 'subscription', 'Pro Trial', 'P1M', 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_rcpt_coins', 'proj_paddle_rcpt', 'app_paddle_rcpt', 'pri_coins', 'consumable', '100 coins', null, 'active', '2026-01-02T00:00:02.000Z'),
  ('prod_rcpt_lifetime', 'proj_paddle_rcpt', 'app_paddle_rcpt', 'pri_lifetime', 'non_consumable', 'Lifetime', null, 'active', '2026-01-02T00:00:03.000Z'),
  ('prod_rcpt_live_monthly', 'proj_paddle_rcpt', 'app_paddle_rcpt_live', 'pri_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:04.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_rcpt_pro', 'proj_paddle_rcpt', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_rcpt_pro', 'prod_rcpt_monthly'),
  ('ent_rcpt_pro', 'prod_rcpt_lifetime');
