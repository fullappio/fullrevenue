-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/store_products.rs`: the store product listings, the
-- import and the price refresh for every store the server can read.
--
-- The clock of the test is 2026-09-01T12:00:00Z. The App Store Connect `.p8`, the Play service
-- account and the Galaxy private key are written by the test itself (they must be valid keys).

insert into projects (id, name) values
  ('proj_store', 'Store listings'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_store', 'admin'),
  ('usr_viewer', 'proj_store', 'viewer');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z');

-- Keys: the hashes are SHA-256 of the bearer token the test sends.
insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_read', 'proj_store', 'products read',
   'a4fcf02c47b8ef18a8772bec560d341027feebcf0468b700194d68c245d03da7', 'sk_store_read_',
   '["project_configuration:products:read"]'),
  ('key_rw', 'proj_store', 'products read_write',
   'f4b86edab9139f1e7ff6726799ad7a081a9c0511d4f6f73eac5639b99f0b477e', 'sk_store_rw_',
   '["project_configuration:products:read_write","project_configuration:entitlements:read_write"]'),
  ('key_import', 'proj_store', 'products read_write without entitlements',
   'bfcdc15ee47113f73b2a213e215b390e124d0a46c228d6c785eb8f662467b1ff', 'sk_store_import_',
   '["project_configuration:products:read_write"]'),
  ('key_apps', 'proj_store', 'apps read only',
   '9ddeaa545dc6703461bf85a0261ba2ca915c6efa1d15d924a1491d183714ed22', 'sk_store_apps_',
   '["project_configuration:apps:read"]'),
  ('key_other', 'proj_other', 'other',
   'e3f9a8967bb609b715cb37ea2bdde04ed8b9f94a1111a166f900b625898bfecc', 'sk_other_',
   '["*"]');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('ent_store', 'proj_store', 'pro', 'Pro access', 'active', '2026-01-03T00:00:00.000Z'),
  ('ent_other', 'proj_store', 'other', 'Other access', 'active', '2026-01-03T00:00:01.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_ios', 'proj_store', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_store0123456789',
   '{"app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1"}',
   '{"app_store_connect_api_key":"set"}', '2026-01-01T00:00:00.000Z'),
  ('app_nobundle', 'proj_store', 'No bundle', 'app_store', null, 'appl_store_nobundle01',
   '{"app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1"}',
   '{"app_store_connect_api_key":"set"}', '2026-01-01T00:00:01.000Z'),
  ('app_nokey', 'proj_store', 'No key', 'app_store', 'com.example.nokey', 'appl_store_nokey01234',
   '{}', '{}', '2026-01-01T00:00:02.000Z'),
  ('app_play', 'proj_store', 'Scanner Android', 'play_store', 'com.example.scanner.android', 'goog_store9876543210',
   '{}', '{"play_service_account_credentials_json":"play-bot@example.iam.gserviceaccount.com"}', '2026-01-01T00:00:03.000Z'),
  ('app_stripe', 'proj_store', 'Web', 'stripe', null, 'stripe_store012345',
   '{}', '{"stripe_secret_key":"rk_test_…abcd"}', '2026-01-01T00:00:04.000Z'),
  ('app_galaxy', 'proj_store', 'Galaxy', 'galaxy', 'com.example.galaxy', 'galaxy_store012345',
   '{"galaxy_service_account_id":"galaxy-sa"}', '{"galaxy_service_account_private_key":"set"}', '2026-01-01T00:00:05.000Z'),
  ('app_amazon', 'proj_store', 'Amazon', 'amazon', null, 'amazon_store012345', '{}', '{}', '2026-01-01T00:00:06.000Z'),
  ('app_roku', 'proj_store', 'Roku', 'roku', null, 'roku_store01234567', '{}', '{}', '2026-01-01T00:00:07.000Z'),
  ('app_paddle', 'proj_store', 'Paddle', 'paddle', null, 'paddle_store012345', '{}', '{}', '2026-01-01T00:00:08.000Z'),
  ('app_paddle_key', 'proj_store', 'Paddle key', 'paddle', null, 'paddle_store_key09', '{}',
   '{"paddle_api_key":"pdl_sdbx_apikey_…abcd"}', '2026-01-01T00:00:09.000Z'),
  ('app_test', 'proj_store', 'Test Store', 'test_store', null, 'test_store01234567', '{}', '{}', '2026-01-01T00:00:10.000Z'),
  ('app_rc', 'proj_store', 'RevenueCat Billing', 'rc_billing', null, 'rc_store0123456789', '{}', '{}', '2026-01-01T00:00:11.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_monthly', 'proj_store', 'app_ios', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_web', 'proj_store', 'app_stripe', 'prod_web', 'subscription', 'Web Pro', 'P1M', 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_play', 'proj_store', 'app_play', 'play_monthly:monthly', 'subscription', 'Play Monthly', 'P1M', 'active', '2026-01-02T00:00:02.000Z');
