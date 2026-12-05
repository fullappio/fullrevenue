-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Extra seed for `crates/fr-api/tests/catalog_write.rs`, applied after `catalog_seed.sql`.
-- It adds what the write routes need on top of the read fixture: a second admin and a stranger for
-- the ownership transfer, Test Store prices by currency, a second Test Store product with no
-- default, in-app currencies with a customer's ledger and balances, two experiments (one that may
-- still serve an offering, one stopped), the offerings/packages the archive and unarchive tests
-- use, and web domain rows (one pending in `proj_cat`, one verified in `proj_other`).

-- The project has an owner; `usr_admin2` is an admin collaborator and `usr_stranger` is nobody.
update projects set owner_user_id = 'usr_admin' where id = 'proj_cat';

insert into users (id, email, name) values
  ('usr_admin2', 'admin2@example.com', 'Second Admin'),
  ('usr_stranger', 'stranger@example.com', null);

insert into memberships (user_id, project_id, role) values
  ('usr_admin2', 'proj_cat', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin2', 'usr_admin2', '2027-09-30T00:00:00.000Z');

-- An App Store app whose Connect key is stored in the legacy plaintext credentials, so
-- `create_in_store` gets past the credentials check.
insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_connect', 'proj_cat', 'Connect iOS', 'app_store', 'com.example.connect', 'appl_connect01234567',
   '{"app_store_connect_api_key":"-----BEGIN PRIVATE KEY-----","app_store_connect_api_key_id":"KEYID","app_store_connect_api_key_issuer":"ISSUER"}',
   '{}', '2026-01-01T00:00:04.000Z');

-- Test Store prices: `prod_test` keeps its EUR default (no row) with GBP and USD rows, and
-- `prod_test2` has no default until a write sets one.
insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, test_store_price_micros, test_store_price_currency, state, created_at) values
  ('prod_test2', 'proj_cat', 'app_test', 'test_annual', 'subscription', 'Test Annual', 'P1Y', null, null, 'active', '2026-01-02T00:00:09.000Z'),
  ('prod_connect', 'proj_cat', 'app_connect', 'connect_monthly', 'subscription', 'Connect Monthly', 'P1M', null, null, 'active', '2026-01-02T00:00:10.000Z');

insert into product_prices (id, product_id, project_id, currency, amount_micros, created_at) values
  ('prc_usd', 'prod_test', 'proj_cat', 'USD', 5990000, '2026-01-05T00:00:00.000Z'),
  ('prc_gbp', 'prod_test', 'proj_cat', 'GBP', 4990000, '2026-01-05T00:00:01.000Z');

-- In-app currencies, with one customer's balances and ledger to prove the delete cascade.
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cust_1', 'proj_cat', 'user-1', '2026-01-06T00:00:00.000Z', '2026-01-06T00:00:00.000Z');

insert into virtual_currencies (project_id, code, name, description, state, product_grants, created_at) values
  ('proj_cat', 'gems', 'Gems', 'Spend on boosts', 'active',
   '[{"product_ids":["prod_coins"],"amount":100,"trial_amount":0,"expire_at_cycle_end":false}]', '2026-01-05T00:00:00.000Z'),
  ('proj_cat', 'shards', 'Shards', null, 'inactive', '[]', '2026-01-05T00:00:01.000Z');

insert into virtual_currency_balances (customer_id, code, balance) values
  ('cust_1', 'gems', 100),
  ('cust_1', 'shards', 5);

insert into virtual_currency_transactions (id, project_id, customer_id, code, amount, source, source_key, reference, created_at) values
  ('vct_1', 'proj_cat', 'cust_1', 'gems', 100, 'api', null, null, '2026-01-06T00:00:00.000Z'),
  ('vct_2', 'proj_cat', 'cust_1', 'shards', 5, 'api', null, null, '2026-01-06T00:00:01.000Z');

-- An experiment that may still serve `ofrng_winback` (blocks its archive) and a stopped one that
-- mentions `ofrng_legacy` (ignored).
insert into experiments (id, project_id, name, status, audience_id, enrollment_percent, offering_a, offering_b, variants, started_at, created_at) values
  ('exp_live', 'proj_cat', 'Price test', 'running', null, 100, null, null,
   '[{"id":"a","name":"A","offering_id":"ofrng_winback","placements":{}}]', '2026-01-07T00:00:00.000Z', '2026-01-07T00:00:00.000Z'),
  ('exp_stopped', 'proj_cat', 'Old test', 'stopped', null, 100, 'ofrng_legacy', null,
   '[]', '2026-01-07T00:00:01.000Z', '2026-01-07T00:00:01.000Z');

-- An archived offering whose package carries an inactive product (the unarchive flag), and one
-- without products (unarchive keeps the product as it is).
insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofrng_sale', 'proj_cat', 'sale', 'Sale plans', 0, null, 'inactive', '2026-01-04T00:00:05.000Z'),
  ('ofrng_hold', 'proj_cat', 'hold', 'Held plans', 0, null, 'inactive', '2026-01-04T00:00:06.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkge_sale', 'ofrng_sale', '$rc_lifetime', 'Lifetime', 0, '2026-01-04T00:00:05.000Z'),
  ('pkge_hold', 'ofrng_hold', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:06.000Z');

insert into package_products (package_id, product_id, eligibility_criteria) values
  ('pkge_sale', 'prod_legacy', 'all'),
  ('pkge_hold', 'prod_legacy', 'all');

-- Web domains: `proj_cat` has a pending custom domain, `proj_other` a verified one and a slug the
-- update test cannot take.
insert into web_domains (project_id, slug, custom_domain, verification_token, status, verified_at, checked_at, error, created_at) values
  ('proj_cat', 'catalog', 'pay.catalog.test', 'tok_catalog', 'pending', null, null, null, '2026-01-08T00:00:00.000Z'),
  ('proj_other', 'other-shop', 'taken.example.com', 'tok_other', 'verified', '2026-01-08T00:00:01.000Z', '2026-01-08T00:00:01.000Z', null, '2026-01-08T00:00:01.000Z');

-- A Verified Metrics page holding a domain blocks it too (`verifiedElsewhere`).
insert into verified_pages (project_id, slug, display_name, chart_type, metrics, status, custom_domain, domain_status, domain_token, created_at, updated_at) values
  ('proj_other', 'metrics', 'Metrics', 'line', '{}', 'published', 'metrics.example.com', 'verified', 'tok_page',
   '2026-01-08T00:00:02.000Z', '2026-01-08T00:00:02.000Z');
