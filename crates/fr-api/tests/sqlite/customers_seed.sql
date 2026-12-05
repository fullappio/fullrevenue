-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/customers.rs`, applied after the schema. One project (`proj_cust`)
-- with 40 customers and every customer-page case, plus a second project (`proj_other`) for the 404s
-- and the auth principals.
--
-- The clock of the test is 2026-09-01T12:00:00Z. Timestamps are fixed so every golden assertion is
-- stable.
--
-- The 40 customers, by group (see the test's expected counts):
--   user_001        the rich customer: 2 subscriptions (one production, one sandbox), 2 one-time
--                   purchases, 5 transactions, 2 attributes (+1 null), 4 events, an experiment
--                   enrolment, an attribution row, in-app currency balances and an anonymous alias
--   user_002..015   14 active production subscriptions (normal period, 2 transactions each)
--   user_016..020   5 active production trials (no transaction)
--   user_021..025   5 expired production subscriptions (1 transaction each)
--   user_026..028   3 active sandbox subscriptions
--   user_029..030   2 production one-time purchases only
--   user_031..032   2 sandbox one-time purchases only
--   user_033        a promotional grant only
--   user_034..040   7 customers with no purchase; user_035 is blocked

insert into projects (id, name) values
  ('proj_cust', 'Customers'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_member', 'member@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_cust', 'admin'),
  ('usr_viewer', 'proj_cust', 'viewer'),
  ('usr_member', 'proj_cust', 'member'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_member', 'usr_member', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_customers', 'proj_cust', 'customers', '1773237cb492b4eb1ba797834a297412e616caae700d5ffa558467d7ae0025f6', 'sk_customers_', '["customer_information:customers:read"]'),
  ('key_none', 'proj_cust', 'none', 'a905d28d918372452c54169758a592d84e7fb05263ef4aa6780358471b69f294', 'sk_none_', '[]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_ios', 'proj_cust', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_0123456789abcdee', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_test', 'proj_cust', 'Test Store', 'test_store', null, 'test_abc123def457', '{}', '{}', '2026-01-01T00:00:01.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_other012345678a', '{}', '{}', '2026-01-01T00:00:02.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_monthly', 'proj_cust', 'app_ios', 'pro_monthly', 'subscription', 'Pro Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_annual', 'proj_cust', 'app_ios', 'pro_annual', 'subscription', 'Pro Annual', 'P1Y', 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_lifetime', 'proj_cust', 'app_ios', 'lifetime', 'non_consumable', 'Lifetime', null, 'active', '2026-01-02T00:00:02.000Z'),
  ('prod_coins', 'proj_cust', 'app_ios', 'coins_100', 'consumable', '100 coins', null, 'active', '2026-01-02T00:00:03.000Z'),
  ('prod_test', 'proj_cust', 'app_test', 'test_monthly', 'subscription', 'Test Monthly', 'P1M', 'active', '2026-01-02T00:00:04.000Z'),
  ('prod_other', 'proj_other', 'app_other', 'other_monthly', 'subscription', 'Other Monthly', 'P1M', 'active', '2026-01-02T00:00:05.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('entl_pro', 'proj_cust', 'pro', 'Pro access', 'active', '2026-01-03T00:00:00.000Z'),
  ('entl_premium', 'proj_cust', 'premium', 'Premium forever', 'active', '2026-01-03T00:00:01.000Z'),
  ('entl_other', 'proj_other', 'other', 'Other access', 'active', '2026-01-03T00:00:02.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('entl_pro', 'prod_monthly'),
  ('entl_pro', 'prod_annual'),
  ('entl_pro', 'prod_test'),
  ('entl_premium', 'prod_lifetime');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofrng_default', 'proj_cust', 'default', 'Standard', 1, null, 'active', '2026-01-04T00:00:00.000Z'),
  ('ofrng_other', 'proj_other', 'other', 'Other offer', 1, null, 'active', '2026-01-04T00:00:01.000Z');

insert into virtual_currencies (project_id, code, name, description, state, product_grants, created_at) values
  ('proj_cust', 'credits', 'Credits', 'Spend them in the app', 'active', '[]', '2026-01-05T00:00:00.000Z'),
  ('proj_cust', 'gems', 'Gems', null, 'active', '[]', '2026-01-05T00:00:01.000Z'),
  ('proj_cust', 'legacy', 'Legacy coins', 'Retired', 'inactive', '[]', '2026-01-05T00:00:02.000Z');

-- The 40 customers: first seen one minute apart so the default order is deterministic.
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_app_version, last_seen_platform, last_seen_country)
select 'cus_' || printf('%04d', i),
       'proj_cust',
       'user_' || printf('%03d', i),
       strftime('%Y-%m-%dT%H:%M:%fZ', '2026-01-01T00:00:00.000Z', printf('+%d minutes', i)),
       strftime('%Y-%m-%dT%H:%M:%fZ', '2026-01-02T00:00:00.000Z', printf('+%d minutes', i)),
       case when i = 1 then '1.2.0' end,
       case when i = 1 then 'iOS' when i between 38 and 40 then 'android' end,
       case when i = 1 then 'us' when i = 40 then 'fr' when i = 38 then 'DE' end
from (with recursive gs_i_1(i) as (select 1 union all select i + 1 from gs_i_1 where i + 1 <= 40) select i from gs_i_1) i;

insert into customer_aliases (project_id, app_user_id, customer_id, created_at)
select 'proj_cust', 'user_' || printf('%03d', i), 'cus_' || printf('%04d', i), '2026-01-01T00:00:00.000Z'
from (with recursive gs_i_1(i) as (select 1 union all select i + 1 from gs_i_1 where i + 1 <= 40) select i from gs_i_1) i;

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_cust', '$RCAnonymousID:aaa111', 'cus_0001', '2026-01-01T00:00:00.000Z');

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_0001', '$email', 'one@example.com', 1767225660000),
  ('cus_0001', 'plan', 'vip', 1767225660100),
  ('cus_0001', 'deleted', null, 1767225660200),
  ('cus_0002', '$email', 'two@example.com', 1767225720000),
  ('cus_0030', '$email', 'thirty@example.com', 1767313200000);

-- user_001: one production chain (revenue 19.98) and one sandbox chain (revenue 4.99).
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, product_plan_identifier, is_sandbox,
                           purchase_date, original_purchase_date, expires_date, period_type, ownership_type, unsubscribe_detected_at,
                           billing_issues_detected_at, grace_period_expires_date, refunded_at, auto_resume_date,
                           store_transaction_id, original_transaction_id, price_amount, price_currency, price_usd, country_code,
                           entitlement_identifier, auto_renew_product_id, cancel_reason, price_increase_status, cancel_survey_reason,
                           presented_offering_id, expired_event_at, offer_type, offer_id) values
  ('sub_0001', 'proj_cust', 'cus_0001', 'app_ios', 'app_store', 'txn_s1', 'pro_monthly', null, 0,
   '2026-07-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z', 'normal', 'PURCHASED', null,
   null, null, null, null, '2000000001', '2000000001', 9.99, 'USD', 9.99, 'US',
   null, null, null, null, null, 'default', null, null, null),
  ('sub_0002', 'proj_cust', 'cus_0001', 'app_test', 'test_store', 'txn_s2', 'test_monthly', null, 1,
   '2026-08-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', '2026-09-15T00:00:00.000Z', 'normal', 'PURCHASED', null,
   null, null, null, null, 'test_2000000002', 'test_2000000002', 4.99, 'USD', 4.99, 'US',
   null, null, null, null, null, null, null, null, null);

-- user_002..015: active production subscriptions, two transactions each.
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox,
                           purchase_date, original_purchase_date, expires_date, period_type, ownership_type,
                           store_transaction_id, original_transaction_id)
select 'sub_' || printf('%04d', (100 + i)), 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       'txn_s_' || i, 'pro_monthly', 0,
       '2026-07-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 'normal', 'PURCHASED',
       'prod_' || printf('%03d', i) || '_1', 'prod_' || printf('%03d', i) || '_1'
from (with recursive gs_i_1(i) as (select 2 union all select i + 1 from gs_i_1 where i + 1 <= 15) select i from gs_i_1) i;

-- user_016..020: active production trials.
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox,
                           purchase_date, original_purchase_date, expires_date, period_type, ownership_type,
                           store_transaction_id, original_transaction_id)
select 'sub_' || printf('%04d', (100 + i)), 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       'txn_s_' || i, 'pro_monthly', 0,
       '2026-08-20T00:00:00.000Z', '2026-08-20T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 'trial', 'PURCHASED',
       'trial_' || printf('%03d', i) || '_1', 'trial_' || printf('%03d', i) || '_1'
from (with recursive gs_i_1(i) as (select 16 union all select i + 1 from gs_i_1 where i + 1 <= 20) select i from gs_i_1) i;

-- user_021..025: expired production subscriptions.
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox,
                           purchase_date, original_purchase_date, expires_date, period_type, ownership_type,
                           store_transaction_id, original_transaction_id)
select 'sub_' || printf('%04d', (100 + i)), 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       'txn_s_' || i, 'pro_monthly', 0,
       '2026-03-01T00:00:00.000Z', '2026-03-01T00:00:00.000Z', '2026-06-01T00:00:00.000Z', 'normal', 'PURCHASED',
       'exp_' || printf('%03d', i) || '_1', 'exp_' || printf('%03d', i) || '_1'
from (with recursive gs_i_1(i) as (select 21 union all select i + 1 from gs_i_1 where i + 1 <= 25) select i from gs_i_1) i;

-- user_026..028: active sandbox subscriptions.
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox,
                           purchase_date, original_purchase_date, expires_date, period_type, ownership_type,
                           store_transaction_id, original_transaction_id)
select 'sub_' || printf('%04d', (100 + i)), 'proj_cust', 'cus_' || printf('%04d', i), 'app_test', 'test_store',
       'txn_s_' || i, 'test_monthly', 1,
       '2026-08-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 'normal', 'PURCHASED',
       'test_' || printf('%03d', i) || '_1', 'test_' || printf('%03d', i) || '_1'
from (with recursive gs_i_1(i) as (select 26 union all select i + 1 from gs_i_1 where i + 1 <= 28) select i from gs_i_1) i;

-- user_033: a promotional grant only.
insert into subscriptions (id, project_id, customer_id, store, store_key, product_identifier, is_sandbox,
                           purchase_date, original_purchase_date, expires_date, period_type, ownership_type,
                           store_transaction_id, entitlement_identifier)
values ('sub_0133', 'proj_cust', 'cus_0033', 'promotional', 'promo_grant_1', 'rc_promo_pro_custom', 0,
        '2026-08-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z', 'promotional', 'PURCHASED',
        'promo_grant_1', 'pro');

insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier, store_transaction_id, is_sandbox,
                               is_consumable, purchase_date, refunded_at, price_amount, price_currency, price_usd, country_code,
                               presented_offering_id) values
  ('pur_0001', 'proj_cust', 'cus_0001', 'app_ios', 'app_store', 'lifetime', '2100000001', 0,
   0, '2026-02-01T00:00:00.000Z', null, 49.99, 'USD', 49.99, 'US', null),
  ('pur_0002', 'proj_cust', 'cus_0001', 'app_test', 'test_store', 'coins_100', 'test_2100000002', 1,
   1, '2026-08-02T00:00:00.000Z', null, 4.99, 'USD', 4.99, 'US', null);

-- user_029..030: production one-time purchases.
insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier, store_transaction_id, is_sandbox,
                               is_consumable, purchase_date, price_amount, price_currency, price_usd, country_code)
select 'pur_' || printf('%04d', i), 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       'lifetime', '2100000' || printf('%03d', i), 0, 0,
       '2026-02-01T00:00:00.000Z', 49.99, 'USD', 49.99, 'US'
from (with recursive gs_i_1(i) as (select 29 union all select i + 1 from gs_i_1 where i + 1 <= 30) select i from gs_i_1) i;

-- user_031..032: sandbox one-time purchases.
insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier, store_transaction_id, is_sandbox,
                               is_consumable, purchase_date, price_amount, price_currency, price_usd, country_code)
select 'pur_' || printf('%04d', i), 'proj_cust', 'cus_' || printf('%04d', i), 'app_test', 'test_store',
       'coins_100', 'test_2100000' || printf('%03d', i), 1, 1,
       '2026-08-02T00:00:00.000Z', 4.99, 'USD', 4.99, 'US'
from (with recursive gs_i_1(i) as (select 31 union all select i + 1 from gs_i_1 where i + 1 <= 32) select i from gs_i_1) i;

-- Transactions: user_001 first, then one or two per group.
insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code) values
  ('txn_0001', 'proj_cust', 'cus_0001', 'app_ios', 'app_store', '2000000001', 'pro_monthly', 'purchase', 0,
   '2026-07-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', 9.99, 9.99, 'USD', 'US'),
  ('txn_0002', 'proj_cust', 'cus_0001', 'app_ios', 'app_store', '2000000002', 'pro_monthly', 'renewal', 0,
   '2026-08-01T00:00:00.000Z', '2026-09-01T00:00:00.000Z', 9.99, 9.99, 'USD', 'US'),
  ('txn_0003', 'proj_cust', 'cus_0001', 'app_test', 'test_store', 'test_2000000002', 'test_monthly', 'purchase', 1,
   '2026-08-01T00:00:00.000Z', '2026-09-15T00:00:00.000Z', 4.99, 4.99, 'USD', 'US'),
  ('txn_0004', 'proj_cust', 'cus_0001', 'app_ios', 'app_store', '2100000001', 'lifetime', 'one_time', 0,
   '2026-02-01T00:00:00.000Z', null, 49.99, 49.99, 'USD', 'US'),
  ('txn_0005', 'proj_cust', 'cus_0001', 'app_test', 'test_store', 'test_2100000002', 'coins_100', 'one_time', 1,
   '2026-08-02T00:00:00.000Z', null, 4.99, 4.99, 'USD', 'US');

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code)
select 'txn_' || printf('%04d', (100 + i)) || 'a', 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       'prod_' || printf('%03d', i) || '_1', 'pro_monthly', 'purchase', 0,
       '2026-07-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z', 9.99, 9.99, 'USD', 'US'
from (with recursive gs_i_1(i) as (select 2 union all select i + 1 from gs_i_1 where i + 1 <= 15) select i from gs_i_1) i;

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code)
select 'txn_' || printf('%04d', (100 + i)) || 'b', 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       'prod_' || printf('%03d', i) || '_2', 'pro_monthly', 'renewal', 0,
       '2026-08-01T00:00:00.000Z', '2026-09-01T00:00:00.000Z', 9.99, 9.99, 'USD', 'US'
from (with recursive gs_i_1(i) as (select 2 union all select i + 1 from gs_i_1 where i + 1 <= 15) select i from gs_i_1) i;

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code)
select 'txn_' || printf('%04d', (100 + i)) || 'a', 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       'exp_' || printf('%03d', i) || '_1', 'pro_monthly', 'purchase', 0,
       '2026-03-01T00:00:00.000Z', '2026-06-01T00:00:00.000Z', 9.99, 9.99, 'USD', 'US'
from (with recursive gs_i_1(i) as (select 21 union all select i + 1 from gs_i_1 where i + 1 <= 25) select i from gs_i_1) i;

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code)
select 'txn_' || printf('%04d', (100 + i)) || 'a', 'proj_cust', 'cus_' || printf('%04d', i), 'app_test', 'test_store',
       'test_' || printf('%03d', i) || '_1', 'test_monthly', 'purchase', 1,
       '2026-08-01T00:00:00.000Z', '2026-09-01T00:00:00.000Z', 4.99, 4.99, 'USD', 'US'
from (with recursive gs_i_1(i) as (select 26 union all select i + 1 from gs_i_1 where i + 1 <= 28) select i from gs_i_1) i;

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code)
select 'txn_' || printf('%04d', i) || 'a', 'proj_cust', 'cus_' || printf('%04d', i), 'app_ios', 'app_store',
       '2100000' || printf('%03d', i), 'lifetime', 'one_time', 0,
       '2026-02-01T00:00:00.000Z', null, 49.99, 49.99, 'USD', 'US'
from (with recursive gs_i_1(i) as (select 29 union all select i + 1 from gs_i_1 where i + 1 <= 30) select i from gs_i_1) i;

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox,
                          purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code)
select 'txn_' || printf('%04d', i) || 'a', 'proj_cust', 'cus_' || printf('%04d', i), 'app_test', 'test_store',
       'test_2100000' || printf('%03d', i), 'coins_100', 'one_time', 1,
       '2026-08-02T00:00:00.000Z', null, 4.99, 4.99, 'USD', 'US'
from (with recursive gs_i_1(i) as (select 31 union all select i + 1 from gs_i_1 where i + 1 <= 32) select i from gs_i_1) i;

-- customer_events: four on user_001 (one of them a paywall impression).
insert into events (id, project_id, customer_id, type, environment, app_id, payload, event_timestamp_ms, created_at) values
  ('evt_001', 'proj_cust', 'cus_0001', 'INITIAL_PURCHASE', 'production', 'app_ios',
   '{"event":{"id":"evt_001","type":"INITIAL_PURCHASE","store":"APP_STORE","environment":"PRODUCTION","product_id":"pro_monthly","period_type":"NORMAL"}}',
   1782864000000, '2026-07-01T00:00:01.000Z'),
  ('evt_002', 'proj_cust', 'cus_0001', 'RENEWAL', 'production', 'app_ios',
   '{"event":{"id":"evt_002","type":"RENEWAL","store":"APP_STORE","environment":"PRODUCTION","product_id":"pro_monthly","period_type":"NORMAL"}}',
   1785542400000, '2026-08-01T00:00:02.000Z'),
  ('evt_003', 'proj_cust', 'cus_0001', 'PAYWALL_IMPRESSION', 'production', 'app_ios',
   '{"event":{"id":"evt_003","type":"PAYWALL_IMPRESSION","paywall_id":"pw_default"}}',
   1785888000000, '2026-08-05T00:00:03.000Z'),
  ('evt_004', 'proj_cust', 'cus_0001', 'CANCELLATION', 'production', 'app_ios',
   '{"event":{"id":"evt_004","type":"CANCELLATION","store":"APP_STORE","environment":"PRODUCTION","product_id":"pro_monthly"}}',
   1786320000000, '2026-08-10T00:00:04.000Z');

insert into customer_attribution (customer_id, project_id, media_source, campaign, campaign_id, ad_group, ad_group_id, ad, ad_id,
                                  keyword, keyword_id, creative, claim_type, conversion_type, attribution_country, partner_ids, updated_at) values
  ('cus_0001', 'proj_cust', 'Apple Search Ads', 'Launch', 'camp_1', 'Group A', 'group_1', 'Ad 1', 'ad_1',
   'scanner', 'kw_1', 'creative_1', 'click', 'download', 'US', '{"appsflyer_id":"af_1"}', '2026-08-10T00:00:00.000Z');

insert into virtual_currency_balances (customer_id, code, balance) values
  ('cus_0001', 'credits', 120),
  ('cus_0001', 'gems', 0);

insert into experiments (id, project_id, name, status, type, primary_metric, variants, created_at) values
  ('exp_001', 'proj_cust', 'Checkout copy', 'running', 'paywall_design', 'initial_conversion_rate',
   '[{"id":"a","name":"Control","offering_id":"ofrng_default","placements":{}},{"id":"b","name":"Short","offering_id":"ofrng_default","placements":{}}]',
   '2026-08-01T00:00:00.000Z');

insert into experiment_enrollments (experiment_id, customer_id, variant, enrolled_at) values
  ('exp_001', 'cus_0001', 'b', '2026-08-10T00:00:00.000Z');

insert into blocked_customers (project_id, app_user_id, note) values
  ('proj_cust', 'user_035', 'abuse');

-- SDK headers of one customer, for the audience conditions on sdkVersion and platformVersion.
update customers set last_seen_sdk_version = '5.0.0', last_seen_sdk_flavor = 'react-native',
                     last_seen_platform_version = '17.0'
 where id = 'cus_0002';

-- Saved audiences (the Customers list's saved lists and the audience API), oldest first.
insert into audiences (id, project_id, name, rules, created_at, updated_at) values
  ('audus0000000001', 'proj_cust', 'US customers',
   '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"US"}]}]}', '2026-01-10T00:00:00.000Z', null),
  ('audtrial0000001', 'proj_cust', 'Trials',
   '{"groups":[{"conditions":[{"field":"status","operator":"is","value":"trialing"}]}]}', '2026-01-11T00:00:00.000Z', null),
  ('audeveryone0001', 'proj_cust', 'Everyone',
   '{"groups":[]}', '2026-01-12T00:00:00.000Z', null),
  ('audemail0000001', 'proj_cust', 'Has an email',
   '{"groups":[{"conditions":[{"field":"email","operator":"isNotEmpty"}]}]}', '2026-01-13T00:00:00.000Z', '2026-01-13T01:00:00.000Z'),
  ('audattrib000001', 'proj_cust', 'Apple Search Ads',
   '{"groups":[{"conditions":[{"field":"mediaSource","operator":"is","value":"Apple Search Ads"}]}]}', '2026-01-14T00:00:00.000Z', null),
  ('audspend0000001', 'proj_cust', 'Spent 49.99 or more',
   '{"groups":[{"conditions":[{"field":"totalSpent","operator":"greaterThanOrEqual","value":"49.99"}]}]}', '2026-01-15T00:00:00.000Z', null),
  ('audsandbox00001', 'proj_cust', 'Sandbox buyers',
   '{"groups":[{"conditions":[{"field":"hasMadeSandboxPurchase","operator":"is","value":"true"}]}]}', '2026-01-16T00:00:00.000Z', null),
  ('audother0000001', 'proj_other', 'Other project audience',
   '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"US"}]}]}', '2026-01-10T00:00:00.000Z', null);

-- One targeting rule and one experiment use audiences, so deleting those is a 409.
insert into targeting_rules (id, project_id, name, audience_id, offering_id, placements, position, state,
                             starts_at, ends_at, revision, created_at) values
  ('trgtus00000001', 'proj_cust', 'US first', 'audus0000000001', 'ofrng_default', '{}', 0, 'active',
   null, null, 1, '2026-01-20T00:00:00.000Z');

update experiments set audience_id = 'audtrial0000001' where id = 'exp_001';

-- And one win-back campaign, whose 409 names the campaign.
insert into winback_campaigns (id, project_id, name, status, audience, email, offer, created_at) values
  ('wbc_0001', 'proj_cust', 'Lapsed annual', 'draft', '{"audience_id":"audeveryone0001"}', '{}', '{}', '2026-01-21T00:00:00.000Z');
