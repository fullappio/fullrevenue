-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/imports_exports.rs`, applied after the schema. Two projects
-- (`proj_mover`, `proj_other`), the auth principals (admin, viewer, an unverified Cloud account,
-- another project's admin), and a small but real archive: an app, products, two customers with
-- aliases and attributes, subscriptions, transactions, a webhook with a signing secret and an
-- event.
--
-- Timestamps are fixed; the test clock is 2026-09-01T12:00:00Z.

insert into users (id, email, name, email_verified_at) values
  ('usr_admin', 'admin@example.com', 'Ada Admin', '2026-01-01T00:00:00.000Z'),
  ('usr_viewer', 'viewer@example.com', 'Vera Viewer', '2026-01-01T00:00:00.000Z'),
  ('usr_developer', 'developer@example.com', 'Dev Developer', '2026-01-01T00:00:00.000Z'),
  ('usr_unverified', 'new@example.com', 'Nina New', null),
  ('usr_other', 'other@example.com', 'Otto Other', '2026-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id) values
  ('proj_mover', 'Mover', 'usr_admin'),
  ('proj_other', 'Other', 'usr_other');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_mover', 'admin'),
  ('usr_viewer', 'proj_mover', 'viewer'),
  ('usr_developer', 'proj_mover', 'developer'),
  ('usr_unverified', 'proj_mover', 'admin'),
  ('usr_other', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_dev', 'usr_developer', '2027-09-30T00:00:00.000Z'),
  ('sess_unverified', 'usr_unverified', '2027-09-30T00:00:00.000Z'),
  ('sess_other', 'usr_other', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_write', 'proj_mover', 'write', '66af0f9cceef98b41f0a64f228c7b3ec58bd00a482981ecb0ac277f7327122bb', 'sk_write_', '["project_configuration:projects:read_write"]'),
  ('key_read', 'proj_mover', 'read', 'bad76b180f01051dc28b05ccc60d1c09742c3bf0a35d74ca04037a36dd1311ef', 'sk_read_', '["project_configuration:projects:read"]'),
  ('key_other', 'proj_other', 'other', 'ef9ce4461acd1c44d96d42b5ac77549e84df30667338ba917423d512827fe473', 'sk_other_', '["*"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_ios', 'proj_mover', 'Mover iOS', 'app_store', 'com.example.mover', 'appl_mover0123456789', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_other0123456789', '{}', '{}', '2026-01-01T00:00:01.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_monthly', 'proj_mover', 'app_ios', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_coins', 'proj_mover', 'app_ios', 'coins_100', 'consumable', '100 coins', null, 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_other', 'proj_other', 'app_other', 'other_monthly', 'subscription', 'Other', 'P1M', 'active', '2026-01-02T00:00:02.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_platform) values
  ('cust_1', 'proj_mover', 'u1', '2026-01-03T00:00:00.000Z', '2026-08-31T12:00:00.000Z', 'iOS'),
  ('cust_2', 'proj_mover', 'u2', '2026-01-04T00:00:00.000Z', '2026-08-30T12:00:00.000Z', 'Android'),
  ('cust_other', 'proj_other', 'uo', '2026-01-05T00:00:00.000Z', '2026-08-29T12:00:00.000Z', 'iOS');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_mover', 'u1', 'cust_1', '2026-01-03T00:00:00.000Z'),
  ('proj_mover', 'u2', 'cust_2', '2026-01-04T00:00:00.000Z'),
  ('proj_other', 'uo', 'cust_other', '2026-01-05T00:00:00.000Z');

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cust_1', '$email', 'ada@example.com', 1770000000000),
  ('cust_2', 'plan', 'pro', 1770000000001);

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, price_amount, price_currency, price_usd, country_code) values
  ('sub_1', 'proj_mover', 'cust_1', 'app_ios', 'app_store', 'orig_1', 'pro_monthly', 0, '2026-01-03T00:00:00.000Z', '2026-01-03T00:00:00.000Z', '2026-10-01T00:00:00.000Z', 9.99, 'USD', 9.99, 'US');

insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier, is_sandbox, purchase_date, store_transaction_id, is_consumable, price_amount, price_currency, price_usd, country_code) values
  ('nonsub_1', 'proj_mover', 'cust_2', 'app_ios', 'app_store', 'coins_100', 0, '2026-02-01T00:00:00.000Z', 'txn_coins', 1, 1.99, 'USD', 1.99, 'FR');

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, revenue_usd, price_amount, price_currency, country_code) values
  ('txn_1', 'proj_mover', 'cust_1', 'app_ios', 'app_store', 'store_txn_1', 'pro_monthly', 'purchase', 0, '2026-01-03T00:00:00.000Z', 9.99, 9.99, 'USD', 'US'),
  ('txn_2', 'proj_mover', 'cust_2', 'app_ios', 'app_store', 'store_txn_2', 'coins_100', 'purchase', 0, '2026-02-01T00:00:00.000Z', 1.99, 1.99, 'USD', 'FR'),
  ('txn_other', 'proj_other', 'cust_other', 'app_other', 'app_store', 'store_txn_other', 'other_monthly', 'purchase', 0, '2026-02-02T00:00:00.000Z', 4.99, 4.99, 'USD', 'US');

insert into webhooks (id, project_id, name, url, signing_secret, environment, event_types, created_at) values
  ('wh_1', 'proj_mover', 'Backend', 'https://hooks.example.com/rd', 'whsec_original_signing_secret', 'both', '["INITIAL_PURCHASE"]', '2026-01-06T00:00:00.000Z'),
  ('wh_other', 'proj_other', 'Other hook', 'https://hooks.example.com/other', 'whsec_other_secret', 'both', null, '2026-01-06T00:00:01.000Z');

insert into events (id, project_id, type, environment, payload, event_timestamp_ms, created_at) values
  ('evt_1', 'proj_mover', 'INITIAL_PURCHASE', 'production', '{"type":"INITIAL_PURCHASE","app_user_id":"u1"}', 1767225600000, '2026-01-03T00:00:00.000Z'),
  ('evt_2', 'proj_mover', 'RENEWAL', 'production', '{"type":"RENEWAL","app_user_id":"u1"}', 1769904000000, '2026-02-01T00:00:00.000Z'),
  ('evt_other', 'proj_other', 'INITIAL_PURCHASE', 'production', '{"type":"INITIAL_PURCHASE","app_user_id":"uo"}', 1767312000000, '2026-01-04T00:00:00.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('entl_pro', 'proj_mover', 'pro', 'Pro access', 'active', '2026-01-07T00:00:00.000Z'),
  ('entl_other', 'proj_other', 'other', 'Other access', 'active', '2026-01-07T00:00:01.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('entl_pro', 'prod_monthly'),
  ('entl_other', 'prod_other');
