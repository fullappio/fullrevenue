-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The Paddle webhook fixture (`POST /v1/notifications/paddle/{app_id}`) for
-- `crates/fr-api/tests/paddle_webhooks.rs` .
--
-- `app_paddle` carries the destination's secret key (`pdl_ntfset_…`) and tracks new purchases;
-- `app_nosecret` has none; `app_store` is another store's app for the 404. The catalog has the two
-- prices the fake Paddle API's subscription and one-time transaction name.
--
-- The clock is 2026-09-01T12:00:00Z (`const T0` in the suite).

insert into projects (id, name, created_at) values
  ('proj_paddle_hooks', 'Paddle webhooks', '2026-01-01T00:00:00.000Z');

insert into apps (id, project_id, name, type, public_key, credentials, secret_hints, created_at) values
  ('app_paddle_hook', 'proj_paddle_hooks', 'Paddle', 'paddle', 'paddle_hook_key',
   '{"paddle_api_key": "pdl_sdbx_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc",
     "paddle_webhook_secret": "pdl_ntfset_testonlysecret000000000000",
     "track_new_purchases": true}',
   '{}', '2026-01-01T00:00:00.000Z'),
  ('app_paddle_hook_nosecret', 'proj_paddle_hooks', 'Paddle without a secret', 'paddle', 'paddle_hook_key2',
   '{"paddle_api_key": "pdl_sdbx_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc"}',
   '{}', '2026-01-01T00:00:01.000Z'),
  ('app_paddle_hook_live', 'proj_paddle_hooks', 'Paddle live', 'paddle', 'paddle_hook_key3',
   '{"paddle_api_key": "pdl_live_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc",
     "paddle_webhook_secret": "pdl_ntfset_testonlysecret000000000000",
     "track_new_purchases": true}',
   '{}', '2026-01-01T00:00:02.000Z'),
  ('app_paddle_hook_store', 'proj_paddle_hooks', 'Not Paddle', 'app_store', 'paddle_hook_key4',
   '{"paddle_webhook_secret": "pdl_ntfset_testonlysecret000000000000"}', '{}', '2026-01-01T00:00:03.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_paddle_hook_monthly', 'proj_paddle_hooks', 'app_paddle_hook', 'pri_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_paddle_hook_lifetime', 'proj_paddle_hooks', 'app_paddle_hook', 'pri_lifetime', 'non_consumable', 'Lifetime', null, 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_paddle_hook_live_monthly', 'proj_paddle_hooks', 'app_paddle_hook_live', 'pri_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:02.000Z');
