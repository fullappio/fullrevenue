-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/src/lifecycle_public_tests.rs`, applied after
-- `tests/sqlite/web_checkout_seed.sql` (the hosted-page fixture it reuses) and the schema.
--
-- Clock: 2026-09-01T12:00:00Z, like every other fixture here.
--
-- Projects:
--   proj_life   "Life App"   recovery cases and win-back sends of every shape
--   proj_silent "Silent"     no Intercom connection (the 404)
--
-- Recovery cases of proj_life:
--   rcv_open       App Store, open, never emailed nor clicked
--   rcv_play       Play Store, open (the store redirect with the bundle id)
--   rcv_test       Test Store, open (the page, not a redirect)
--   rcv_recovered  recovered (the "payment went through" page)
--   rcv_lost       lost, Stripe (the expired link)
--   rcv_stripe     Stripe, open, with an `$email` attribute (the "we'll email you" page)
--
-- Win-back sends of proj_life: wbs_fresh (untouched), wbs_done (opened, clicked,
-- unsubscribed), and an expired offer is not a thing here (the token either matches or is 404).

insert into projects (id, name, recovery_settings) values
  ('proj_life', 'Life App', '{"enabled": true, "sender_name": "Life Support", "steps": [{"day": 0, "subject": "Your payment for {app} did not go through", "heading": "Update your payment method", "body": "Please update it.", "button_label": "Update payment"}]}'),
  ('proj_silent', 'Silent', null);

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_life_ios', 'proj_life', 'Life iOS', 'app_store', 'com.life.app', 'appl_life_ios', '{}', '{}', '2026-01-02T00:00:00.000Z'),
  ('app_life_play', 'proj_life', 'Life Android', 'play_store', 'com.life.app.android', 'goog_life_play', '{}', '{}', '2026-01-02T00:00:00.000Z'),
  ('app_life_stripe', 'proj_life', 'Life Web', 'stripe', null, 'strp_life_web', '{"stripe_secret_key": "rk_test_51LifeFakeKey000000000000000000"}', '{}', '2026-01-02T00:00:00.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country) values
  ('cus_life_1', 'proj_life', 'ana', '2026-01-10T00:00:00.000Z', '2026-08-20T00:00:00.000Z', 'fr'),
  ('cus_life_2', 'proj_life', 'ben', '2026-02-10T00:00:00.000Z', '2026-08-25T00:00:00.000Z', 'us'),
  ('cus_life_3', 'proj_life', 'cara', '2026-03-10T00:00:00.000Z', '2026-08-26T00:00:00.000Z', null);

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_life', 'ana', 'cus_life_1', '2026-01-10T00:00:00.000Z'),
  ('proj_life', '$RCAnonymousID:ana', 'cus_life_1', '2026-01-11T00:00:00.000Z'),
  ('proj_life', 'ben', 'cus_life_2', '2026-02-10T00:00:00.000Z'),
  ('proj_life', 'cara', 'cus_life_3', '2026-03-10T00:00:00.000Z');

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_life_1', '$email', 'ana@example.com', 1768003200000),
  ('cus_life_2', '$email', 'ben@example.com', 1770681600000),
  ('cus_life_3', '$email', 'Cara@Example.com', 1773100800000);

insert into recovery_cases (id, project_id, customer_id, app_id, store, store_key, product_id, is_sandbox, status, detected_at, email, token, center_token, created_at, updated_at) values
  ('rcv_open', 'proj_life', 'cus_life_1', 'app_life_ios', 'app_store', '2000000000000001', 'com.life.pro.monthly', 0, 'open', '2026-08-30T00:00:00.000Z', 'ana@example.com', 'recovery_open_token_0001', 'center_open_token_0000001', '2026-08-30T00:00:00.000Z', '2026-08-30T00:00:00.000Z'),
  ('rcv_play', 'proj_life', 'cus_life_2', 'app_life_play', 'play_store', 'GPA.0000-0000-0000-00001', 'com.life.pro:monthly', 0, 'open', '2026-08-30T00:00:00.000Z', 'ben@example.com', 'recovery_play_token_0002', 'center_play_token_0000002', '2026-08-30T00:00:00.000Z', '2026-08-30T00:00:00.000Z'),
  ('rcv_test', 'proj_life', 'cus_life_3', 'app_life_ios', 'test_store', 'test-1', 'pro.monthly', 1, 'open', '2026-08-30T00:00:00.000Z', null, 'recovery_test_token_0003', 'center_test_token_0000003', '2026-08-30T00:00:00.000Z', '2026-08-30T00:00:00.000Z'),
  ('rcv_recovered', 'proj_life', 'cus_life_1', 'app_life_ios', 'app_store', '2000000000000009', 'com.life.pro.monthly', 0, 'recovered', '2026-08-01T00:00:00.000Z', 'ana@example.com', 'recovery_recovered_token_04', 'center_recovered_token_004', '2026-08-01T00:00:00.000Z', '2026-08-02T00:00:00.000Z'),
  ('rcv_lost', 'proj_life', 'cus_life_2', 'app_life_stripe', 'stripe', 'sub_lost', 'price_monthly', 0, 'lost', '2026-07-01T00:00:00.000Z', 'ben@example.com', 'recovery_lost_token_000005', 'center_lost_token_0000005', '2026-07-01T00:00:00.000Z', '2026-07-31T00:00:00.000Z'),
  ('rcv_stripe', 'proj_life', 'cus_life_1', 'app_life_stripe', 'stripe', 'sub_open', 'price_monthly', 0, 'open', '2026-08-30T00:00:00.000Z', null, 'recovery_stripe_token_0006', 'center_stripe_token_000006', '2026-08-30T00:00:00.000Z', '2026-08-30T00:00:00.000Z');

-- One-time portal links: `portal_live_token_0000001` works, `portal_done_token_0000002` was
-- already spent, `portal_stale_token_000003` expired an hour ago. The columns hold SHA-256 hex,
-- exactly like `portalLink`.
insert into recovery_portal_links (id, case_id, project_id, token_hash, email, expires_at, used_at, created_at) values
  ('rpl_live', 'rcv_test', 'proj_life', '901ad0008558e7dd69eefd98516d798ed52d1e81c8431b3e59ce8e49cdd2f09a', 'cara@example.com', '2026-09-01T12:30:00.000Z', null, '2026-09-01T11:55:00.000Z'),
  ('rpl_done', 'rcv_test', 'proj_life', '84e44c68434396371161a3690f1e48e9bd87968666159cfdd36e66850733a62d', 'cara@example.com', '2026-09-01T12:30:00.000Z', '2026-09-01T11:50:00.000Z', '2026-09-01T11:20:00.000Z'),
  ('rpl_stale', 'rcv_test', 'proj_life', 'dd2802c564e632200d46f57d7f3b5b65f88535f4ca49676b33733e6bb72e9cee', 'cara@example.com', '2026-09-01T11:00:00.000Z', null, '2026-09-01T10:30:00.000Z');

insert into winback_campaigns (id, project_id, name, status, audience, email, offer, track_opens) values
  ('wbc_life', 'proj_life', 'Come back', 'active',
   '{"churned_min_days": 3, "churned_max_days": 60, "product_ids": [], "stores": [], "audience_id": null}',
   '{"subject": "We miss you", "heading": "Come back", "body": "Here is an offer.", "button_label": "See it"}',
   '{"type": "url", "url": "https://life.example/winback"}',
   1);

insert into winback_sends (id, campaign_id, project_id, customer_id, email, token, offer_url, sent_at, opened_at, clicked_at, unsubscribed_at) values
  ('wbs_fresh', 'wbc_life', 'proj_life', 'cus_life_2', 'ben@example.com', 'winback_fresh_token_00001', 'https://life.example/offer?utm=winback', '2026-08-31T00:00:00.000Z', null, null, null),
  ('wbs_done', 'wbc_life', 'proj_life', 'cus_life_1', 'ana@example.com', 'winback_done_token_000002', 'https://life.example/offer', '2026-08-31T00:00:00.000Z', '2026-08-31T01:00:00.000Z', '2026-08-31T01:01:00.000Z', '2026-08-31T02:00:00.000Z');

-- The Intercom Inbox app of proj_life: the client secret is stored the way a server without an
-- encryption key writes it (`plain:` plus the base64 of the JSON map), which `unseal` opens.
insert into integrations (id, project_id, kind, name, enabled, environment, secrets, created_at, updated_at) values
  ('int_intercom', 'proj_life', 'intercom_inbox', 'Intercom', 1, 'production',
   'plain:eyJjbGllbnRfc2VjcmV0IjoiaW50ZXJjb20tdGVzdC1zZWNyZXQifQ==', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z');

insert into integrations (id, project_id, kind, name, enabled, environment, secrets, created_at, updated_at) values
  ('int_intercom_off', 'proj_silent', 'intercom_inbox', 'Intercom', 0, 'production',
   'plain:eyJjbGllbnRfc2VjcmV0Ijoib2ZmLXNlY3JldCJ9', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z');
