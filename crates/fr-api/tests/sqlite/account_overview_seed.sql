-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- The account overview's fixture: two projects of one person, one readable and one whose role
-- the scope rules do not know, a paid subscription and one production transaction.

insert into users (id, email, name) values
  ('usr_ao', 'ao@example.com', 'AO');

insert into sessions (id, user_id, expires_at) values
  ('sess_ao', 'usr_ao', '2099-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id, created_at) values
  ('proj_ao1', 'One', 'usr_ao', '2026-01-01T00:00:00.000Z'),
  ('proj_ao2', 'Two', 'usr_ao', '2026-02-01T00:00:00.000Z');

insert into memberships (user_id, project_id, role) values
  ('usr_ao', 'proj_ao1', 'admin'),
  ('usr_ao', 'proj_ao2', 'billing');

insert into apps (id, project_id, name, type, bundle_id, public_key) values
  ('app_ao1', 'proj_ao1', 'One iOS', 'app_store', 'com.example.one', 'appl_ao');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration) values
  ('prod_ao1', 'proj_ao1', 'app_ao1', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cus_ao1', 'proj_ao1', 'ao_user', '2026-08-20T10:00:00.000Z', '2026-08-31T10:00:00.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_ao1', 'ao_user', 'cus_ao1', '2026-08-20T10:00:00.000Z');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key,
    product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date,
    period_type, ownership_type, store_transaction_id, original_transaction_id,
    price_amount, price_currency, price_usd, country_code) values
  ('sub_ao1', 'proj_ao1', 'cus_ao1', 'app_ao1', 'app_store', '2000000000000001',
   'pro_monthly', 0, '2026-08-15T10:00:00.000Z', '2026-08-15T10:00:00.000Z', '2026-09-15T10:00:00.000Z',
   'normal', 'PURCHASED', '2000000000000001', '2000000000000001', 9.99, 'USD', 9.99, 'USA');

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
    product_identifier, kind, is_sandbox, purchased_at, expires_at, revenue_usd, price_amount,
    price_currency, country_code) values
  ('txn_ao1', 'proj_ao1', 'cus_ao1', 'app_ao1', 'app_store', '2000000000000001',
   'pro_monthly', 'purchase', 0, '2026-08-30T09:00:00.000Z', '2026-09-30T09:00:00.000Z', 9.99, 9.99,
   'USD', 'USA');
