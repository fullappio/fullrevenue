-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/paywalls.rs`, applied after the schema. One project (`proj_pw`)
-- with paywalls, transactions, apps, notifications, webhooks, deliveries and SDK versions, plus a
-- second project (`proj_other`) for the 404s and the auth principals.
--
-- The clock of the test is 2026-09-01T12:00:00Z. Timestamps are fixed so every golden assertion is
-- stable; the 24-hour windows are measured from that clock.
--
-- Paywalls (created_at order, which is the list order):
--   pw_published  published only, offering `ofr_default`, revision 2
--   pw_draft      never published, no offering, no name
--   pw_changes    published (revision 1) plus a draft (revision 3, state_declarations) and the
--                 `ofr_winback` offering
--
-- Transactions: 10 in proj_pw (a tie on purchased_at for the `(purchased_at, id)` keyset), 4 sandbox
-- ones, one customer reached through an alias (`user_a_alias`), one promo row without an app.

insert into projects (id, name) values
  ('proj_pw', 'Paywalls'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_member', 'member@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_pw', 'admin'),
  ('usr_viewer', 'proj_pw', 'viewer'),
  ('usr_member', 'proj_pw', 'member'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_member', 'usr_member', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_offering', 'proj_pw', 'offerings', '642f2bbf6c27798708b7a2e69951a646846766fecb0345e52ac88dc54eeb7d8f', 'sk_offering_', '["project_configuration:offerings:read"]'),
  ('key_none', 'proj_pw', 'none', 'e032693c838d40fc35da54a0db2c5c2a76fb434e6c79a4f0ec14c160ce7f0528', 'sk_none_', '[]'),
  ('key_purchases', 'proj_pw', 'purchases', '20c5ad4a169cfca14b4b1b77b1a71fe0ccbc0df93c838045b60e9eb0cb8eb9d8', 'sk_purchases_', '["customer_information:purchases:read"]'),
  ('key_apps', 'proj_pw', 'apps', '9e910a40528a4f5b74ba8d38091c342c7aa230c56a1b39d00baeeba12280e312', 'sk_apps_', '["project_configuration:apps:read"]'),
  ('key_other', 'proj_other', 'other', 'e3f9a8967bb609b715cb37ea2bdde04ed8b9f94a1111a166f900b625898bfecc', 'sk_other_', '["*"]');

-- Apps: an App Store app with a failing notification, a Play app with credentials, the Test Store,
-- a Stripe app known by its sealed-secret hint and a Paddle app without credentials.
insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, last_notification_at, created_at) values
  ('app_ios', 'proj_pw', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_pw_ios_test', '{}', '{}', '2026-08-20T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('app_play', 'proj_pw', 'Scanner Android', 'play_store', 'com.example.scanner', 'goog_pw_play_test', '{"service_account": {"client_email": "pw@example.iam.gserviceaccount.com"}}', '{}', null, '2026-01-01T00:00:01.000Z'),
  ('app_test', 'proj_pw', 'Test Store', 'test_store', null, 'test_pw_store_test', '{}', '{}', null, '2026-01-01T00:00:02.000Z'),
  ('app_stripe', 'proj_pw', 'Web (Stripe)', 'stripe', null, 'strp_pw_test', '{}', '{"stripe_secret_key": "rk_live_1234"}', null, '2026-01-01T00:00:03.000Z'),
  ('app_paddle', 'proj_pw', 'Web (Paddle)', 'paddle', null, 'pdl_pw_test', '{}', '{}', null, '2026-01-01T00:00:04.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_other_pw_test', '{}', '{}', null, '2026-01-01T00:00:05.000Z');

-- Store notifications: a success then a newer failure (failing), a rejected request inside the
-- 24-hour window and one outside it, and a processed notification for the Stripe app.
insert into store_notifications (id, project_id, app_id, store, type, error, rejected, created_at, body) values
  ('notif_ok', 'proj_pw', 'app_ios', 'apple', 'DID_RENEW', null, 0, '2026-08-20T00:00:00.000Z', '{}'),
  ('notif_fail', 'proj_pw', 'app_ios', 'apple', 'DID_RENEW', 'Bundle ID mismatch', 0, '2026-08-31T00:00:00.000Z', '{}'),
  ('notif_rejected_old', 'proj_pw', 'app_ios', 'apple', 'DID_RENEW', 'Invalid signature', 1, '2026-07-01T00:00:00.000Z', '{}'),
  ('notif_rejected_new', 'proj_pw', 'app_ios', 'apple', 'DID_RENEW', 'Invalid signature', 1, '2026-08-31T18:00:00.000Z', '{}'),
  ('notif_stripe', 'proj_pw', 'app_stripe', 'stripe', 'INITIAL_PURCHASE', null, 0, '2026-08-30T12:00:00.000Z', '{}');

insert into events (id, project_id, type, environment, payload, event_timestamp_ms) values
  ('evt_1', 'proj_pw', 'INITIAL_PURCHASE', 'production', '{"event": {}}', 1788000000000),
  ('evt_2', 'proj_pw', 'RENEWAL', 'production', '{"event": {}}', 1788000000001),
  ('evt_3', 'proj_pw', 'RENEWAL', 'production', '{"event": {}}', 1788000000002),
  ('evt_4', 'proj_pw', 'RENEWAL', 'production', '{"event": {}}', 1788000000003),
  ('evt_5', 'proj_pw', 'RENEWAL', 'production', '{"event": {}}', 1788000000004);

-- Webhooks: one healthy endpoint, one failing (last attempted delivery is still being sent) and one
-- whose only failed delivery is outside the 24-hour window.
insert into webhooks (id, project_id, name, url, signing_secret, created_at) values
  ('wh_ok', 'proj_pw', 'Prod hook', 'https://example.com/hooks/ok', 'whsec_ok', '2026-01-02T00:00:00.000Z'),
  ('wh_bad', 'proj_pw', 'Failing hook', 'https://hooks.example.com/fail?x=1', 'whsec_bad', '2026-01-02T00:00:01.000Z'),
  ('wh_old', 'proj_pw', 'Old failure', 'https://example.com/hooks/old', 'whsec_old', '2026-01-02T00:00:02.000Z');

insert into webhook_deliveries (id, webhook_id, event_id, status, attempts, next_attempt_at, response_status, last_error, created_at) values
  ('del_ok', 'wh_ok', 'evt_1', 'delivered', 1, '2026-09-01T10:00:00.000Z', 200, null, '2026-09-01T10:00:00.000Z'),
  ('del_failed', 'wh_bad', 'evt_2', 'failed', 3, '2026-09-01T11:00:00.000Z', 500, 'HTTP 500', '2026-09-01T09:00:00.000Z'),
  ('del_sending', 'wh_bad', 'evt_3', 'sending', 2, '2026-09-01T11:05:00.000Z', null, 'timeout', '2026-09-01T11:00:00.000Z'),
  ('del_pending', 'wh_bad', 'evt_4', 'pending', 0, '2026-09-01T12:00:00.000Z', null, null, '2026-09-01T11:30:00.000Z'),
  ('del_old', 'wh_old', 'evt_5', 'failed', 1, '2026-08-30T00:00:00.000Z', 500, 'HTTP 500', '2026-08-30T00:00:00.000Z');

-- SDK builds and the customers last seen with each, for `sdk_versions`.
insert into sdk_versions (project_id, app_id, platform, platform_flavor, platform_flavor_version, sdk_version,
                          last_platform_version, last_app_version, last_app_build, last_bundle_id, last_app_user_id,
                          first_seen_at, last_seen_at) values
  ('proj_pw', 'app_ios', 'iOS', 'native', '', '5.92.0', '18.0', '3.4.1', '341', 'com.example.scanner', 'user_a', '2026-08-01T00:00:00.000Z', '2026-09-01T10:00:00.000Z'),
  ('proj_pw', '', 'android', 'flutter', '3.24.0', '10.24.0', null, null, null, null, null, '2026-08-02T00:00:00.000Z', '2026-09-01T09:00:00.000Z'),
  ('proj_pw', 'app_test', 'web', 'flutter', '', '1.0.0', null, null, null, null, null, '2026-08-03T00:00:00.000Z', '2026-08-31T09:00:00.000Z'),
  ('proj_pw', 'app_ios', 'iOS', 'native', '', '4.0.0', null, null, null, null, null, '2026-07-01T00:00:00.000Z', '2026-08-30T00:00:00.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_platform, last_seen_sdk_flavor, last_seen_sdk_version) values
  ('cus_a', 'proj_pw', 'user_a', '2026-07-01T00:00:00.000Z', '2026-09-01T10:00:00.000Z', 'iOS', null, '5.92.0'),
  ('cus_b', 'proj_pw', 'user_b', '2026-08-01T00:00:00.000Z', '2026-09-01T09:00:00.000Z', 'iOS', 'native', '5.92.0'),
  ('cus_c', 'proj_pw', 'user_c', '2026-08-10T00:00:00.000Z', '2026-09-01T08:00:00.000Z', 'android', 'flutter', '10.24.0'),
  ('cus_d', 'proj_pw', 'user_d', '2026-08-11T00:00:00.000Z', '2026-09-01T07:00:00.000Z', 'iOS', 'native', '5.92.0'),
  ('cus_old', 'proj_pw', 'user_old', '2026-05-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z', 'iOS', 'native', '5.92.0'),
  ('cus_null', 'proj_pw', 'user_null', '2026-08-30T00:00:00.000Z', '2026-09-01T06:00:00.000Z', null, null, null),
  ('cus_other', 'proj_other', 'user_other', '2026-08-01T00:00:00.000Z', '2026-09-01T00:00:00.000Z', 'android', 'native', '9.0.0');

insert into customer_aliases (project_id, app_user_id, customer_id) values
  ('proj_pw', 'user_a', 'cus_a'),
  ('proj_pw', 'user_a_alias', 'cus_a'),
  ('proj_pw', 'user_b', 'cus_b'),
  ('proj_pw', 'user_c', 'cus_c'),
  ('proj_pw', 'user_d', 'cus_d'),
  ('proj_pw', 'user_old', 'cus_old'),
  ('proj_pw', 'user_null', 'cus_null'),
  ('proj_other', 'user_other', 'cus_other');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_default', 'proj_pw', 'default', 'Standard plans', 1, '{"tier": "pro"}', 'active', '2026-01-01T00:00:00.000Z'),
  ('ofr_winback', 'proj_pw', 'winback', 'Win-back 50% off', 0, null, 'active', '2026-01-01T00:00:01.000Z'),
  ('ofr_other', 'proj_other', 'other', 'Other', 0, null, 'active', '2026-01-01T00:00:02.000Z');

insert into paywalls (id, project_id, name, offering_id, automatically_scale_font_size, revision, draft, published, published_at, created_at) values
  ('pw_published', 'proj_pw', 'Published only', 'ofr_default', 1, 2,
   null,
   '{"revision": 2, "components_config": {"stack": {"type": "stack", "children": ["title"]}}, "components_localizations": {"en_US": {"title": "Go Pro"}}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   '2026-02-01T00:00:00.000Z', '2026-01-10T00:00:00.000Z'),
  ('pw_draft', 'proj_pw', null, null, 1, 1,
   '{"revision": 1, "components_config": {}, "components_localizations": {}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   null, null, '2026-01-11T00:00:00.000Z'),
  ('pw_changes', 'proj_pw', 'Published with changes', 'ofr_winback', 0, 3,
   '{"revision": 3, "components_config": {"stack": {"type": "stack", "children": []}}, "components_localizations": {"en_US": {"title": "Half price"}, "fr_FR": {"title": "Moitié prix"}}, "default_locale": "en_US", "automatically_scale_font_size": false, "state_declarations": {"selected": "annual"}, "exit_offers": {"enabled": true}}',
   '{"revision": 1, "components_config": {}, "components_localizations": {}, "default_locale": "en_US", "automatically_scale_font_size": false}',
   '2026-03-01T00:00:00.000Z', '2026-01-12T00:00:00.000Z'),
  ('pw_other', 'proj_other', 'Other paywall', null, 1, 1,
   '{"revision": 1, "components_config": {}, "components_localizations": {}, "default_locale": "en_US", "automatically_scale_font_size": true}',
   null, null, '2026-01-13T00:00:00.000Z');

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code) values
  ('txn_a1', 'proj_pw', 'cus_a', 'app_ios', 'app_store', '2001', 'pro_monthly', 'purchase', 0,
   '2026-08-30T10:00:00.000Z', '2026-09-30T10:00:00.000Z', 9.99, 9.99, 'USD', 'US'),
  ('txn_a2', 'proj_pw', 'cus_a', 'app_ios', 'app_store', '2002', 'pro_monthly', 'renewal', 0,
   '2026-09-01T09:00:00.000Z', '2026-10-01T09:00:00.000Z', 9.99, 9.99, 'USD', null),
  ('txn_b1', 'proj_pw', 'cus_b', 'app_test', 'test_store', 'test_1', 'pro_monthly', 'purchase', 1,
   '2026-09-01T08:00:00.000Z', '2026-10-01T08:00:00.000Z', 4.99, 4.99, 'EUR', 'FR'),
  ('txn_b2', 'proj_pw', 'cus_b', 'app_test', 'test_store', 'test_2', 'pro_monthly', 'refund', 1,
   '2026-09-01T08:30:00.000Z', null, -4.99, null, null, null),
  ('txn_c1', 'proj_pw', 'cus_c', 'app_play', 'play_store', 'gpa.1', 'pro:monthly', 'purchase', 0,
   '2026-08-31T10:00:00.000Z', '2026-09-30T10:00:00.000Z', 3.5, 3.5, 'USD', 'BR'),
  ('txn_d1', 'proj_pw', 'cus_d', 'app_ios', 'app_store', '2003', 'pro_monthly', 'trial', 0,
   '2026-08-25T10:00:00.000Z', '2026-09-01T10:00:00.000Z', 0, 0, 'USD', 'GB'),
  ('txn_d2', 'proj_pw', 'cus_d', null, 'promotional', 'promo_1', 'rc_promo_pro_monthly', 'purchase', 0,
   '2026-08-20T10:00:00.000Z', '2026-09-19T10:00:00.000Z', 0, null, null, null),
  ('txn_e1', 'proj_pw', 'cus_a', 'app_ios', 'app_store', '2004', 'lifetime', 'one_time', 0,
   '2026-07-01T10:00:00.000Z', null, 49.99, 49.99, 'USD', 'US'),
  ('txn_tie_b', 'proj_pw', 'cus_c', 'app_play', 'play_store', 'gpa.2', 'pro:monthly', 'renewal', 0,
   '2026-08-15T00:00:00.000Z', null, 3.5, 3.5, 'USD', 'BR'),
  ('txn_tie_a', 'proj_pw', 'cus_c', 'app_play', 'play_store', 'gpa.3', 'pro:monthly', 'renewal', 0,
   '2026-08-15T00:00:00.000Z', null, 3.5, 3.5, 'USD', 'BR'),
  ('txn_other', 'proj_other', 'cus_other', 'app_other', 'play_store', 'gpa.other', 'pro:monthly', 'purchase', 0,
   '2026-09-01T09:00:00.000Z', null, 3.5, 3.5, 'USD', 'US');
