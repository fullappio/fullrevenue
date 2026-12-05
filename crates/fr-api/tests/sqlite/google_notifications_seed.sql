-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/google_notifications.rs`: one project with the Play apps
-- the notification route is exercised against, the catalog the Play payloads map through, a
-- customer that already owns a chain and one that owns a one-time purchase.
--
-- T0 is 2026-09-01T12:00:00Z (1788264000000), the Google fixture's first purchase.

insert into projects (id, name) values ('proj_google', 'Google notifications');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, created_at) values
  ('app_play', 'proj_google', 'Scanner Android', 'play_store', 'com.example.scanner', 'goog_play_key',
   '{"track_new_purchases": true}',
   '2026-01-01T00:00:00.000Z'),
  ('app_notrack', 'proj_google', 'No tracking', 'play_store', 'com.example.scanner', 'goog_notrack_key',
   '{"service_account": {"client_email": "rd@scanner.iam.gserviceaccount.com", "private_key": "test-key"}}',
   '2026-01-01T00:00:01.000Z'),
  ('app_oidc', 'proj_google', 'OIDC', 'play_store', 'com.example.scanner', 'goog_oidc_key',
   '{"service_account": {"client_email": "rd@scanner.iam.gserviceaccount.com", "private_key": "test-key"}, "pubsub_audience": "https://api.example.com/v1/notifications/google/app_oidc", "pubsub_service_account": "pubsub@scanner.iam.gserviceaccount.com"}',
   '2026-01-01T00:00:02.000Z'),
  ('app_burst', 'proj_google', 'Burst', 'play_store', 'com.example.burst', 'goog_burst_key',
   '{"service_account": {"client_email": "rd@scanner.iam.gserviceaccount.com", "private_key": "test-key"}}',
   '2026-01-01T00:00:03.000Z'),
  ('app_test', 'proj_google', 'Test Store', 'test_store', null, 'test_google_key', '{}',
   '2026-01-01T00:00:04.000Z');

-- `app_play`'s service account lives only in `apps.secrets`, sealed by the TypeScript service under
-- key A of `fr-secrets/vectors/vectors.json` (see `tests/vectors/app_secrets_ts.json`). The route must
-- open it to call the fake Play API, so every Play assertion below proves the unsealing.
update apps set
  secrets = 'v1:648aa5c5:/2tMlyH0jJjc/M82:2V8AOesg+PgolGURv8jX/4NPNbAI9FZoO4WRAyLGbyW5pX53g8hw3q8UNNGzcoQ8/FmT5fI6H1B+v0lJvxYLBti6FBdd7w+KjrebzM214bbGVZ9Z0tJn2UFYNNsmsQ9k1sJlq4ksm+0+rEtBV4hcXtERIjGEN8/WXNN2P/UIqqCYXt0J5Vr6koCvporFfVbLq+UIljbI6TALEgXtgztPQBOGWShthv1HCvtGk0/mB7amKo8+VXSD4f7N+PCdVSlB6szSdSWsiulymZWlhxjAAfwTr2Cvuu+JikMebgvT1SKvIHWnNV+RsbwK3tGv9fJmw1HvhBKWsV4kLVlsW5twxIgt7WNAXTKH2leCtk1nFjHyFqlTNEdhokfq/36J9PZzm8HD4EC4T3U8XLCl4dUQvqDwtejMA6v9450e4DuwdiKxKg0QrrNFo2l0QH3Be3mzmfJbIKWfa+5YZFuPr0ahvI5Fw4QMa657ZDa8zSvEDD11TUaxxNCwLiM7QQkhi8RcjMilCLOzQS4jo9MmRwQnwdkb/C+sHc7HClQXB+IuNW8CEnis0ocMYKrILTmFT3Q4pbQ7zH/rjvGFzBj+N7P3ioNgqf0mnnefYVxvjoxVgdYfvrbxhsgOoI9/TsfB0ymM3aNBdnV9NwZb3LJFLspbpx2lecZzJ4nWSfSbUYahRts5tmAFTtI85DCqCTkzR2RTEsy44nybjAe/4NkQ7K+25XhtKNbPTycibuCdQKejYmHhFPHwV2i8LbMpCKuuVZJmr5hsHbQhTujhirHbWkSIPgxmyymRML5rzfBeQKxKX/WhIxh7Ip1P51II5RxE4f8RwwFFVZILmOvO3UPOpQ236QFP72pL6UHhswJyb67cfkr7C/PbO6xGkZHN0W+VbI9nVoSgU+xfGoVZEF5sgpQs/jRiB3980hxJHf0HeJlbSUKx3v9yFa5CXvFlGCci22FjiZe8thlVntwEeAuTgeQt5yHIoyubjbHJzgM55CreqWQhi3Wp03eCx3G2KLITLv6aH2cdSbh7BnRKAv6Mksa6QDsBhAyTHgZUNocG70IEEpOQfW80UGOOCgrewkXQa0VwiNVR0G93W8vMevgRHa8Pd21iIBF5lCPR4aSvF7L57KkecEOjuPZhEH1uBxYR2BPWerT4V2ADV0HTNcRagAnXNx4UilxdMX1O6YOmrMDAZlVEFXVxbSlH1qBfKWH3Dh1Np2yAKUEawHUi2Zs+/QCK/TxKTtnIhVAPPOzAw372HK7fzUFsa6G5+JCBd4vltBwFZVW0swOxEDMMtAP7Fm0ub1Jl2oy4UuuYj2y9THRCcJsQAZabEMTwnvgmHn8=',
  secret_hints = '{"play_service_account_credentials_json": "play-bot@example.iam.gserviceaccount.com"}'
  where id = 'app_play';

insert into products (id, project_id, app_id, store_identifier, type, duration, created_at) values
  ('prod_pro', 'proj_google', 'app_play', 'pro', 'subscription', 'P1M', '2026-01-02T00:00:00.000Z'),
  ('prod_premium', 'proj_google', 'app_play', 'premium', 'subscription', 'P1M', '2026-01-02T00:00:01.000Z'),
  ('prod_coins', 'proj_google', 'app_play', 'coins_100', 'consumable', null, '2026-01-02T00:00:02.000Z'),
  ('prod_life', 'proj_google', 'app_play', 'lifetime_unlock', 'non_consumable', null, '2026-01-02T00:00:03.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, created_at) values
  ('ent_pro', 'proj_google', 'pro', 'Pro', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'prod_pro'),
  ('ent_pro', 'prod_life');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, original_purchase_date) values
  ('cus_user1', 'proj_google', 'user1', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z'),
  ('cus_lifer', 'proj_google', 'lifer', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_google', 'user1', 'cus_user1', '2026-09-01T12:00:00.000Z'),
  ('proj_google', 'lifer', 'cus_lifer', '2026-09-01T12:00:00.000Z');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key,
  product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, period_type,
  ownership_type, store_transaction_id, original_transaction_id, price_amount, price_currency,
  price_usd, country_code, updated_at) values
  ('sub_user1', 'proj_google', 'cus_user1', 'app_play', 'play_store', 'tok_pro_1', 'pro',
   0, '2026-09-01T12:00:00.000Z', '2026-09-01T12:00:00.000Z', '2026-10-01T12:00:00.000Z', 'normal',
   'PURCHASED', 'GPA.1000-0000-0000-00001', 'GPA.1000-0000-0000-00001', 9.99, 'USD', 9.99, 'US',
   '2026-09-01T12:00:00.000Z');

insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier,
  store_transaction_id, is_sandbox, is_consumable, purchase_date, price_amount, price_currency,
  price_usd, country_code) values
  ('ns_life', 'proj_google', 'cus_lifer', 'app_play', 'play_store', 'lifetime_unlock', 'GPA.L1',
   0, 0, '2026-09-01T12:00:00.000Z', 49.99, 'USD', 49.99, 'US');
