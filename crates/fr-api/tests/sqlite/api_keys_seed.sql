-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/api_keys.rs`, applied after the schema. Two projects (`proj_keys`,
-- `proj_keys_other`), one user per role (plus an unverified and a verified one for the Cloud rule),
-- the sessions and secret keys the store and dashboard send, four apps (App Store, Test Store, Play
-- Store and another project's), and one product to prove the app delete cascades.
--
-- Every plaintext key is the seed's `id` with `sk_` (the id is not the stored value): `sk_keys_read`,
-- `sk_keys_write`, `sk_keys_all`, `sk_keys_none`, `sk_keys_apps`, `sk_keys_apps_write`,
-- `sk_keys_stale`, `sk_keys_recent`, `sk_keys_other`. The hashes are SHA-256 of those strings.
--
-- Timestamps are fixed; the clock of the test is 2026-09-01T12:00:00Z. `key_recent` was used 30 s
-- before it (inside the one-minute window, so a request must not move it) and `key_stale` a month
-- before (so the next request must move it to the request time).

insert into projects (id, name) values
  ('proj_keys', 'API keys'),
  ('proj_keys_other', 'Other');

insert into users (id, email, email_verified_at) values
  ('usr_keys_admin', 'admin@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_keys_dev', 'developer@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_keys_viewer', 'viewer@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_keys_member', 'member@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_keys_outsider', 'outsider@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_keys_unverified', 'new@example.com', null),
  ('usr_keys_verified', 'verified@example.com', '2026-01-01T00:00:00.000Z');

insert into memberships (user_id, project_id, role) values
  ('usr_keys_admin', 'proj_keys', 'admin'),
  ('usr_keys_dev', 'proj_keys', 'developer'),
  ('usr_keys_viewer', 'proj_keys', 'viewer'),
  ('usr_keys_member', 'proj_keys', 'member'),
  ('usr_keys_unverified', 'proj_keys', 'admin'),
  ('usr_keys_verified', 'proj_keys', 'admin'),
  ('usr_keys_outsider', 'proj_keys_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_keys_admin', 'usr_keys_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_keys_dev', 'usr_keys_dev', '2027-09-30T00:00:00.000Z'),
  ('sess_keys_viewer', 'usr_keys_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_keys_member', 'usr_keys_member', '2027-09-30T00:00:00.000Z'),
  ('sess_keys_outsider', 'usr_keys_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_keys_unverified', 'usr_keys_unverified', '2027-09-30T00:00:00.000Z'),
  ('sess_keys_verified', 'usr_keys_verified', '2027-09-30T00:00:00.000Z'),
  ('sess_keys_expired', 'usr_keys_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions, last_used_at, created_at) values
  ('key_read', 'proj_keys', 'Read only', 'ce1ab31947bf2ccd359551c91db2ddae67d15463f9697d370f128275cfdc013a', 'sk_keys', '["project_configuration:api_keys:read"]', null, '2026-01-01T00:00:00.000Z'),
  ('key_write', 'proj_keys', 'Write', 'b1d00f61a214743390378b019c69f509a26aa0f7db8112cd04031f7b80b24c73', 'sk_keys', '["project_configuration:api_keys:read_write"]', null, '2026-01-02T00:00:00.000Z'),
  ('key_all', 'proj_keys', 'Everything', '48af51b18922859055ec21ceff8c27a4b6b101a1040f80cf6ad3d15c2ebc994d', 'sk_keys', '["*"]', null, '2026-01-03T00:00:00.000Z'),
  ('key_none', 'proj_keys', 'Nothing', '44f73f52d0321395750624fd0ea6a0e712fb77ff4e808de778dc95ac9d8f7f90', 'sk_keys', '[]', null, '2026-01-04T00:00:00.000Z'),
  ('key_apps', 'proj_keys', 'Apps read', '33e2f41724195ad5bb2027395562e575f6b27520c7321afca52bd6f9191d6c7e', 'sk_keys', '["project_configuration:apps:read"]', null, '2026-01-05T00:00:00.000Z'),
  ('key_apps_write', 'proj_keys', 'Apps write', '814a3f54327f1ff9ff1b136f514b84a180d1a68b3a2f55c9e2d8d6ba37481288', 'sk_keys', '["project_configuration:apps:read_write"]', null, '2026-01-06T00:00:00.000Z'),
  ('key_stale', 'proj_keys', 'Stale usage', '8b2209ed83dca3d3629a58570ab081ecd2de4587d8caa6e3ba214aa639b5404b', 'sk_keys', '["project_configuration:api_keys:read"]', '2026-08-01T00:00:00.000Z', '2026-01-07T00:00:00.000Z'),
  ('key_recent', 'proj_keys', 'Recent usage', '0507ba581a3161eac618c8898c8a5031b34cf9200fa9d8cde95e1735b38c4034', 'sk_keys', '["project_configuration:api_keys:read"]', '2026-09-01T11:59:30.000Z', '2026-01-08T00:00:00.000Z'),
  ('key_other', 'proj_keys_other', 'Other', '6201e2e717252ad504157567f1a981823fe2c93170f625c798cc806868f830cc', 'sk_keys', '["*"]', null, '2026-01-09T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_keys_ios', 'proj_keys', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_0123456789abcdee',
   '{"subscription_key_id":"KEY1","subscription_key_issuer":"ISS1","app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1","app_store_connect_vendor_number":"VENDOR1"}',
   '{"subscription_private_key":"set","app_store_connect_api_key":"set"}', '2026-02-01T00:00:00.000Z'),
  ('app_keys_test', 'proj_keys', 'Test Store', 'test_store', null, 'test_abc123def457', '{}', '{}', '2026-02-01T00:00:01.000Z'),
  ('app_keys_play', 'proj_keys', 'Scanner Android', 'play_store', 'com.example.scanner.android', 'goog_9876543210fedcbb',
   '{}', '{"play_service_account_credentials_json":"svc@example.iam.gserviceaccount.com"}', '2026-02-01T00:00:02.000Z'),
  ('app_keys_other', 'proj_keys_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_other012345678a', '{}', '{}', '2026-02-01T00:00:03.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_keys_test', 'proj_keys', 'app_keys_test', 'test_monthly', 'subscription', 'Test Monthly', 'P1M', 'active', '2026-02-02T00:00:00.000Z');

insert into store_listings (app_id, project_id, store_identifier, type, store_state, base_price_micros, base_currency, base_territory, duration, display_name, editable, refreshed_at) values
  ('app_keys_ios', 'proj_keys', 'pro_monthly', 'subscription', 'APPROVED', 9990000, 'usd', 'USA', 'P1M', 'Pro Monthly', 1, '2026-02-03T00:00:00.000Z');
