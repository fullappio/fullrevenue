-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/product_edits.rs`: the product editor, the cached store
-- price routes, the funnel publish/analytics/preview routes and the paywall validation/template
-- routes. Same auth principals as `catalog_seed.sql` (the hashes are the known test keys).
--
-- The clock of the test is 2026-09-01T12:00:00Z. Timestamps are fixed so every golden assertion is
-- stable.

insert into projects (id, name) values
  ('proj_pedit', 'Product editor'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_pedit', 'admin'),
  ('usr_viewer', 'proj_pedit', 'viewer'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_products', 'proj_pedit', 'products', 'ce8e48a245f4be097c5cf5c3531ed58ce4e306d5863dcf3d6359ecd3b50f2be3', 'sk_products_', '["project_configuration:products:read"]'),
  ('key_products_rw', 'proj_pedit', 'products rw', 'afe3bf9dbe9bb9bbd14c9c0dfcb301c26155ddad6ab711759a2cd176bdfdfa1f', 'sk_offerings_', '["project_configuration:products:read_write"]'),
  ('key_other', 'proj_other', 'other', 'e3f9a8967bb609b715cb37ea2bdde04ed8b9f94a1111a166f900b625898bfecc', 'sk_other_', '["*"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_ios', 'proj_pedit', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_pedit0123456789',
   '{"app_store_connect_api_key_id":"CONN1","app_store_connect_api_key_issuer":"CISS1"}',
   '{"app_store_connect_api_key":"set"}', '2026-01-01T00:00:00.000Z'),
  ('app_play', 'proj_pedit', 'Scanner Android', 'play_store', 'com.example.scanner.android', 'goog_pedit9876543210',
   '{}', '{"play_service_account_credentials_json":"svc@example.iam.gserviceaccount.com"}', '2026-01-01T00:00:01.000Z'),
  ('app_nokey', 'proj_pedit', 'No key', 'app_store', 'com.example.nokey', 'appl_peditnokey0123', '{}', '{}', '2026-01-01T00:00:02.000Z'),
  ('app_test', 'proj_pedit', 'Test Store', 'test_store', null, 'test_pedit01234567', '{}', '{}', '2026-01-01T00:00:03.000Z'),
  ('app_stripe', 'proj_pedit', 'Web', 'stripe', null, 'stripe_pedit012345', '{"stripe_account_id":"acct_test"}', '{"stripe_secret_key":"set"}', '2026-01-01T00:00:04.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_other012345678a', '{}', '{}', '2026-01-01T00:00:05.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_monthly', 'proj_pedit', 'app_ios', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_lifetime', 'proj_pedit', 'app_ios', 'lifetime', 'non_consumable', 'Lifetime', null, 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_play', 'proj_pedit', 'app_play', 'play_monthly:monthly-base', 'subscription', 'Play Monthly', 'P1M', 'active', '2026-01-02T00:00:02.000Z'),
  ('prod_web', 'proj_pedit', 'app_stripe', 'price_month_123', 'subscription', 'Monthly', 'P1M', 'active', '2026-01-02T00:00:03.000Z');

insert into store_listings (app_id, project_id, store_identifier, type, display_name, duration, store_state, group_id, group_name, store_ref, base_territory, base_currency, base_price_micros, prices, editable, note, refreshed_at) values
  ('app_ios', 'proj_pedit', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'APPROVED', 'grp_1', 'Pro', 'asc_sub_1', 'USA', 'USD', 9990000,
   '[{"territory":"USA","currency":"USD","amount_micros":9990000},{"territory":"GBR","currency":"GBP","amount_micros":8990000},{"territory":"JPN","currency":"JPY","amount_micros":1500000000}]',
   1, null, '2026-01-03T00:00:00.000Z'),
  ('app_ios', 'proj_pedit', 'lifetime', 'non_consumable', 'Lifetime', null, 'APPROVED', null, null, 'asc_iap_1', 'USA', 'USD', 99990000,
   '[{"territory":"USA","currency":"USD","amount_micros":99990000}]',
   1, null, '2026-01-03T00:00:01.000Z'),
  ('app_play', 'proj_pedit', 'play_monthly:monthly-base', 'subscription', 'Play Monthly', 'P1M', 'ACTIVE', null, null, 'play_monthly', 'FR', 'EUR', 8990000,
   '[{"territory":"FR","currency":"EUR","amount_micros":8990000}]',
   1, null, '2026-01-03T00:00:02.000Z');

insert into store_listing_syncs (app_id, project_id, status, error, item_count, refreshed_at) values
  ('app_ios', 'proj_pedit', 'ok', null, 2, '2026-01-03T00:00:00.000Z'),
  ('app_play', 'proj_pedit', 'ok', null, 1, '2026-01-03T00:00:02.000Z');

-- Product editor files.
insert into product_edits (id, project_id, app_id, store, status, file_name, csv, errors, warnings, summary, options, created, created_by, locked_until, committed_at, created_at, updated_at) values
  ('pedit_ready', 'proj_pedit', 'app_ios', 'app_store', 'ready', 'prices.csv',
   'store_identifier,display_name,type,duration,group,territory,currency,price,action' || char(13,10) || 'pro_monthly,,,,,USA,USD,10.99,' || char(13,10) || '',
   '[]', '[]', '{"price_changes":1,"new_products":0,"new_product_prices":0,"unchanged":0,"products":1,"rows":1}', '{"preserve_current_price":true}', '{}', 'usr_admin', null, null, '2026-08-30T10:00:00.000Z', '2026-08-30T10:00:00.000Z'),
  ('pedit_invalid', 'proj_pedit', 'app_ios', 'app_store', 'invalid', 'bad.csv',
   'store_identifier,display_name,type,duration,group,territory,currency,price,action' || char(13,10) || 'nope,,,,,USA,USD,1,' || char(13,10) || '',
   '[{"line":2,"message":"nope is not in App Store Connect for this app."}]', '[]', '{}', '{}', '{}', 'usr_admin', null, null, '2026-08-30T10:01:00.000Z', '2026-08-30T10:01:00.000Z'),
  ('pedit_committed', 'proj_pedit', 'app_ios', 'app_store', 'committed', 'done.csv',
   'store_identifier,display_name,type,duration,group,territory,currency,price,action' || char(13,10) || 'lifetime,,,,,USA,USD,99.99,' || char(13,10) || '',
   '[]', '[]', '{"price_changes":1,"new_products":0,"new_product_prices":0,"unchanged":0,"products":1,"rows":1}', '{}', '{}', 'usr_admin', null, '2026-08-30T10:02:00.000Z', '2026-08-30T10:02:00.000Z', '2026-08-30T10:03:00.000Z'),
  ('pedit_locked', 'proj_pedit', 'app_ios', 'app_store', 'committing', 'locked.csv',
   'store_identifier,display_name,type,duration,group,territory,currency,price,action' || char(13,10) || 'pro_monthly,,,,,USA,USD,11.99,' || char(13,10) || '',
   '[]', '[]', '{"price_changes":1,"new_products":0,"new_product_prices":0,"unchanged":0,"products":1,"rows":1}', '{}', '{}', 'usr_admin', '2026-09-01T12:01:00.000Z', null, '2026-08-30T10:04:00.000Z', '2026-08-30T10:04:00.000Z'),
  ('pedit_failed', 'proj_pedit', 'app_ios', 'app_store', 'failed', 'failed.csv',
   'store_identifier,display_name,type,duration,group,territory,currency,price,action' || char(13,10) || 'pro_monthly,,,,,GBR,GBP,9.99,' || char(13,10) || '',
   '[]', '[]', '{"price_changes":1,"new_products":0,"new_product_prices":0,"unchanged":0,"products":1,"rows":1}', '{}', '{}', 'usr_admin', null, null, '2026-08-30T10:05:00.000Z', '2026-08-30T10:05:00.000Z'),
  ('pedit_commit_play', 'proj_pedit', 'app_play', 'play_store', 'ready', 'play.csv',
   'store_identifier,display_name,type,duration,group,territory,currency,price,action' || char(13,10) || 'play_monthly:monthly-base,,,,,FR,EUR,9.99,' || char(13,10) || '',
   '[]', '[]', '{"price_changes":1,"new_products":0,"new_product_prices":0,"unchanged":0,"products":1,"rows":1}', '{}', '{}', 'usr_admin', null, null, '2026-08-30T10:06:00.000Z', '2026-08-30T10:06:00.000Z'),
  ('pedit_other', 'proj_other', 'app_other', 'app_store', 'ready', 'other.csv',
   'store_identifier,display_name,type,duration,group,territory,currency,price,action' || char(13,10) || 'other,,,,,USA,USD,1,' || char(13,10) || '',
   '[]', '[]', '{}', '{}', '{}', 'usr_outsider', null, null, '2026-08-30T10:07:00.000Z', '2026-08-30T10:07:00.000Z');

insert into product_edit_rows (edit_id, idx, kind, line, store_identifier, territory, currency, old_micros, new_micros, product, status, error, attempts, updated_at) values
  ('pedit_ready', 0, 'price_change', 2, 'pro_monthly', 'USA', 'USD', 9990000, 10990000, null, 'pending', null, 0, '2026-08-30T10:00:00.000Z'),
  ('pedit_committed', 0, 'price_change', 2, 'lifetime', 'USA', 'USD', 99990000, 99990000, null, 'succeeded', null, 1, '2026-08-30T10:03:00.000Z'),
  ('pedit_locked', 0, 'price_change', 2, 'pro_monthly', 'USA', 'USD', 9990000, 11990000, null, 'pending', null, 0, '2026-08-30T10:04:00.000Z'),
  ('pedit_failed', 0, 'price_change', 2, 'pro_monthly', 'GBR', 'GBP', 8990000, 9990000, null, 'failed', 'App Store Connect refused the request.', 1, '2026-08-30T10:05:00.000Z'),
  ('pedit_commit_play', 0, 'price_change', 2, 'play_monthly:monthly-base', 'FR', 'EUR', 8990000, 9990000, null, 'pending', null, 0, '2026-08-30T10:06:00.000Z');

-- Funnels, their events, the Stripe app and its web packages.
insert into web_configs (app_id, project_id, config, created_at, updated_at) values
  ('app_stripe', 'proj_pedit',
   '{"app_name":"Scanner","logo_url":"https://cdn.example/logo.png","terms_url":"https://example/terms","privacy_url":"https://example/privacy","support_email":"help@example","theme":{"background":"#0A0A0A","text":"#FAFAFA","accent":"#F7B500","button_text":"#0A0A0A","corner_radius":0}}',
   '2026-01-04T00:00:00.000Z', '2026-01-04T00:00:00.000Z');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_site', 'proj_pedit', 'web', 'Web plans', 1, null, 'active', '2026-01-04T00:00:00.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkg_monthly', 'ofr_site', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:01.000Z');

insert into package_products (package_id, product_id, eligibility_criteria) values
  ('pkg_monthly', 'prod_web', 'all');

insert into web_products (product_id, project_id, app_id, stripe_product_id, stripe_price_id, amount_minor, currency, interval, interval_count, trial_days, created_at) values
  ('prod_web', 'proj_pedit', 'app_stripe', 'prod_stripe_1', 'price_stripe_1', 699, 'USD', 'month', 1, 7, '2026-01-04T00:00:02.000Z');

insert into discounts (id, project_id, identifier, customer_facing_name, type, percentage, fixed_amounts, duration_mode, time_window, eligibility, product_identifiers, max_redemptions, expires_at, disabled_at, times_redeemed, stripe, created_at, updated_at) values
  ('disc_20', 'proj_pedit', 'SAVE20', 'Save 20%', 'percentage', 20, null, 'one_time', null, 'everyone', null, null, null, null, 0, '{}', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z');

insert into funnels (id, project_id, app_id, name, slug, draft, published, published_at, created_at, updated_at) values
  ('fnl_draft', 'proj_pedit', 'app_stripe', 'Draft funnel', 'draft-funnel',
   '{"theme":{"background":"#FFFFFF","text":"#0A0A0A","accent":"#0A0A0A","button_text":"#FFFFFF","corner_radius":0},"steps":[{"id":"paywall","type":"paywall","title":"Unlock everything","allow_codes":true},{"id":"success","type":"success","title":"You are in","show_redemption":true}]}',
   null, null, '2026-08-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z'),
  ('fnl_bad', 'proj_pedit', 'app_stripe', 'No paywall', 'no-paywall',
   '{"theme":{"background":"#FFFFFF","text":"#0A0A0A","accent":"#0A0A0A","button_text":"#FFFFFF","corner_radius":0},"steps":[{"id":"success","type":"success","title":"You are in"}]}',
   null, null, '2026-08-02T00:00:00.000Z', '2026-08-02T00:00:00.000Z'),
  ('fnl_live', 'proj_pedit', 'app_stripe', 'Live funnel', 'live-funnel',
   '{"theme":{"background":"#FFFFFF","text":"#0A0A0A","accent":"#0A0A0A","button_text":"#FFFFFF","corner_radius":0},"steps":[{"id":"paywall","type":"paywall","title":"Unlock everything","allow_codes":true},{"id":"success","type":"success","title":"You are in","show_redemption":true}]}',
   '{"theme":{"background":"#FFFFFF","text":"#0A0A0A","accent":"#0A0A0A","button_text":"#FFFFFF","corner_radius":0},"steps":[{"id":"paywall","type":"paywall","title":"Unlock everything","allow_codes":true},{"id":"success","type":"success","title":"You are in","show_redemption":true}]}',
   '2026-08-03T00:00:00.000Z', '2026-08-03T00:00:00.000Z', '2026-08-03T00:00:00.000Z');

insert into funnel_events (id, project_id, funnel_id, session_id, type, step_id, step_index, app_user_id, properties, revenue_usd, created_at) values
  ('fev_1', 'proj_pedit', 'fnl_live', 's1', 'funnel_viewed', null, null, null, '{}', null, '2026-08-30T00:00:00.000Z'),
  ('fev_2', 'proj_pedit', 'fnl_live', 's2', 'funnel_viewed', null, null, null, '{}', null, '2026-08-30T00:00:00.000Z'),
  ('fev_3', 'proj_pedit', 'fnl_live', 's3', 'funnel_viewed', null, null, null, '{}', null, '2026-08-31T00:00:00.000Z'),
  ('fev_4', 'proj_pedit', 'fnl_live', 's1', 'step_viewed', 'paywall', 0, null, '{}', null, '2026-08-31T00:00:00.000Z'),
  ('fev_5', 'proj_pedit', 'fnl_live', 's1', 'step_completed', 'paywall', 0, null, '{}', null, '2026-08-31T00:00:00.000Z'),
  ('fev_6', 'proj_pedit', 'fnl_live', 's1', 'checkout_started', 'paywall', 0, null, '{}', null, '2026-08-31T00:00:00.000Z'),
  ('fev_7', 'proj_pedit', 'fnl_live', 's1', 'purchase', null, null, 'user_1', '{}', 9.99, '2026-09-01T00:00:00.000Z'),
  ('fev_8', 'proj_pedit', 'fnl_live', 's1', 'purchase', null, null, 'user_1', '{}', 5.01, '2026-09-01T00:00:00.000Z'),
  ('fev_9', 'proj_pedit', 'fnl_live', 's0', 'funnel_viewed', null, null, null, '{}', null, '2026-01-01T00:00:00.000Z');
