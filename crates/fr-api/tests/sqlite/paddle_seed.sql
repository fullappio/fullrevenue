-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The Paddle fixture: the credential check, the notification settings and the product listing for
-- `crates/fr-api/tests/paddle.rs` .
--
-- The keys are Paddle's own prefixes: `pdl_sdbx_…` is sandbox whatever `paddle_is_sandbox` says;
-- the legacy key without a prefix follows the flag and is checked against both environments.

insert into users (id, email, name) values
  ('usr_paddle', 'paddle@example.com', 'Paddle');

insert into sessions (id, user_id, expires_at) values
  ('sess_paddle', 'usr_paddle', '2099-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id, created_at) values
  ('proj_paddle', 'Paddle', 'usr_paddle', '2026-01-01T00:00:00.000Z');

insert into memberships (user_id, project_id, role) values
  ('usr_paddle', 'proj_paddle', 'admin');

insert into apps (id, project_id, name, type, public_key, credentials, secret_hints, created_at) values
  ('app_paddle', 'proj_paddle', 'Paddle', 'paddle', 'paddle_app_0001',
   '{"paddle_api_key":"pdl_sdbx_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc","paddle_is_sandbox":false}',
   '{}', '2026-01-01T00:00:01.000Z'),
  ('app_paddle_legacy', 'proj_paddle', 'Paddle legacy', 'paddle', 'paddle_app_0002',
   '{"paddle_api_key":"01234567890123456789012345678901234567890123456789","paddle_is_sandbox":false}',
   '{}', '2026-01-01T00:00:02.000Z'),
  ('app_paddle_bad', 'proj_paddle', 'Paddle refused', 'paddle', 'paddle_app_0003',
   '{"paddle_api_key":"pdl_live_apikey_01testonlyfullrevenuebadk_00testonlysecret0000000000_def"}',
   '{}', '2026-01-01T00:00:03.000Z'),
  ('app_paddle_down', 'proj_paddle', 'Paddle down', 'paddle', 'paddle_app_0004',
   '{"paddle_api_key":"pdl_live_apikey_01testonlyfullrevenuedwn_00testonlysecret0000000000_ghi"}',
   '{}', '2026-01-01T00:00:04.000Z'),
  ('app_paddle_gone', 'proj_paddle', 'Paddle deleted destination', 'paddle', 'paddle_app_0005',
   '{"paddle_api_key":"pdl_sdbx_apikey_01testonlyfullrevenuegone_00testonlysecret0000000000_jkl","paddle_notification_setting_id":"ntfset_gone"}',
   '{}', '2026-01-01T00:00:05.000Z'),
  ('app_paddle_nokey', 'proj_paddle', 'Paddle no key', 'paddle', 'paddle_app_0006',
   '{}', '{}', '2026-01-01T00:00:06.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_paddle_monthly', 'proj_paddle', 'app_paddle', 'pri_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z');
