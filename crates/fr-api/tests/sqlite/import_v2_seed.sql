-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The import fixture: the project's apps with their SDK keys, and two Google chains whose purchase
-- token is unknown (one with an app, one without).
insert into users (id, email, name) values
  ('usr_imp', 'imp@example.com', 'Imp');

insert into sessions (id, user_id, expires_at) values
  ('sess_imp', 'usr_imp', '2099-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id, created_at) values
  ('proj_imp', 'Import', 'usr_imp', '2026-01-01T00:00:00.000Z');

insert into memberships (user_id, project_id, role) values
  ('usr_imp', 'proj_imp', 'admin');

insert into apps (id, project_id, name, type, bundle_id, public_key) values
  ('app_imp', 'proj_imp', 'Import iOS', 'app_store', 'com.example.imp', 'appl_imp'),
  ('app_taken', 'proj_imp', 'Import iOS 2', 'app_store', 'com.example.two', 'appl_taken'),
  ('app_play', 'proj_imp', 'Import Android', 'play_store', 'com.example.play', 'goog_play');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cus_imp0', 'proj_imp', 'existing', '2026-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key,
    product_identifier, is_sandbox, purchase_date, original_purchase_date, period_type,
    ownership_type) values
  ('sub_imp1', 'proj_imp', 'cus_imp0', 'app_play', 'play_store',
   'needs_token_refresh:GP.1000', 'pro_monthly', 0, '2026-02-01T00:00:00.000Z',
   '2026-02-01T00:00:00.000Z', 'normal', 'PURCHASED'),
  ('sub_imp2', 'proj_imp', 'cus_imp0', null, 'play_store',
   'needs_token_refresh:GP.2000', 'pro_monthly', 0, '2026-02-01T00:00:00.000Z',
   '2026-02-01T00:00:00.000Z', 'normal', 'PURCHASED');
