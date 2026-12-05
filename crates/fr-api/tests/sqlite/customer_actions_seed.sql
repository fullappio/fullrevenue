-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/customer_actions.rs`, applied after the schema. One project
-- (`proj_act`) with the customers, subscriptions, purchases and currencies the action routes touch,
-- an App Store app for the management URLs and a Google Play app with a plain service account so
-- the fake Play gateway is reached, plus a second project (`proj_other`) for the 404s and the auth
-- principals.
--
-- The clock of the test is 2026-09-01T12:00:00Z.

insert into projects (id, name, transfer_behavior) values
  ('proj_act', 'Actions', 'transfer'),
  ('proj_other', 'Other', 'transfer');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_act', 'admin'),
  ('usr_viewer', 'proj_act', 'viewer'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_writer', 'proj_act', 'writer', '9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08', 'sk_writer_', '["*"]'),
  ('key_reader', 'proj_act', 'reader', '60303ae22b998861bce3b28f33eec1be758a213c86c93c076dbe9f558c11c752', 'sk_reader_', '["customer_information:customers:read"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_ios', 'proj_act', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_0123456789abcdee', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_play', 'proj_act', 'Scanner Android', 'play_store', 'com.example.scanner', 'goog_0123456789abcdee',
   '{"service_account": {"client_email": "play-bot@example.iam.gserviceaccount.com", "private_key": "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----\n"}}',
   '{}', '2026-01-01T00:00:01.000Z'),
  ('app_test', 'proj_act', 'Test Store', 'test_store', null, 'test_abc123def457', '{}', '{}', '2026-01-01T00:00:02.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_other012345678a', '{}', '{}', '2026-01-01T00:00:03.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_monthly', 'proj_act', 'app_ios', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_lifetime', 'proj_act', 'app_ios', 'lifetime', 'non_consumable', 'Lifetime', null, 'active', '2026-01-02T00:00:02.000Z'),
  ('prod_test', 'proj_act', 'app_test', 'test_monthly', 'subscription', 'Test Monthly', 'P1M', 'active', '2026-01-02T00:00:04.000Z'),
  ('prod_test_one', 'proj_act', 'app_test', 'test_gems', 'consumable', 'Gems', null, 'active', '2026-01-02T00:00:05.000Z'),
  ('prod_other', 'proj_other', 'app_other', 'other_monthly', 'subscription', 'Other Monthly', 'P1M', 'active', '2026-01-02T00:00:06.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('entl_pro', 'proj_act', 'pro', 'Pro access', 'active', '2026-01-03T00:00:00.000Z'),
  ('entl_premium', 'proj_act', 'premium', 'Premium forever', 'active', '2026-01-03T00:00:01.000Z'),
  ('entl_other', 'proj_other', 'other', 'Other access', 'active', '2026-01-03T00:00:02.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('entl_pro', 'prod_monthly'),
  ('entl_pro', 'prod_test'),
  ('entl_premium', 'prod_lifetime');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofrng_default', 'proj_act', 'default', 'Standard', 1, null, 'active', '2026-01-04T00:00:00.000Z'),
  ('ofrng_other', 'proj_other', 'other', 'Other offer', 1, null, 'active', '2026-01-04T00:00:01.000Z');

insert into virtual_currencies (project_id, code, name, description, state, product_grants, created_at) values
  ('proj_act', 'credits', 'Credits', 'Spend them in the app', 'active', '[]', '2026-01-05T00:00:00.000Z'),
  ('proj_act', 'gems', 'Gems', null, 'active', '[]', '2026-01-05T00:00:01.000Z');

-- user_paid: two active production subscriptions (App Store, Google Play) with transactions, one
-- one-time purchase, an alias, an attribute, an event and a currency balance.
-- user_trial: an App Store trial with a win-back offer.
-- user_free: no purchase, one attribute.
-- user_target: the transfer's destination.
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_platform, offering_override_id) values
  ('cust_paid', 'proj_act', 'user_paid', '2026-01-10T00:00:00.000Z', '2026-02-01T00:00:00.000Z', 'ios', null),
  ('cust_trial', 'proj_act', 'user_trial', '2026-01-11T00:00:00.000Z', '2026-02-02T00:00:00.000Z', 'ios', null),
  ('cust_free', 'proj_act', 'user_free', '2026-01-12T00:00:00.000Z', '2026-02-03T00:00:00.000Z', 'android', null),
  ('cust_target', 'proj_act', 'user_target', '2026-01-13T00:00:00.000Z', '2026-02-04T00:00:00.000Z', 'ios', null),
  ('cust_other', 'proj_other', 'user_other', '2026-01-14T00:00:00.000Z', '2026-02-05T00:00:00.000Z', 'ios', null);

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_act', 'user_paid', 'cust_paid', '2026-01-10T00:00:00.000Z'),
  ('proj_act', 'anon_paid', 'cust_paid', '2026-01-10T01:00:00.000Z'),
  ('proj_act', 'user_trial', 'cust_trial', '2026-01-11T00:00:00.000Z'),
  ('proj_act', 'user_free', 'cust_free', '2026-01-12T00:00:00.000Z'),
  ('proj_act', 'user_target', 'cust_target', '2026-01-13T00:00:00.000Z'),
  ('proj_other', 'user_other', 'cust_other', '2026-01-14T00:00:00.000Z');

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cust_paid', '$email', 'paid@example.com', 1),
  ('cust_paid', 'plan', 'gold', 2),
  ('cust_paid', 'gone', null, 3),
  ('cust_free', '$email', 'free@example.com', 4);

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox, purchase_date,
  original_purchase_date, expires_date, period_type, ownership_type, store_transaction_id, original_transaction_id,
  price_amount, price_currency, price_usd, country_code, updated_at, eligible_win_back_offer_ids, win_back_offers_at) values
  ('sub_ios', 'proj_act', 'cust_paid', 'app_ios', 'app_store', 'ios_chain', 'pro_monthly', 0,
   '2026-02-01T00:00:00.000Z', '2026-01-10T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 'normal', 'PURCHASED', 'ios_tx_1', 'ios_chain',
   4.99, 'USD', 4.99, 'US', '2026-02-01T00:00:00.000Z', null, null),
  ('sub_play', 'proj_act', 'cust_paid', 'app_play', 'play_store', 'play_token', 'pro_monthly', 0,
   '2026-02-01T00:00:00.000Z', '2026-01-10T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 'normal', 'PURCHASED', 'GPA.1111-2222-3333-44444', 'play_token',
   4.99, 'USD', 4.99, 'US', '2026-02-01T00:00:00.000Z', null, null),
  ('sub_trial', 'proj_act', 'cust_trial', 'app_ios', 'app_store', 'ios_trial_chain', 'pro_monthly', 0,
   '2026-02-10T00:00:00.000Z', '2026-02-10T00:00:00.000Z', '2026-02-17T00:00:00.000Z', 'trial', 'PURCHASED', 'ios_tx_trial', 'ios_trial_chain',
   null, null, null, 'US', '2026-02-10T00:00:00.000Z', '["winback_1"]', '2026-02-11T00:00:00.000Z');

insert into non_subscriptions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, is_sandbox,
  purchase_date, is_consumable, price_amount, price_currency, price_usd, country_code) values
  ('pur_lifetime', 'proj_act', 'cust_paid', 'app_ios', 'app_store', 'ios_tx_2', 'lifetime', 0,
   '2026-01-20T00:00:00.000Z', 0, 19.99, 'USD', 19.99, 'US'),
  ('pur_play', 'proj_act', 'cust_paid', 'app_play', 'play_store', 'GPA.9999-8888-7777-66666', 'lifetime', 0,
   '2026-01-21T00:00:00.000Z', 0, 19.99, 'USD', 19.99, 'US');

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
  purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code, created_at) values
  ('txn_ios', 'proj_act', 'cust_paid', 'app_ios', 'app_store', 'ios_tx_1', 'pro_monthly', 'purchase', 0,
   '2026-02-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 4.99, 4.99, 'USD', 'US', '2026-02-01T00:00:00.000Z'),
  ('txn_play', 'proj_act', 'cust_paid', 'app_play', 'play_store', 'GPA.1111-2222-3333-44444', 'pro_monthly', 'purchase', 0,
   '2026-02-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 4.99, 4.99, 'USD', 'US', '2026-02-01T00:00:00.000Z'),
  ('txn_lifetime', 'proj_act', 'cust_paid', 'app_ios', 'app_store', 'ios_tx_2', 'lifetime', 'one_time', 0,
   '2026-01-20T00:00:00.000Z', null, 19.99, 19.99, 'USD', 'US', '2026-01-20T00:00:00.000Z');

insert into events (id, project_id, customer_id, type, environment, app_id, payload, event_timestamp_ms, created_at) values
  ('EVT_PAID_1', 'proj_act', 'cust_paid', 'INITIAL_PURCHASE', 'PRODUCTION', 'app_ios',
   '{"event": {"type": "INITIAL_PURCHASE", "id": "EVT_PAID_1"}, "producer": "FullRevenue"}', 1770000000000, '2026-02-01T00:00:00.000Z'),
  ('EVT_PAID_2', 'proj_act', 'cust_paid', 'PAYWALL_IMPRESSION', 'PRODUCTION', 'app_ios',
   '{"event": {"type": "PAYWALL_IMPRESSION", "id": "EVT_PAID_2"}}', 1770000001000, '2026-02-01T00:00:01.000Z');

insert into virtual_currency_balances (customer_id, code, balance) values
  ('cust_paid', 'credits', 5);

insert into subscriber_tokens (hash, project_id, app_id, app_user_id, expires_at, created_at) values
  ('hash_paid', 'proj_act', 'app_ios', 'user_paid', '2027-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');
