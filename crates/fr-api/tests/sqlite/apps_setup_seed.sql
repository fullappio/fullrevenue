-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The app setup fixture: one App Store app with a complete in-app purchase key, one without a key,
-- a Play app, an Amazon app and a Test Store app, and the App Store app's products.

insert into users (id, email, name) values
  ('usr_apps', 'apps@example.com', 'Apps');

insert into sessions (id, user_id, expires_at) values
  ('sess_apps', 'usr_apps', '2099-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id, created_at) values
  ('proj_apps', 'Apps', 'usr_apps', '2026-01-01T00:00:00.000Z');

insert into memberships (user_id, project_id, role) values
  ('usr_apps', 'proj_apps', 'admin');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials) values
  ('app_ios', 'proj_apps', 'Apps iOS', 'app_store', 'com.example.ios', 'appl_apps_ios',
   '{"subscription_private_key":"__P8__","subscription_key_id":"ABC1234567","subscription_key_issuer":"69a6de70-79a7-47e3-e053-5b8c7c11a4d1"}'),
  ('app_nokey', 'proj_apps', 'Apps iOS no key', 'app_store', 'com.example.nokey', 'appl_apps_nokey', '{}'),
  ('app_play', 'proj_apps', 'Apps Android', 'play_store', 'com.example.play', 'goog_apps_play', '{}'),
  ('app_amazon', 'proj_apps', 'Apps Amazon', 'amazon', 'com.example.amazon', 'amzn_apps_amazon', '{}'),
  ('app_test', 'proj_apps', 'Apps Test', 'test_store', null, 'test_apps_test', '{}');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration,
    test_store_price_micros, state) values
  ('prod_apps_sub', 'proj_apps', 'app_ios', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M',
   2990000, 'active'),
  ('prod_apps_coins', 'proj_apps', 'app_ios', 'coins_100', 'consumable', '100 Coins', null,
   2990000, 'active'),
  ('prod_apps_gone', 'proj_apps', 'app_ios', 'old_product', 'non_consumable', 'Old', null, null,
   'inactive'),
  ('prod_apps_play', 'proj_apps', 'app_play', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M',
   null, 'active');
