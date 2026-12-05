-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Extra seed for `crates/fr-api/tests/mutations.rs`, applied after `catalog_seed.sql` and
-- `catalog_write_seed.sql`. It points a customer's offering override at the offering the delete
-- test removes, and adds a throwaway project with one row in every table the project delete must
-- cascade.

-- Clear the offering override: deleting the offering unlinks the customer.
update customers set offering_override_id = 'ofrng_default' where id = 'cust_1';

-- The seed inserts `cust_1` directly; the alias is what `findCustomer` reads.
insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_cat', 'user-1', 'cust_1', '2026-01-06T00:00:00.000Z');

insert into projects (id, name) values ('proj_del', 'Delete me');

insert into users (id, email) values ('usr_del', 'del@example.com');

insert into memberships (user_id, project_id, role) values ('usr_del', 'proj_del', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_del', 'usr_del', '2027-09-30T00:00:00.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_del', 'proj_del', 'del', '0d9a2c1f4e5b6a7988172635445362718091a2b3c4d5e6f708192a3b4c5d6e7f', 'sk_del_', '["*"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_del', 'proj_del', 'Delete iOS', 'app_store', 'com.example.del', 'appl_del0123456789a', '{}', '{}', '2026-01-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_del', 'proj_del', 'app_del', 'del_monthly', 'subscription', 'Delete Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('entl_del', 'proj_del', 'del', 'Delete access', 'active', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('entl_del', 'prod_del');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofrng_del', 'proj_del', 'del', 'Delete offer', 1, null, 'active', '2026-01-04T00:00:00.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkge_del', 'ofrng_del', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:01.000Z');

insert into package_products (package_id, product_id, eligibility_criteria) values
  ('pkge_del', 'prod_del', 'all');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cust_del', 'proj_del', 'del-user', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_del', 'del-user', 'cust_del', '2026-01-05T00:00:00.000Z');

insert into web_domains (project_id, slug, custom_domain, verification_token, status, verified_at, checked_at, error, created_at) values
  ('proj_del', 'delete-shop', null, 'tok_del', 'none', null, null, null, '2026-01-06T00:00:00.000Z');

insert into verified_pages (project_id, slug, display_name, chart_type, metrics, status, custom_domain, domain_status, domain_token, created_at, updated_at) values
  ('proj_del', 'delete-metrics', 'Metrics', 'line', '{}', 'draft', null, 'none', 'tok_page_del', '2026-01-06T00:00:01.000Z', '2026-01-06T00:00:01.000Z');

insert into purchase_links (id, project_id, app_id, offering_id, name, slug, created_at) values
  ('plink_del', 'proj_del', 'app_del', 'ofrng_del', 'Delete link', 'delete', '2026-01-06T00:00:02.000Z');
