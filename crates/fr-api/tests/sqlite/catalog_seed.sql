-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/catalog.rs`, applied after the schema. Two projects (`proj_cat`,
-- `proj_other`), one app per read shape, every product type, cached store listings (App Store and
-- Play), a Stripe web product, entitlements with and without products, offerings with
-- packages/eligibility/paywall/metadata, and the auth principals.
--
-- Timestamps are fixed so every golden assertion is stable. The clock of the test is
-- 2026-09-01T12:00:00Z (sessions expire later, nothing else reads it).

insert into projects (id, name) values
  ('proj_cat', 'Catalog'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_developer', 'developer@example.com'),
  ('usr_member', 'member@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_cat', 'admin'),
  ('usr_viewer', 'proj_cat', 'viewer'),
  ('usr_developer', 'proj_cat', 'developer'),
  ('usr_member', 'proj_cat', 'member'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_dev', 'usr_developer', '2027-09-30T00:00:00.000Z'),
  ('sess_member', 'usr_member', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_products', 'proj_cat', 'products', 'ce8e48a245f4be097c5cf5c3531ed58ce4e306d5863dcf3d6359ecd3b50f2be3', 'sk_products_', '["project_configuration:products:read"]'),
  ('key_all', 'proj_cat', 'all', 'a397b7160393572ce3149bc47d49a2932bc5180d18526bd14a3b0879876199e4', 'sk_all_', '["*"]'),
  ('key_none', 'proj_cat', 'none', 'e032693c838d40fc35da54a0db2c5c2a76fb434e6c79a4f0ec14c160ce7f0528', 'sk_none_', '[]'),
  ('key_other', 'proj_other', 'other', 'e3f9a8967bb609b715cb37ea2bdde04ed8b9f94a1111a166f900b625898bfecc', 'sk_other_', '["*"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_ios', 'proj_cat', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_0123456789abcdee',
   '{"subscription_key_id":"KEY1","subscription_key_issuer":"ISS1","app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1","app_store_connect_vendor_number":"VENDOR1"}',
   '{"subscription_private_key":"set","app_store_connect_api_key":"set"}', '2026-01-01T00:00:00.000Z'),
  ('app_test', 'proj_cat', 'Test Store', 'test_store', null, 'test_abc123def457', '{}', '{}', '2026-01-01T00:00:01.000Z'),
  ('app_play', 'proj_cat', 'Scanner Android', 'play_store', 'com.example.scanner.android', 'goog_9876543210fedcbb',
   '{}', '{"play_service_account_credentials_json":"svc@example.iam.gserviceaccount.com"}', '2026-01-01T00:00:02.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_other012345678a', '{}', '{}', '2026-01-01T00:00:03.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, test_store_price_micros, test_store_price_currency, state, created_at) values
  ('prod_monthly', 'proj_cat', 'app_ios', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', null, null, 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_annual', 'proj_cat', 'app_ios', 'pro_annual', 'subscription', null, 'P1Y', null, null, 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_lifetime', 'proj_cat', 'app_ios', 'lifetime', 'non_consumable', 'Lifetime', null, null, null, 'active', '2026-01-02T00:00:02.000Z'),
  ('prod_coins', 'proj_cat', 'app_ios', 'coins_100', 'consumable', '100 coins', null, null, null, 'active', '2026-01-02T00:00:03.000Z'),
  ('prod_legacy', 'proj_cat', 'app_ios', 'pro_legacy', 'non_renewing_subscription', 'Legacy', 'P3M', null, null, 'inactive', '2026-01-02T00:00:04.000Z'),
  ('prod_web', 'proj_cat', 'app_ios', 'web_monthly', 'subscription', 'Web Monthly', 'P1M', null, null, 'active', '2026-01-02T00:00:05.000Z'),
  ('prod_test', 'proj_cat', 'app_test', 'test_monthly', 'subscription', 'Test Monthly', 'P6M', 4990000, 'eur', 'active', '2026-01-02T00:00:06.000Z'),
  ('prod_play', 'proj_cat', 'app_play', 'play_monthly:monthly-base', 'subscription', 'Play Monthly', 'P1M', null, null, 'active', '2026-01-02T00:00:07.000Z'),
  ('prod_other', 'proj_other', 'app_other', 'other_monthly', 'subscription', 'Other Monthly', 'P1M', null, null, 'active', '2026-01-02T00:00:08.000Z');

insert into store_listings (app_id, project_id, store_identifier, type, display_name, duration, store_state, group_id, group_name, store_ref, base_territory, base_currency, base_price_micros, prices, editable, note, refreshed_at) values
  ('app_ios', 'proj_cat', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'APPROVED', 'grp_1', 'Catalog', 'asc_sub_1', 'USA', 'USD', 9990000,
   '[{"territory":"USA","currency":"USD","amount_micros":9990000},{"territory":"FRA","currency":"EUR","amount_micros":8990000}]', 1, null, '2026-01-03T00:00:00.000Z'),
  ('app_play', 'proj_cat', 'play_monthly:monthly-base', 'subscription', 'Play Monthly', 'P1M', 'ACTIVE', null, null, 'play_monthly', 'FR', 'EUR', 8990000,
   '[{"territory":"FR","currency":"EUR","amount_micros":8990000}]', 1, 'Read from Play', '2026-01-03T00:00:01.000Z');

insert into store_listing_syncs (app_id, project_id, status, error, item_count, refreshed_at) values
  ('app_ios', 'proj_cat', 'ok', null, 2, '2026-01-03T00:00:00.000Z'),
  ('app_play', 'proj_cat', 'failing', 'The store could not be read.', 0, '2026-01-03T00:00:01.000Z');

insert into web_products (product_id, project_id, app_id, stripe_product_id, stripe_price_id, amount_minor, currency, interval, interval_count, trial_days, created_at) values
  ('prod_web', 'proj_cat', 'app_ios', 'prod_stripe_1', 'price_stripe_1', 1299, 'USD', 'month', 1, 7, '2026-01-04T00:00:00.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('entl_pro', 'proj_cat', 'pro', 'Pro access', 'active', '2026-01-03T00:00:00.000Z'),
  ('entl_ads', 'proj_cat', 'ad_free', 'No ads', 'inactive', '2026-01-03T00:00:01.000Z'),
  ('entl_empty', 'proj_cat', 'empty', 'Nothing yet', 'active', '2026-01-03T00:00:02.000Z'),
  ('entl_other', 'proj_other', 'other', 'Other access', 'active', '2026-01-03T00:00:03.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('entl_pro', 'prod_monthly'),
  ('entl_pro', 'prod_annual'),
  ('entl_pro', 'prod_lifetime'),
  ('entl_ads', 'prod_coins');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofrng_legacy', 'proj_cat', 'legacy', 'Legacy plans', 0, null, 'inactive', '2026-01-04T00:00:00.000Z'),
  ('ofrng_default', 'proj_cat', 'default', 'Standard plans', 1, null, 'active', '2026-01-04T00:00:01.000Z'),
  ('ofrng_winback', 'proj_cat', 'winback', 'Win-back', 0, '{"discount_percent":50,"tag":"winback"}', 'active', '2026-01-04T00:00:02.000Z'),
  ('ofrng_other', 'proj_other', 'other', 'Other offer', 1, null, 'active', '2026-01-04T00:00:03.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkge_monthly', 'ofrng_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:01.000Z'),
  ('pkge_annual', 'ofrng_default', '$rc_annual', 'Annual', 1, '2026-01-04T00:00:02.000Z'),
  ('pkge_winback', 'ofrng_winback', '$rc_lifetime', 'Lifetime', 0, '2026-01-04T00:00:03.000Z');

insert into package_products (package_id, product_id, eligibility_criteria) values
  ('pkge_monthly', 'prod_monthly', 'all'),
  ('pkge_annual', 'prod_annual', 'all'),
  ('pkge_annual', 'prod_lifetime', 'google_sdk_lt_6'),
  ('pkge_annual', 'prod_play', 'google_sdk_ge_6'),
  ('pkge_winback', 'prod_lifetime', 'all');

insert into paywalls (id, project_id, name, offering_id, automatically_scale_font_size, revision, draft, published, template, published_at, created_at) values
  ('pw_default', 'proj_cat', 'Standard paywall', 'ofrng_default', 1, 1, null, null, null, null, '2026-01-04T00:00:04.000Z');
