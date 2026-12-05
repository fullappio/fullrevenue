-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/billing_oauth_connect.rs`, applied after the schema. The fixed
-- clock is 2026-09-01T12:00:00Z.
--
-- One project (`proj_1`) owned by `usr_admin` with a viewer, two Stripe apps and one App Store app;
-- the dashboard sessions; one registered OAuth client; an OAuth code is created by the test itself.
-- Billing accounts and usage rows are inserted per scenario by the test (each user is isolated).

insert into users (id, email, name, email_verified_at, plan) values
  ('usr_admin',      'admin@example.com',    'Admin',    '2026-01-01T00:00:00.000Z', 'none'),
  ('usr_viewer',     'viewer@example.com',   'Viewer',   '2026-01-01T00:00:00.000Z', 'none'),
  ('usr_billing',    'billing@example.com',  'Billing',  '2026-01-01T00:00:00.000Z', 'pro'),
  ('usr_checkout',   'checkout@example.com', 'Checkout', '2026-01-01T00:00:00.000Z', 'none'),
  ('usr_enterprise', 'ent@example.com',      'Ent',      '2026-01-01T00:00:00.000Z', 'enterprise'),
  ('usr_paused',     'paused@example.com',   'Paused',   '2026-01-01T00:00:00.000Z', 'none'),
  ('usr_identity',   'identity@example.com', 'Identity', '2026-01-01T00:00:00.000Z', 'none');

insert into projects (id, name, owner_user_id, auth_settings) values
  ('proj_1', 'Project One', 'usr_admin', '{"enabled":true,"allow_anonymous":true}'),
  ('proj_checkout', 'Checkout project', 'usr_checkout', '{"enabled":true}');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_1', 'admin'),
  ('usr_viewer', 'proj_1', 'viewer'),
  ('usr_billing', 'proj_1', 'admin'),
  ('usr_checkout', 'proj_1', 'admin'),
  ('usr_enterprise', 'proj_1', 'admin'),
  ('usr_paused', 'proj_1', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_billing', 'usr_billing', '2027-09-30T00:00:00.000Z'),
  ('sess_checkout', 'usr_checkout', '2027-09-30T00:00:00.000Z'),
  ('sess_enterprise', 'usr_enterprise', '2027-09-30T00:00:00.000Z'),
  ('sess_paused', 'usr_paused', '2027-09-30T00:00:00.000Z'),
  ('sess_identity', 'usr_identity', '2027-09-30T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_connect', 'proj_1', 'Web', 'stripe', null, 'rc_pub_connect', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_link',    'proj_1', 'Web two', 'stripe', null, 'rc_pub_link', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_apple',   'proj_1', 'iOS', 'app_store', 'com.example.app', 'rc_pub_apple', '{}', '{}', '2026-01-01T00:00:00.000Z');

insert into oauth_clients (id, name, redirect_uris, created_at) values
  ('oac_test', 'Claude', '["https://claude.ai/api/mcp/auth_callback"]', '2026-01-01T00:00:00.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cust_1', 'proj_1', 'buyer', '2026-08-01T00:00:00.000Z', '2026-09-01T00:00:00.000Z'),
  ('cust_checkout', 'proj_checkout', 'buyer2', '2026-09-01T00:00:00.000Z', '2026-09-01T00:00:00.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_1', 'buyer', 'cust_1', '2026-08-01T00:00:00.000Z'),
  ('proj_checkout', 'buyer2', 'cust_checkout', '2026-09-01T00:00:00.000Z');

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, revenue_usd, price_amount, price_currency, country_code) values
  ('txn_1', 'proj_1', 'cust_1', 'app_connect', 'stripe', 'ch_1', 'prod_1', 'purchase', 0, '2026-08-15T10:00:00.000Z', 100, 100, 'usd', 'US'),
  ('txn_sandbox', 'proj_1', 'cust_1', 'app_connect', 'stripe', 'ch_2', 'prod_1', 'purchase', 1, '2026-08-15T11:00:00.000Z', 50, 50, 'usd', 'US'),
  ('txn_outside', 'proj_1', 'cust_1', 'app_connect', 'stripe', 'ch_3', 'prod_1', 'purchase', 0, '2026-07-01T10:00:00.000Z', 999, 999, 'usd', 'US'),
  ('txn_sep', 'proj_checkout', 'cust_checkout', 'app_connect', 'stripe', 'ch_4', 'prod_1', 'purchase', 0, '2026-09-01T09:00:00.000Z', 20000, 20000, 'usd', 'US');

insert into identity_sessions (id, project_id, app_id, app_user_id, method, refresh_hash, expires_at, created_at) values
  ('ses_refresh', 'proj_1', 'app_connect', '$RCAnonymousID:test', 'anonymous',
   'b7e4b0a5b4ff4a8b9e9c3a4e4d4f2c5e1a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d',
   '2026-10-01T00:00:00.000Z', '2026-09-01T00:00:00.000Z');
