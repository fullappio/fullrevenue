-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/stripe_notifications.rs`: one project with the Stripe apps
-- and catalog the notification routes are exercised against, the customer a hosted checkout names,
-- and one connected account with its app.
--
-- T0 is 2026-09-01T12:00:00Z (1788264000000), the Stripe fixture's first purchase.

insert into projects (id, name) values ('proj_stripe', 'Stripe notifications');

insert into apps (id, project_id, name, type, public_key, credentials, secret_hints, created_at) values
  ('app_stripe', 'proj_stripe', 'Web', 'stripe', 'strp_stripe_key',
   '{"track_new_purchases": true}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_notrack', 'proj_stripe', 'No tracking', 'stripe', 'strp_notrack_key',
   '{"stripe_secret_key": "rk_test_51TestOnlyRevenueDotFakeKey000000000000000000", "stripe_webhook_secret": "whsec_testonlyrevenuedotsigningsecret0000"}', '{}', '2026-01-01T00:00:01.000Z'),
  ('app_nosecret', 'proj_stripe', 'No secret', 'stripe', 'strp_nosecret_key',
   '{"stripe_secret_key": "rk_test_51TestOnlyRevenueDotFakeKey000000000000000000"}', '{}', '2026-01-01T00:00:02.000Z'),
  ('app_sealed', 'proj_stripe', 'Sealed', 'stripe', 'strp_sealed_key',
   '{}', '{"stripe_webhook_secret": "set"}', '2026-01-01T00:00:03.000Z'),
  ('app_flag', 'proj_stripe', 'Connected by flag', 'stripe', 'strp_flag_key',
   '{"stripe_connected": true}', '{}', '2026-01-01T00:00:04.000Z'),
  ('app_connect', 'proj_stripe', 'Connected', 'stripe', 'strp_connect_key',
   '{"stripe_secret_key": "rk_test_51TestOnlyRevenueDotFakeKey000000000000000000", "stripe_webhook_secret": "whsec_testonlyrevenuedotsigningsecret0000", "stripe_connect_mode": "test"}',
   '{"stripe_connect_account_id": "acct_…Abc1"}', '2026-01-01T00:00:05.000Z'),
  ('app_test', 'proj_stripe', 'Test Store', 'test_store', 'test_store_key', '{}', '{}', '2026-01-01T00:00:06.000Z');

-- `app_stripe`'s key and webhook secret live only in `apps.secrets`, sealed by the TypeScript service
-- under key A of `fr-secrets/vectors/vectors.json` (see `tests/vectors/app_secrets_ts.json`). The
-- route must open them to verify a signature and call the fake Stripe API, so the whole suite below
-- proves the unsealing.
update apps set
  secrets = 'v1:648aa5c5:/2tMlyH0jJjc/M82:2V8AOesg+PgolGURv8jX/4NPNbAI9FZoO4WRAyLGbyW5pX53g8hw3q8UNNGzcoQ8/FmT5fI6H1B+v0lJvxYLBti6FBdd7w+KjrebzM214bbGVZ9Z0tJn2UFYNNsmsQ9k1sJlq4ksm+0+rEtBV4hcXtERIjGEN8/WXNN2P/UIqqCYXt0J5Vr6koCvporFfVbLq+UIljbI6TALEgXtgztPQBOGWShthv1HCvtGk0/mB7amKo8+VXSD4f7N+PCdVSlB6szSdSWsiulymZWlhxjAAfwTr2Cvuu+JikMebgvT1SKvIHWnNV+RsbwK3tGv9fJmw1HvhBKWsV4kLVlsW5twxIgt7WNAXTKH2leCtk1nFjHyFqlTNEdhokfq/36J9PZzm8HD4EC4T3U8XLCl4dUQvqDwtejMA6v9450e4DuwdiKxKg0QrrNFo2l0QH3Be3mzmfJbIKWfa+5YZFuPr0ahvI5Fw4QMa657ZDa8zSvEDD11TUaxxNCwLiM7QQkhi8RcjMilCLOzQS4jo9MmRwQnwdkb/C+sHc7HClQXB+IuNW8CEnis0ocMYKrILTmFT3Q4pbQ7zH/rjvGFzBj+N7P3ioNgqf0mnnefYVxvjoxVgdYfvrbxhsgOoI9/TsfB0ymM3aNBdnV9NwZb3LJFLspbpx2lecZzJ4nWSfSbUYahRts5tmAFTtI85DCqCTkzR2RTEsy44nybjAe/4NkQ7K+25XhtKNbPTycibuCdQKejYmHhFPHwV2i8LbMpCKuuVZJmr5hsHbQhTujhirHbWkSIPgxmyymRML5rzfBeQKxKX/WhIxh7Ip1P51II5RxE4f8RwwFFVZILmOvO3UPOpQ236QFP72pL6UHhswJyb67cfkr7C/PbO6xGkZHN0W+VbI9nVoSgU+xfGoVZEF5sgpQs/jRiB3980hxJHf0HeJlbSUKx3v9yFa5CXvFlGCci22FjiZe8thlVntwEeAuTgeQt5yHIoyubjbHJzgM55CreqWQhi3Wp03eCx3G2KLITLv6aH2cdSbh7BnRKAv6Mksa6QDsBhAyTHgZUNocG70IEEpOQfW80UGOOCgrewkXQa0VwiNVR0G93W8vMevgRHa8Pd21iIBF5lCPR4aSvF7L57KkecEOjuPZhEH1uBxYR2BPWerT4V2ADV0HTNcRagAnXNx4UilxdMX1O6YOmrMDAZlVEFXVxbSlH1qBfKWH3Dh1Np2yAKUEawHUi2Zs+/QCK/TxKTtnIhVAPPOzAw372HK7fzUFsa6G5+JCBd4vltBwFZVW0swOxEDMMtAP7Fm0ub1Jl2oy4UuuYj2y9THRCcJsQAZabEMTwnvgmHn8=',
  secret_hints = '{"stripe_secret_key": "rk_test_…0000", "stripe_webhook_secret": "set"}'
  where id = 'app_stripe';

-- `app_sealed` carries a real sealed value made with a key this server does not have (key id f849d673,
-- key B of fr-secrets/vectors): opening it fails, so the route answers 500 and Stripe retries.
update apps set secrets = 'v1:f849d673:AAECAwQFBgcICQoL:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA='
  where id = 'app_sealed';

insert into stripe_connections (app_id, project_id, status, method, mode, account_hash, connected_at, updated_at) values
  ('app_connect', 'proj_stripe', 'connected', 'oauth', 'test', '85f9c58c0ec587eb04cbed2c2c6a172bdf04a672ce578ac1df0814519d69ae2a', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, duration, created_at) values
  ('prod_monthly', 'proj_stripe', 'app_stripe', 'prod_ProMonthly', 'subscription', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('prod_lifetime', 'proj_stripe', 'app_stripe', 'prod_Lifetime', 'non_consumable', null, '2026-01-02T00:00:01.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_stripe', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'prod_monthly');

insert into offerings (id, project_id, lookup_key, display_name, is_current, created_at) values
  ('offering_pro', 'proj_stripe', 'pro', 'Pro', 1, '2026-01-04T00:00:00.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cus_web', 'proj_stripe', 'web_user_1', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z'),
  ('cus_web7', 'proj_stripe', 'web_user_7', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_stripe', 'web_user_1', 'cus_web', '2026-09-01T12:00:00.000Z'),
  ('proj_stripe', 'web_user_7', 'cus_web7', '2026-09-01T12:00:00.000Z');

insert into web_checkouts (id, project_id, app_id, source_type, offering_id, product_id, app_user_id,
  anonymous, email, stripe_session_id, status, attributes, created_at) values
  ('wco_1', 'proj_stripe', 'app_stripe', 'purchase_link', 'offering_pro', 'prod_monthly', 'web_user_7',
   0, 'buyer@example.com', 'cs_web', 'created', '{"$email": "buyer@example.com"}', '2026-09-01T11:00:00.000Z');
