-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/integrations_auth.rs`, applied after the schema.
--
-- Two projects (`proj_int`, `proj_int_other`); one user per role plus an outsider; the sessions the
-- dashboard sends; a Test Store and a Stripe app; an entitlement, a customer with an alias, an
-- attribute and a virtual-currency balance; two Auth providers with one identity link.
--
-- Fixed clock: 2026-09-01T12:00:00Z.

insert into projects (id, name) values
  ('proj_int', 'Integrations'),
  ('proj_int_other', 'Other');

insert into users (id, email, email_verified_at) values
  ('usr_int_admin', 'admin@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_int_dev', 'developer@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_int_viewer', 'viewer@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_int_member', 'member@example.com', '2026-01-01T00:00:00.000Z'),
  ('usr_int_outsider', 'outsider@example.com', '2026-01-01T00:00:00.000Z');

insert into memberships (user_id, project_id, role) values
  ('usr_int_admin', 'proj_int', 'admin'),
  ('usr_int_dev', 'proj_int', 'developer'),
  ('usr_int_viewer', 'proj_int', 'viewer'),
  ('usr_int_member', 'proj_int', 'member'),
  ('usr_int_outsider', 'proj_int_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_int_admin', 'usr_int_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_int_dev', 'usr_int_dev', '2027-09-30T00:00:00.000Z'),
  ('sess_int_viewer', 'usr_int_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_int_member', 'usr_int_member', '2027-09-30T00:00:00.000Z'),
  ('sess_int_outsider', 'usr_int_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_int_expired', 'usr_int_admin', '2026-09-01T11:59:59.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_int_test', 'proj_int', 'Scanner Test', 'test_store', null, 'test_int000000000001', '{}', '{}', '2026-02-01T00:00:00.000Z'),
  ('app_int_stripe', 'proj_int', 'Scanner Web', 'stripe', null, 'strp_int000000000002', '{"stripe_account_id":"acct_1"}', '{}', '2026-02-01T00:00:01.000Z'),
  ('app_int_other', 'proj_int_other', 'Other', 'test_store', null, 'test_int000000000003', '{}', '{}', '2026-02-01T00:00:02.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('ent_int_pro', 'proj_int', 'pro', 'Pro', 'active', '2026-02-02T00:00:00.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cus_int_one', 'proj_int', 'buyer-1', '2026-03-01T00:00:00.000Z', '2026-03-02T00:00:00.000Z'),
  ('cus_int_two', 'proj_int', 'buyer-2', '2026-03-01T00:00:01.000Z', '2026-03-02T00:00:01.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_int', 'buyer-1', 'cus_int_one', '2026-03-01T00:00:00.000Z'),
  ('proj_int', 'buyer-1-old', 'cus_int_one', '2026-03-01T00:00:00.000Z'),
  ('proj_int', 'buyer-2', 'cus_int_two', '2026-03-01T00:00:01.000Z');

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_int_one', 'email', 'buyer@example.com', 1770000000000);

insert into virtual_currencies (project_id, code, name, description, state, created_at) values
  ('proj_int', 'gems', 'Gems', 'Shiny', 'active', '2026-02-03T00:00:00.000Z');

insert into virtual_currency_balances (customer_id, code, balance) values
  ('cus_int_one', 'gems', 40);

insert into auth_providers (id, project_id, kind, name, issuer, audiences, jwks_url, firebase_project_id, app_user_id_claim, app_user_id_prefix, enabled, created_at, updated_at) values
  ('idp_int_firebase', 'proj_int', 'firebase', 'Firebase (scanner-1a2b3)', 'https://securetoken.google.com/scanner-1a2b3', '["scanner-1a2b3"]', null, 'scanner-1a2b3', 'sub', '', 1, '2026-04-01T00:00:00.000Z', '2026-04-02T00:00:00.000Z'),
  ('idp_int_oidc', 'proj_int', 'oidc', 'issuer.example', 'https://issuer.example', '["client-1"]', 'https://issuer.example/.well-known/jwks.json', null, 'sub', '', 1, '2026-04-01T00:00:01.000Z', '2026-04-02T00:00:01.000Z');

insert into identity_links (project_id, provider_id, subject, app_user_id, logins, last_login_at, created_at) values
  ('proj_int', 'idp_int_oidc', 'sub-1', 'buyer-1', 3, '2026-05-02T00:00:00.000Z', '2026-05-01T00:00:00.000Z'),
  ('proj_int', 'idp_int_oidc', 'sub-2', 'buyer-2', 1, '2026-05-01T00:00:00.000Z', '2026-05-01T00:00:00.000Z');

insert into identity_sessions (id, project_id, app_id, app_user_id, provider_id, subject, method, refresh_hash, expires_at, created_at) values
  ('idsess_int_one', 'proj_int', 'app_int_test', 'buyer-1', 'idp_int_oidc', 'sub-1', 'sso', 'hash-1', '2027-01-01T00:00:00.000Z', '2026-05-01T00:00:00.000Z');
