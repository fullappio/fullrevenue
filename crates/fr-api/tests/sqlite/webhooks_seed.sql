-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/webhooks.rs`, applied after the schema.
--
-- One project (`proj_hooks`) with three webhooks (enabled, paused with an event filter, and one
-- without deliveries), every delivery status the API shows (pending, sending, delivered, failed,
-- held), two deliveries sharing a `created_at` so the id tie-break is exercised, every paywall
-- event type boundary, and a second project (`proj_other`) for the cross-project 404s. Two apps
-- with distinct creation dates let a test event prove which app `queueTestDelivery` picks (the
-- project's oldest) and which store it stamps (`APP_STORE` for the App Store app).
--
-- Timestamps are fixed so every golden assertion is stable. The request clock of the Rust test is
-- 2026-09-01T12:00:00Z. Delivery dates are fixed in 2031 so the TypeScript e2e server's tick (which
-- prunes attempt details 30 days after `created_at`) never rewrites the fixture during the
-- differential; pending and sending deliveries are due in 2031-02 so no tick sends them.

insert into projects (id, name) values
  ('proj_hooks', 'Webhooks'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_hooks_admin', 'hooks-admin@example.com'),
  ('usr_hooks_viewer', 'hooks-viewer@example.com'),
  ('usr_hooks_dev', 'hooks-dev@example.com'),
  ('usr_hooks_member', 'hooks-member@example.com'),
  ('usr_hooks_outsider', 'hooks-outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_hooks_admin', 'proj_hooks', 'admin'),
  ('usr_hooks_viewer', 'proj_hooks', 'viewer'),
  ('usr_hooks_dev', 'proj_hooks', 'developer'),
  ('usr_hooks_member', 'proj_hooks', 'member'),
  ('usr_hooks_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_hooks_admin', 'usr_hooks_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_hooks_viewer', 'usr_hooks_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_hooks_dev', 'usr_hooks_dev', '2027-09-30T00:00:00.000Z'),
  ('sess_hooks_member', 'usr_hooks_member', '2027-09-30T00:00:00.000Z'),
  ('sess_hooks_outsider', 'usr_hooks_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_hooks_expired', 'usr_hooks_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_hooks_read', 'proj_hooks', 'read', '66639b552f8991134882f060516faba788dbe07ab2fcadd97f2c9d94116ccb21', 'sk_hooks_read_', '["project_configuration:integrations:read"]'),
  ('key_hooks_write', 'proj_hooks', 'write', 'ccc0f1666ef0e56ef856b240720e1ed4c9b1fa450b2653f290761c80ec15b0ee', 'sk_hooks_write_', '["project_configuration:integrations:read_write"]'),
  ('key_hooks_all', 'proj_hooks', 'all', 'a35e7ecb45dfb202d9116e2ac5bd17baa6d03319079460a3ba402ac36e2624e5', 'sk_hooks_all_', '["*"]'),
  ('key_hooks_none', 'proj_hooks', 'none', 'c1bc28201fc6173d427ac63d25f745dc75326aa1c4f4726931bec730e0374f64', 'sk_hooks_none_', '[]'),
  ('key_hooks_other', 'proj_other', 'other', '518fba7a495773c11a54591bf5c4ce6e2c17e84d0b29f11876904f0a7249f36e', 'sk_hooks_other_', '["*"]');

insert into apps (id, project_id, name, type, public_key, credentials, secret_hints, created_at) values
  ('app_hooks_old', 'proj_hooks', 'Older app', 'app_store', 'appl_hooksold012345', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_hooks', 'proj_hooks', 'Webhooks app', 'test_store', 'appl_hooks0123456789', '{}', '{}', '2026-01-02T00:00:00.000Z');

insert into webhooks (id, project_id, name, url, authorization_header, signing_secret, environment, app_id, event_types, enabled, created_at) values
  ('wh_alpha', 'proj_hooks', 'Alpha hook', 'https://example.com/hooks/alpha', 'Bearer abc123', 'whsec_alpha_secret', 'both', null, null, 1, '2026-02-01T00:00:00.000Z'),
  ('wh_beta', 'proj_hooks', 'Beta hook', 'https://example.com/hooks/beta', 'Basic dXNlcjpwYXNz', 'whsec_beta_secret', 'sandbox', null, '["INITIAL_PURCHASE","PAYWALL_IMPRESSION"]', 0, '2026-02-01T00:00:01.000Z'),
  ('wh_gamma', 'proj_hooks', 'Gamma hook', 'https://example.com/hooks/gamma', null, 'whsec_gamma_secret', 'production', null, '[]', 1, '2026-02-01T00:00:02.000Z'),
  ('wh_other', 'proj_other', 'Other hook', 'https://example.com/hooks/other', null, 'whsec_other_secret', 'both', null, null, 1, '2026-02-01T00:00:03.000Z');

insert into events (id, project_id, customer_id, type, environment, app_id, payload, event_timestamp_ms, created_at) values
  ('evt_01', 'proj_hooks', null, 'INITIAL_PURCHASE', 'production', null,
   '{"api_version":"1.0","event":{"id":"evt_01","type":"INITIAL_PURCHASE","event_timestamp_ms":1770000000000,"app_id":null,"app_user_id":"user_1","original_app_user_id":"user_1","aliases":["user_1"],"product_id":"pro_monthly","period_type":"NORMAL","purchased_at_ms":1770000000000,"expiration_at_ms":1772592000000,"environment":"PRODUCTION","entitlement_id":"pro","entitlement_ids":["pro"],"presented_offering_id":null,"transaction_id":"txn_1","original_transaction_id":"txn_1","is_family_share":false,"country_code":"US","currency":"USD","price":9.99,"price_in_purchased_currency":9.99,"subscriber_attributes":{},"store":"APP_STORE","takehome_percentage":0.7,"tax_percentage":0,"commission_percentage":0.3,"offer_code":null}}',
   1770000000000, '2026-02-02T00:00:00.000Z'),
  ('evt_02', 'proj_hooks', null, 'RENEWAL', 'production', null,
   '{"api_version":"1.0","event":{"id":"evt_02","type":"RENEWAL","event_timestamp_ms":1772592000000,"app_user_id":"user_1","product_id":"pro_monthly","store":"APP_STORE","price":9.99,"currency":"USD","environment":"PRODUCTION","subscriber_attributes":{"$email":"a:b,c@example.com"}}}',
   1772592000000, '2026-02-03T00:00:00.000Z'),
  ('evt_03', 'proj_hooks', null, 'PAYWALL_IMPRESSION', 'production', null,
   '{"api_version":"1.0","event":{"id":"evt_03","type":"PAYWALL_IMPRESSION","event_timestamp_ms":1772600000000,"app_user_id":"user_1","paywall_id":"pw_default","offering_id":"ofrng_default","store":"APP_STORE","environment":"PRODUCTION"}}',
   1772600000000, '2026-02-04T00:00:00.000Z'),
  ('evt_04', 'proj_hooks', null, 'TEST', 'sandbox', null,
   '{"api_version":"1.0","event":{"id":"evt_04","type":"TEST","event_timestamp_ms":1772700000000,"app_user_id":"user_2","environment":"SANDBOX"}}',
   1772700000000, '2026-02-05T00:00:00.000Z'),
  ('evt_05', 'proj_hooks', null, 'INITIAL_PURCHASE', 'sandbox', null,
   '{"api_version":"1.0","event":{"id":"evt_05","type":"INITIAL_PURCHASE","event_timestamp_ms":1772800000000,"app_user_id":"user_2","product_id":"pro_monthly","store":"APP_STORE","price":9.99,"environment":"SANDBOX"}}',
   1772800000000, '2026-02-06T00:00:00.000Z'),
  ('evt_06', 'proj_hooks', null, 'CANCELLATION', 'production', null,
   '{"api_version":"1.0","event":{"id":"evt_06","type":"CANCELLATION","event_timestamp_ms":1772900000000,"app_user_id":"user_1","product_id":"pro_monthly","store":"APP_STORE","environment":"PRODUCTION"}}',
   1772900000000, '2026-02-06T00:00:00.000Z'),
  ('evt_other', 'proj_other', null, 'INITIAL_PURCHASE', 'production', null,
   '{"api_version":"1.0","event":{"id":"evt_other","type":"INITIAL_PURCHASE","event_timestamp_ms":1773000000000,"app_user_id":"other_1","environment":"PRODUCTION"}}',
   1773000000000, '2026-02-09T00:00:00.000Z');

insert into webhook_deliveries (id, webhook_id, event_id, status, attempts, next_attempt_at, response_status, response_ms, last_error, attempt_log, created_at) values
  ('dlv_01', 'wh_alpha', 'evt_01', 'delivered', 1, '2031-01-05T00:00:00.000Z', 200, 120, null,
   '[{"at":1925337605000,"status":200,"ms":120,"error":null,"response_body":"ok","signature":"t=1925337605,v1=aaaa"}]', '2031-01-05T00:00:00.000Z'),
  ('dlv_02', 'wh_alpha', 'evt_02', 'failed', 6, '2031-01-06T00:00:00.000Z', 500, 300, 'HTTP 500',
   '[{"at":1925424005000,"status":500,"ms":300,"error":"HTTP 500","response_body":"boom","signature":"t=1925424005,v1=bbbb"},{"at":1925424065000,"status":502,"ms":310,"error":"HTTP 502","response_body":"upstream","signature":"t=1925424065,v1=cccc"}]', '2031-01-06T00:00:00.000Z'),
  ('dlv_03', 'wh_alpha', 'evt_03', 'pending', 1, '2031-02-01T00:00:00.000Z', null, null, null, '[]', '2031-01-07T00:00:00.000Z'),
  ('dlv_04', 'wh_alpha', 'evt_04', 'sending', 2, '2031-02-01T00:00:01.000Z', null, null, 'connect ECONNREFUSED',
   '[{"at":1925596805000,"status":null,"ms":null,"error":"connect ECONNREFUSED","response_body":null,"signature":null}]', '2031-01-08T00:00:00.000Z'),
  ('dlv_05', 'wh_alpha', 'evt_05', 'held', 0, '2031-01-09T00:00:00.000Z', null, null, 'Held: the project owner has no plan. Start Pro to send it.', '[]', '2031-01-09T00:00:00.000Z'),
  ('dlv_06', 'wh_alpha', 'evt_06', 'delivered', 1, '2031-01-09T00:00:00.000Z', 200, 42, null,
   '[{"at":1925683205000,"status":200,"ms":42,"error":null,"response_body":"","signature":"t=1925683205,v1=dddd"}]', '2031-01-09T00:00:00.000Z'),
  ('dlv_b1', 'wh_beta', 'evt_03', 'pending', 1, '2031-02-01T01:00:00.000Z', null, null, null, '[]', '2031-01-10T00:00:00.000Z'),
  ('dlv_b2', 'wh_beta', 'evt_02', 'delivered', 1, '2031-01-10T00:00:00.000Z', 200, 30, null,
   '[{"at":1925769605000,"status":200,"ms":30,"error":null,"response_body":"ok","signature":"t=1925769605,v1=eeee"}]', '2031-01-10T00:00:00.000Z'),
  ('dlv_other', 'wh_other', 'evt_other', 'delivered', 1, '2031-01-11T00:00:00.000Z', 200, 10, null,
   '[{"at":1925856005000,"status":200,"ms":10,"error":null,"response_body":"ok","signature":"t=1925856005,v1=ffff"}]', '2031-01-11T00:00:00.000Z');
