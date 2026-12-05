-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/apple_notifications.rs`: one project with the App Store
-- apps the notification route is exercised against, a customer that already owns a chain, one for
-- the grace/refund cases and one named by an `appAccountToken`.
--
-- T0 is 2026-09-01T12:00:00Z (1788264000000), the Apple fixture's first purchase.

insert into projects (id, name) values ('proj_ntf', 'Apple notifications');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, created_at) values
  ('app_ios', 'proj_ntf', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_ntf_key', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_other', 'proj_ntf', 'Other iOS', 'app_store', 'com.example.other', 'appl_other_key', '{}', '2026-01-01T00:00:01.000Z'),
  ('app_track', 'proj_ntf', 'Tracker iOS', 'app_store', 'com.example.tracker', 'appl_track_key', '{"track_new_purchases": true}', '2026-01-01T00:00:02.000Z'),
  ('app_xcode', 'proj_ntf', 'Xcode iOS', 'app_store', 'com.example.xcode', 'appl_xcode_key', '{}', '2026-01-01T00:00:03.000Z'),
  ('app_burst', 'proj_ntf', 'Burst iOS', 'app_store', 'com.example.burst', 'appl_burst_key', '{}', '2026-01-01T00:00:04.000Z'),
  ('app_test', 'proj_ntf', 'Test Store', 'test_store', null, 'test_ntf_key', '{}', '2026-01-01T00:00:05.000Z');

insert into products (id, project_id, app_id, store_identifier, type, duration, created_at) values
  ('prod_monthly', 'proj_ntf', 'app_ios', 'pro_monthly', 'subscription', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('prod_annual', 'proj_ntf', 'app_ios', 'pro_annual', 'subscription', 'P1Y', '2026-01-02T00:00:01.000Z'),
  ('prod_coins', 'proj_ntf', 'app_ios', 'coins_100', 'consumable', null, '2026-01-02T00:00:02.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_ntf', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'prod_monthly'),
  ('ent_pro', 'prod_annual');

-- user1 owns chain 2000000001, first period T0 → T0 + 30 days.
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, original_purchase_date) values
  ('cus_user1', 'proj_ntf', 'user1', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z'),
  ('cus_user3', 'proj_ntf', 'user3', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z'),
  ('cus_user4', 'proj_ntf', 'user4', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z'),
  ('cus_token', 'proj_ntf', '8d5c6f7e-1111-4222-8333-944455556666', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', null);

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_ntf', 'user1', 'cus_user1', '2026-09-01T12:00:00.000Z'),
  ('proj_ntf', 'user3', 'cus_user3', '2026-09-01T12:00:00.000Z'),
  ('proj_ntf', 'user4', 'cus_user4', '2026-09-01T12:00:00.000Z'),
  ('proj_ntf', '8d5c6f7e-1111-4222-8333-944455556666', 'cus_token', '2026-09-01T12:00:00.000Z');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key,
  product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, period_type,
  ownership_type, store_transaction_id, original_transaction_id, price_amount, price_currency,
  price_usd, country_code, updated_at) values
  ('sub_user1', 'proj_ntf', 'cus_user1', 'app_ios', 'app_store', '2000000001', 'pro_monthly',
   0, '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-10-01T12:00:00.000Z', 'normal',
   'PURCHASED', '2000000001', '2000000001', 9.99, 'USD', 9.99, 'US', '2026-09-01T12:00:00.000Z'),
  ('sub_user3', 'proj_ntf', 'cus_user3', 'app_ios', 'app_store', '4000000001', 'pro_monthly',
   0, '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-10-01T12:00:00.000Z', 'normal',
   'PURCHASED', '4000000001', '4000000001', 9.99, 'USD', 9.99, 'US', '2026-09-01T12:00:00.000Z'),
  ('sub_user4', 'proj_ntf', 'cus_user4', 'app_ios', 'app_store', '5000000002', 'pro_monthly',
   0, '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-10-01T12:00:00.000Z', 'normal',
   'PURCHASED', '5000000002', '5000000002', 9.99, 'USD', 9.99, 'US', '2026-09-01T12:00:00.000Z');
