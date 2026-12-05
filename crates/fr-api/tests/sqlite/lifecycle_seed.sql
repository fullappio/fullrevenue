-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for the lifecycle block's tests (`crates/fr-api/src/lifecycle_tests.rs`).
-- Fixed clock: 2026-09-01T12:00:00Z.

insert into projects (id, name) values
  ('proj_life', 'Lifecycle'),
  ('proj_life_other', 'Other');

insert into users (id, email, name, created_at) values
  ('usr_life_admin', 'owner@life.test', 'Olivia Owner', '2026-01-01T00:00:00.000Z'),
  ('usr_life_viewer', 'viewer@life.test', 'Vic Viewer', '2026-01-02T00:00:00.000Z'),
  ('usr_life_member', 'member@life.test', 'Max Member', '2026-01-03T00:00:00.000Z'),
  ('usr_life_outsider', 'out@life.test', 'Out Sider', '2026-01-04T00:00:00.000Z');

insert into memberships (user_id, project_id, role) values
  ('usr_life_admin', 'proj_life', 'admin'),
  ('usr_life_viewer', 'proj_life', 'viewer'),
  ('usr_life_member', 'proj_life', 'member'),
  ('usr_life_outsider', 'proj_life_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_life_admin', 'usr_life_admin', '2099-01-01T00:00:00.000Z'),
  ('sess_life_viewer', 'usr_life_viewer', '2099-01-01T00:00:00.000Z'),
  ('sess_life_member', 'usr_life_member', '2099-01-01T00:00:00.000Z'),
  ('sess_life_outsider', 'usr_life_outsider', '2099-01-01T00:00:00.000Z'),
  ('sess_life_expired', 'usr_life_admin', '2020-01-01T00:00:00.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_life_read', 'proj_life', 'read', '33795cd7166629adf5668174429c1dfbdebf83a6c2e99345571153ce8c983518', 'sk_lr_', '["project_configuration:projects:read", "project_configuration:apps:read", "customer_information:customers:read", "customer_information:subscriptions:read", "customer_information:purchases:read"]'),
  ('key_life_write', 'proj_life', 'write', '5e354ac4d5c532d40b4bffc9bfe43114e71af3ced0bf6b461221cd61564a6ae2', 'sk_lw_', '["*"]'),
  ('key_life_other', 'proj_life_other', 'other', 'ebaec8e30be5626e5beb5a82365612cc56397f9f43f692f345a72196120e7480', 'sk_lo_', '["*"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials) values
  ('app_life_ios', 'proj_life', 'Life iOS', 'app_store', 'com.life.ios', 'appl_life_ios', '{"app_apple_id": 123456789}'),
  ('app_life_keyed', 'proj_life', 'Life iOS keyed', 'app_store', 'com.life.keyed', 'appl_life_keyed', '{"app_apple_id": 987654321, "private_key": "-----BEGIN PRIVATE KEY-----x"}'),
  ('app_life_android', 'proj_life', 'Life Android', 'play_store', 'com.life.android', 'goog_life_android', '{}'),
  ('app_life_other', 'proj_life_other', 'Other iOS', 'app_store', 'com.other.ios', 'appl_other_ios', '{}');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country, last_seen_platform, last_seen_app_version) values
  ('cus_life_ana', 'proj_life', 'ana', '2026-05-01T00:00:00.000Z', '2026-08-31T10:00:00.000Z', 'us', 'iOS', '1.4.0'),
  ('cus_life_ben', 'proj_life', 'ben', '2026-04-01T00:00:00.000Z', '2026-08-20T10:00:00.000Z', 'de', 'Android', '2.1.0'),
  ('cus_life_cara', 'proj_life', 'cara', '2026-07-01T00:00:00.000Z', '2026-08-30T10:00:00.000Z', 'fr', 'iOS', '1.4.0');

insert into customer_aliases (project_id, app_user_id, customer_id) values
  ('proj_life', 'ana', 'cus_life_ana'),
  ('proj_life', '$RCAnonymousID:ana-anon', 'cus_life_ana'),
  ('proj_life', 'ben', 'cus_life_ben'),
  ('proj_life', 'cara', 'cus_life_cara');

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_life_ana', '$email', 'ana@example.com', 1756000000000),
  ('cus_life_ana', '$displayName', 'Ana A', 1756000000000),
  ('cus_life_ben', '$email', 'ben@example.com', 1756000000000),
  ('cus_life_cara', '$email', 'cara@example.com', 1756000000000);

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, price_usd) values
  ('sub_life_ana', 'proj_life', 'cus_life_ana', 'app_life_ios', 'app_store', 'subkey_ana', 'life_pro_monthly', 0, '2026-08-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', '2026-09-15T00:00:00.000Z', 'normal', 4.99),
  ('sub_life_ben', 'proj_life', 'cus_life_ben', 'app_life_android', 'play_store', 'subkey_ben', 'life_pro_monthly', 0, '2026-04-01T00:00:00.000Z', '2026-04-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', 'normal', 4.99);

insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier, store_transaction_id, purchase_date, price_usd) values
  ('one_life_ana', 'proj_life', 'cus_life_ana', 'app_life_ios', 'app_store', 'life_lifetime', 'txn_one_ana', '2026-06-01T00:00:00.000Z', 19.99);

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, revenue_usd) values
  ('txn_life_ana_1', 'proj_life', 'cus_life_ana', 'app_life_ios', 'app_store', 'txn_ana_1', 'life_pro_monthly', 'purchase', 0, '2026-08-01T00:00:00.000Z', 4.99),
  ('txn_life_ana_2', 'proj_life', 'cus_life_ana', 'app_life_ios', 'app_store', 'txn_ana_2', 'life_lifetime', 'one_time', 0, '2026-06-01T00:00:00.000Z', 19.99),
  ('txn_life_ana_sandbox', 'proj_life', 'cus_life_ana', 'app_life_ios', 'app_store', 'txn_ana_sb', 'life_pro_monthly', 'purchase', 1, '2026-07-01T00:00:00.000Z', 4.99),
  ('txn_life_ben_1', 'proj_life', 'cus_life_ben', 'app_life_android', 'play_store', 'txn_ben_1', 'life_pro_monthly', 'purchase', 0, '2026-04-01T00:00:00.000Z', 4.99);

insert into support_tickets (id, project_id, app_id, customer_id, app_user_id, customer_email, description, status, created_at, closed_at) values
  ('tkt_life_1', 'proj_life', 'app_life_ios', 'cus_life_ana', 'ana', 'ana@example.com', 'Cannot restore', 'open', '2026-08-30T09:00:00.000Z', null),
  ('tkt_life_2', 'proj_life', 'app_life_ios', 'cus_life_ana', 'ana', 'ana@example.com', 'Refund please', 'open', '2026-08-31T09:00:00.000Z', null),
  ('tkt_life_3', 'proj_life', 'app_life_ios', null, 'cara', 'cara@example.com', 'Closed already', 'closed', '2026-08-01T09:00:00.000Z', '2026-08-02T09:00:00.000Z');

insert into retention_offers (id, project_id, trigger, name, title, subtitle, store, product_mapping, active, created_at) values
  ('rto_life_cancel', 'proj_life', 'cancel', 'Keep 50%', 'Stay with 50% off', 'A year at half price.', 'app_store', '{"life_pro_monthly": "offer_50"}', 1, '2026-07-01T00:00:00.000Z');

insert into refund_policies (id, project_id, name, template, rules, preference, position, created_at) values
  ('rfp_life', 'proj_life', 'iOS within 7 days', 'first_purchase_date', '{"groups":[{"conditions":[{"field":"platform","operator":"isAnyOf","value":"ios"}]}]}', 'prefer_refund', 0, '2026-07-01T00:00:00.000Z');

insert into refund_requests (id, project_id, app_id, customer_id, app_user_id, store, is_sandbox, transaction_id, product_id, amount_usd, reason, requested_at, policy_id, policy_name, preference, consumption_status, outcome, outcome_at) values
  ('rfq_life_1', 'proj_life', 'app_life_ios', 'cus_life_ana', 'ana', 'app_store', 0, 'txn_req_1', 'life_pro_monthly', 4.99, 'Accidental', '2026-08-20T00:00:00.000Z', 'rfp_life', 'iOS within 7 days', 'prefer_refund', 'sent', 'approved', '2026-08-21T00:00:00.000Z'),
  ('rfq_life_2', 'proj_life', 'app_life_ios', 'cus_life_ana', 'ana', 'app_store', 0, 'txn_req_2', 'life_pro_monthly', 4.99, 'Accidental', '2026-08-22T00:00:00.000Z', null, 'Default policy', 'do_not_respond', 'skipped', 'declined', '2026-08-23T00:00:00.000Z'),
  ('rfq_life_3', 'proj_life', 'app_life_ios', 'cus_life_ana', 'ana', 'app_store', 0, 'txn_req_3', 'life_pro_monthly', 4.99, 'Accidental', '2026-08-24T00:00:00.000Z', null, 'Default policy', 'do_not_respond', 'pending', 'pending', null),
  ('rfq_life_sb', 'proj_life', 'app_life_ios', 'cus_life_ana', 'ana', 'app_store', 1, 'txn_req_sb', 'life_pro_monthly', 4.99, 'Sandbox', '2026-08-25T00:00:00.000Z', null, 'Default policy', 'do_not_respond', 'pending', 'pending', null);

insert into recovery_cases (id, project_id, customer_id, subscription_id, app_id, store, store_key, product_id, is_sandbox, status, detected_at, at_risk_usd, next_step_at, token, center_token) values
  ('rcv_life_open', 'proj_life', 'cus_life_ben', 'sub_life_ben', 'app_life_android', 'play_store', 'subkey_ben', 'life_pro_monthly', 0, 'open', '2026-08-25T00:00:00.000Z', 4.99, '2026-09-01T00:00:00.000Z', 'rcvtoken_open_123456', 'center_open_123456'),
  ('rcv_life_recovered', 'proj_life', 'cus_life_ana', 'sub_life_ana', 'app_life_ios', 'app_store', 'subkey_ana', 'life_pro_monthly', 0, 'recovered', '2026-08-01T00:00:00.000Z', 4.99, null, 'rcvtoken_rec_1234567', 'center_rec_1234567');

update recovery_cases set resolved_at = '2026-08-15T00:00:00.000Z', recovered_usd = 4.99, attributed = 1, first_sent_at = '2026-08-02T00:00:00.000Z' where id = 'rcv_life_recovered';

insert into recovery_messages (id, case_id, project_id, step, channel, email, sent_at) values
  ('rcm_life_1', 'rcv_life_recovered', 'proj_life', 0, 'email', 'ana@example.com', '2026-08-02T00:00:00.000Z');

insert into winback_campaigns (id, project_id, name, status, audience, email, offer, send_hour_utc, track_opens, created_at) values
  ('wbc_life', 'proj_life', 'Come back', 'active',
   '{"churned_min_days":3,"churned_max_days":60,"product_ids":[],"stores":[],"audience_id":null}',
   '{"subject":"We miss you","heading":"Come back to Life","body":"Your offer is waiting.","button_label":"See offer","sender_name":null,"link_base":"https://dash.test"}',
   '{"type":"store"}', 16, 0, '2026-07-01T00:00:00.000Z');

insert into winback_sends (id, campaign_id, project_id, customer_id, email, token, offer_url, sent_at) values
  ('wbs_life_old', 'wbc_life', 'proj_life', 'cus_life_cara', 'cara@example.com', 'oldsendtoken123456', 'https://apps.apple.com/account/subscriptions', '2026-08-10T00:00:00.000Z');

update subscriptions set billing_issues_detected_at = '2026-08-25T00:00:00.000Z' where id = 'sub_life_ben';
