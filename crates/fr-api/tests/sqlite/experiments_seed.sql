-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/experiments.rs`, applied after the schema. The test clock is
-- 2026-09-01T12:00:00Z.
--
-- `proj_exp` — the experiments fixture:
--   catalog   two apps (App Store, Play) and a Test Store app; four live offerings and one archived.
--   audiences a US audience, an Android one and one that matches nobody.
--   rules     one US rule (offering trial, revision 3, a `rule_gate` placement).
--   experiments
--     exp_draft        draft, two variants.
--     exp_running      running, priority 1, audience nobody: only its seeded enrolments are served
--                      (variant b: premium, `gate` → trial). user_exp matches no rule, user_exp_rule
--                      matches the US rule: the same two customers where the targeting differential
--                      used to diverge.
--     exp_paused       paused, its enrolments keep their variant (user_paused, variant b).
--     exp_stopped      stopped, its enrolment is ignored (user_stopped, variant b).
--     exp_open         running, priority 2, everyone, `new` customers: admits user_admitted.
--     exp_results      running, priority 3, audience nobody: the results fixture (six enrolments,
--                      production and sandbox, purchases, a refund, an active and an expired
--                      subscription, paywall views).
--   est_*      six customers seen in the estimate's seven-day window (three US, three DE), plus two
--              first seen earlier that `new_and_existing` still counts (last seen recently).
-- `proj_exp_a` / `proj_exp_b` — two identical projects for the differential's valid writes (A writes
-- to proj_exp_a, B to proj_exp_b; every document is compared after normalising generated ids and
-- timestamps).
-- `proj_other` — the cross-project 404s.

insert into projects (id, name) values
  ('proj_exp', 'Experiments'),
  ('proj_exp_a', 'Experiments A'),
  ('proj_exp_b', 'Experiments B'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_member', 'member@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_exp', 'admin'),
  ('usr_admin', 'proj_exp_a', 'admin'),
  ('usr_admin', 'proj_exp_b', 'admin'),
  ('usr_viewer', 'proj_exp', 'viewer'),
  ('usr_member', 'proj_exp', 'member'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_member', 'usr_member', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

-- sha256('sk_exp_read') / sha256('sk_exp_write') / sha256('sk_exp_none') / sha256('sk_exp_no_aud')
insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_exp_read', 'proj_exp', 'offerings read',
   '99ed4fa779b312c34798d8ac1bee65f9bca27fa99f5895eb5106143157a7c0cf', 'sk_exp_r', '["project_configuration:offerings:read"]'),
  ('key_exp_write', 'proj_exp', 'offerings read_write',
   'a0fe29c457fa7079ac09c46f815d06a4a640f95c804d02693cb451515a79a736', 'sk_exp_w', '["project_configuration:offerings:read_write"]'),
  ('key_exp_none', 'proj_exp', 'none',
   'ba76341533d18911f6f7757bfe9f38948151059999faa139a084c37a6ef33908', 'sk_exp_n', '[]'),
  ('key_exp_no_aud', 'proj_exp', 'offerings read only',
   '945b4a52dabb56b6d5ccbc046853c9f8225e3c7184b448a0fa9e40452bb65bc6', 'sk_exp_a', '["project_configuration:offerings:read"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_exp_ios', 'proj_exp', 'Exp iOS', 'app_store', 'com.example.exp', 'appl_exp_ios012345', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_exp_play', 'proj_exp', 'Exp Play', 'play_store', null, 'goog_exp_play01234', '{}', '{}', '2026-01-01T00:00:01.000Z'),
  ('app_exp_test', 'proj_exp', 'Exp Test Store', 'test_store', null, 'test_exp_ios012345', '{}', '{}', '2026-01-01T00:00:02.000Z'),
  ('app_exp_a', 'proj_exp_a', 'A iOS', 'app_store', 'com.example.a', 'appl_exp_a0123456', '{}', '{}', '2026-01-01T00:00:03.000Z'),
  ('app_exp_b', 'proj_exp_b', 'B iOS', 'app_store', 'com.example.b', 'appl_exp_b0123456', '{}', '{}', '2026-01-01T00:00:04.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_exp_other012', '{}', '{}', '2026-01-01T00:00:05.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_exp_monthly', 'proj_exp', 'app_exp_ios', 'com.exp.monthly', 'subscription', 'Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_exp_annual', 'proj_exp', 'app_exp_ios', 'com.exp.annual', 'subscription', 'Annual', 'P1Y', 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_exp_trial', 'proj_exp', 'app_exp_ios', 'com.exp.trial', 'subscription', 'Trial', 'P1W', 'active', '2026-01-02T00:00:02.000Z'),
  ('prod_exp_play', 'proj_exp', 'app_exp_play', 'play_monthly', 'subscription', 'Play monthly', 'P1M', 'active', '2026-01-02T00:00:03.000Z'),
  ('prod_exp_a_monthly', 'proj_exp_a', 'app_exp_a', 'a.monthly', 'subscription', 'A monthly', 'P1M', 'active', '2026-01-02T00:00:04.000Z'),
  ('prod_exp_b_monthly', 'proj_exp_b', 'app_exp_b', 'b.monthly', 'subscription', 'B monthly', 'P1M', 'active', '2026-01-02T00:00:05.000Z'),
  ('prod_other_monthly', 'proj_other', 'app_other', 'other.monthly', 'subscription', 'Other monthly', 'P1M', 'active', '2026-01-02T00:00:06.000Z');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_exp_default', 'proj_exp', 'default', 'Standard', 1, null, 'active', '2026-01-03T00:00:00.000Z'),
  ('ofr_exp_premium', 'proj_exp', 'premium', 'Premium', 0, '{"tier":2}', 'active', '2026-01-03T00:00:01.000Z'),
  ('ofr_exp_trial', 'proj_exp', 'trial', 'Trial', 0, null, 'active', '2026-01-03T00:00:02.000Z'),
  ('ofr_exp_legacy', 'proj_exp', 'legacy', 'Legacy', 0, null, 'archived', '2026-01-03T00:00:03.000Z'),
  ('ofr_exp_a_default', 'proj_exp_a', 'a_default', 'A standard', 1, null, 'active', '2026-01-03T00:00:04.000Z'),
  ('ofr_exp_a_premium', 'proj_exp_a', 'a_premium', 'A premium', 0, null, 'active', '2026-01-03T00:00:05.000Z'),
  ('ofr_exp_b_default', 'proj_exp_b', 'b_default', 'B standard', 1, null, 'active', '2026-01-03T00:00:06.000Z'),
  ('ofr_exp_b_premium', 'proj_exp_b', 'b_premium', 'B premium', 0, null, 'active', '2026-01-03T00:00:07.000Z'),
  ('ofr_other_default', 'proj_other', 'other', 'Other', 1, null, 'active', '2026-01-03T00:00:08.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkg_exp_default', 'ofr_exp_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:00.000Z'),
  ('pkg_exp_premium', 'ofr_exp_premium', '$rc_annual', 'Annual', 0, '2026-01-04T00:00:01.000Z'),
  ('pkg_exp_trial', 'ofr_exp_trial', '$rc_weekly', 'Weekly', 0, '2026-01-04T00:00:02.000Z'),
  ('pkg_exp_a_default', 'ofr_exp_a_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:03.000Z'),
  ('pkg_exp_a_premium', 'ofr_exp_a_premium', '$rc_annual', 'Annual', 0, '2026-01-04T00:00:04.000Z'),
  ('pkg_exp_b_default', 'ofr_exp_b_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:05.000Z'),
  ('pkg_exp_b_premium', 'ofr_exp_b_premium', '$rc_annual', 'Annual', 0, '2026-01-04T00:00:06.000Z'),
  ('pkg_other_default', 'ofr_other_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:07.000Z');

insert into package_products (package_id, product_id) values
  ('pkg_exp_default', 'prod_exp_monthly'),
  ('pkg_exp_default', 'prod_exp_play'),
  ('pkg_exp_premium', 'prod_exp_annual'),
  ('pkg_exp_trial', 'prod_exp_trial'),
  ('pkg_exp_a_default', 'prod_exp_a_monthly'),
  ('pkg_exp_a_premium', 'prod_exp_a_monthly'),
  ('pkg_exp_b_default', 'prod_exp_b_monthly'),
  ('pkg_exp_b_premium', 'prod_exp_b_monthly'),
  ('pkg_other_default', 'prod_other_monthly');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('ent_exp_pro', 'proj_exp', 'pro', 'Pro', 'active', '2026-01-05T00:00:00.000Z'),
  ('ent_exp_a_pro', 'proj_exp_a', 'pro', 'Pro', 'active', '2026-01-05T00:00:01.000Z'),
  ('ent_exp_b_pro', 'proj_exp_b', 'pro', 'Pro', 'active', '2026-01-05T00:00:02.000Z'),
  ('ent_other_pro', 'proj_other', 'pro', 'Pro', 'active', '2026-01-05T00:00:03.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_exp_pro', 'prod_exp_monthly'),
  ('ent_exp_pro', 'prod_exp_annual'),
  ('ent_exp_pro', 'prod_exp_trial'),
  ('ent_exp_pro', 'prod_exp_play'),
  ('ent_exp_a_pro', 'prod_exp_a_monthly'),
  ('ent_exp_b_pro', 'prod_exp_b_monthly'),
  ('ent_other_pro', 'prod_other_monthly');

insert into audiences (id, project_id, name, rules, created_at, updated_at) values
  ('audexpus000001', 'proj_exp', 'US customers',
   '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"US"}]}]}', '2026-01-08T00:00:00.000Z', null),
  ('audexpand00001', 'proj_exp', 'Android',
   '{"groups":[{"conditions":[{"field":"platform","operator":"is","value":"android"}]}]}', '2026-01-08T00:00:01.000Z', null),
  ('audexpnone0001', 'proj_exp', 'Nobody new',
   '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"ZZ"}]}]}', '2026-01-08T00:00:02.000Z', null),
  ('aud_a_every00001', 'proj_exp_a', 'Everyone', '{"groups":[]}', '2026-01-08T00:00:03.000Z', null),
  ('aud_b_every00001', 'proj_exp_b', 'Everyone', '{"groups":[]}', '2026-01-08T00:00:04.000Z', null);

insert into targeting_rules (id, project_id, name, audience_id, offering_id, placements, position, state,
                             starts_at, ends_at, revision, created_at) values
  ('trgtexp0000001', 'proj_exp', 'US first', 'audexpus000001', 'ofr_exp_trial',
   '{"rule_gate":"ofr_exp_premium"}', 0, 'active', null, null, 3, '2026-01-09T00:00:00.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country, last_seen_platform) values
  ('cus_exp_exp', 'proj_exp', 'user_exp', '2026-01-06T00:00:00.000Z', '2026-01-07T00:00:00.000Z', 'DE', null),
  ('cus_exp_exp_rule', 'proj_exp', 'user_exp_rule', '2026-01-06T00:01:00.000Z', '2026-01-07T00:01:00.000Z', 'US', null),
  ('cus_exp_admitted', 'proj_exp', 'user_admitted', '2026-01-06T00:02:00.000Z', '2026-01-07T00:02:00.000Z', 'DE', null),
  ('cus_exp_paused', 'proj_exp', 'user_paused', '2026-01-06T00:03:00.000Z', '2026-01-07T00:03:00.000Z', 'DE', null),
  ('cus_exp_stopped', 'proj_exp', 'user_stopped', '2026-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'DE', null),
  ('cus_exp_plain', 'proj_exp', 'user_plain', '2026-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'DE', null),
  ('cus_exp_sandbox', 'proj_exp', 'user_sandbox', '2026-01-06T00:04:00.000Z', '2026-01-07T00:04:00.000Z', 'DE', null),
  -- The results fixture's enrolled customers.
  ('cus_exp_c1', 'proj_exp', 'user_c1', '2026-08-26T00:00:00.000Z', '2026-08-31T00:00:00.000Z', 'US', 'iOS'),
  ('cus_exp_c2', 'proj_exp', 'user_c2', '2026-08-26T00:01:00.000Z', '2026-08-31T00:01:00.000Z', 'US', 'iOS'),
  ('cus_exp_c3', 'proj_exp', 'user_c3', '2026-08-27T00:00:00.000Z', '2026-08-31T00:02:00.000Z', 'DE', 'android'),
  ('cus_exp_c4', 'proj_exp', 'user_c4', '2026-08-27T00:01:00.000Z', '2026-08-31T00:03:00.000Z', 'DE', 'android'),
  ('cus_exp_c5', 'proj_exp', 'user_c5', '2026-08-28T00:00:00.000Z', '2026-08-31T00:04:00.000Z', 'US', 'iOS'),
  ('cus_exp_c6', 'proj_exp', 'user_c6', '2026-08-28T00:01:00.000Z', '2026-08-31T00:05:00.000Z', 'DE', 'iOS'),
  -- The estimate's seven-day window.
  ('cus_est_us1', 'proj_exp', 'est_us1', '2026-08-30T00:00:00.000Z', '2026-08-31T10:00:00.000Z', 'US', 'iOS'),
  ('cus_est_us2', 'proj_exp', 'est_us2', '2026-08-30T01:00:00.000Z', '2026-08-31T11:00:00.000Z', 'US', 'iOS'),
  ('cus_est_us3', 'proj_exp', 'est_us3', '2026-08-30T02:00:00.000Z', '2026-08-31T12:00:00.000Z', 'US', 'android'),
  ('cus_est_de1', 'proj_exp', 'est_de1', '2026-08-30T03:00:00.000Z', '2026-08-31T13:00:00.000Z', 'DE', 'android'),
  ('cus_est_de2', 'proj_exp', 'est_de2', '2026-08-30T04:00:00.000Z', '2026-08-31T14:00:00.000Z', 'DE', 'iOS'),
  ('cus_est_de3', 'proj_exp', 'est_de3', '2026-08-30T05:00:00.000Z', '2026-08-31T15:00:00.000Z', 'DE', 'iOS'),
  -- First seen before the window: only `new_and_existing` counts them (last seen recently).
  ('cus_est_old1', 'proj_exp', 'est_old1', '2026-07-01T00:00:00.000Z', '2026-08-30T06:00:00.000Z', 'US', 'iOS'),
  ('cus_est_old2', 'proj_exp', 'est_old2', '2026-07-02T00:00:00.000Z', '2026-08-30T07:00:00.000Z', 'DE', 'iOS');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at)
select project_id, original_app_user_id, id, '2026-01-06T00:00:00.000Z'
from customers where project_id = 'proj_exp';

insert into experiments (id, project_id, name, status, type, primary_metric, secondary_metrics, notes,
                         enrollment, track_paywall_views, audience_id, enrollment_percent, variants,
                         priority, offering_a, offering_b, started_at, paused_at, stopped_at,
                         created_at, updated_at) values
  ('exp_draft', 'proj_exp', 'Draft test', 'draft', 'price_point', 'realized_ltv_per_customer',
   '["conversion_to_paying"]', '', 'new', 0, null, 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment B","offering_id":"ofr_exp_premium","placements":{}}]',
   5, 'ofr_exp_default', 'ofr_exp_premium', null, null, null, '2026-01-10T00:00:00.000Z', null),
  ('exp_running', 'proj_exp', 'Checkout copy', 'running', 'paywall_design', 'initial_conversion_rate',
   '["conversion_to_paying","realized_ltv_per_customer"]', '## Hypothesis', 'new_and_existing', 1,
   'audexpnone0001', 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_exp_premium","placements":{"gate":"ofr_exp_trial"}}]',
   1, 'ofr_exp_default', 'ofr_exp_premium', '2026-01-10T00:00:00.000Z', null, null, '2026-01-10T00:00:00.000Z', null),
  ('exp_paused', 'proj_exp', 'Paused test', 'paused', 'other', 'initial_conversion_rate',
   '["conversion_to_paying"]', '', 'new', 0, 'audexpnone0001', 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_exp_premium","placements":{"gate":"ofr_exp_trial"}}]',
   2, 'ofr_exp_default', 'ofr_exp_premium', '2026-01-10T00:00:00.000Z', '2026-01-20T00:00:00.000Z', null,
   '2026-01-10T00:00:00.000Z', '2026-01-20T00:00:00.000Z'),
  ('exp_stopped', 'proj_exp', 'Stopped test', 'stopped', 'other', 'initial_conversion_rate',
   '["conversion_to_paying"]', '', 'new', 0, null, 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_exp_premium","placements":{}}]',
   3, 'ofr_exp_default', 'ofr_exp_premium', '2026-01-10T00:00:00.000Z', null, '2026-02-01T00:00:00.000Z',
   '2026-01-10T00:00:00.000Z', '2026-02-01T00:00:00.000Z'),
  ('exp_open', 'proj_exp', 'Everyone joins', 'running', 'other', 'initial_conversion_rate',
   '["conversion_to_paying"]', '', 'new', 0, null, 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_exp_premium","placements":{"gate":"ofr_exp_trial"}}]',
   2, 'ofr_exp_default', 'ofr_exp_premium', '2026-01-05T00:00:00.000Z', null, null,
   '2026-01-05T00:00:00.000Z', null),
  ('exp_results', 'proj_exp', 'Results test', 'running', 'paywall_design', 'initial_conversion_rate',
   '["conversion_to_paying"]', '', 'new', 0, 'audexpnone0001', 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_exp_premium","placements":{}}]',
   3, 'ofr_exp_default', 'ofr_exp_premium', '2026-08-25T00:00:00.000Z', null, null,
   '2026-08-25T00:00:00.000Z', null),
  ('exp_race', 'proj_exp', 'Race test', 'draft', 'other', 'initial_conversion_rate',
   '[]', '', 'new', 0, null, 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_exp_premium","placements":{}}]',
   6, 'ofr_exp_default', 'ofr_exp_premium', null, null, null, '2026-01-10T00:00:01.000Z', null),
  ('exp_archived', 'proj_exp', 'Archived offering', 'draft', 'other', 'initial_conversion_rate',
   '[]', '', 'new', 0, null, 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_exp_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_exp_legacy","placements":{}}]',
   7, 'ofr_exp_default', 'ofr_exp_legacy', null, null, null, '2026-01-10T00:00:02.000Z', null),
  ('exp_other', 'proj_other', 'Other project', 'draft', 'other', 'initial_conversion_rate',
   '[]', '', 'new', 0, null, 100,
   '[{"id":"a","name":"Control","offering_id":"ofr_other_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_other_default","placements":{"gate":"ofr_other_default"}}]',
   4, 'ofr_other_default', 'ofr_other_default', null, null, null, '2026-01-10T00:00:00.000Z', null);

insert into experiment_enrollments (experiment_id, customer_id, variant, enrolled_at, is_sandbox) values
  ('exp_running', 'cus_exp_exp', 'b', '2026-01-11T00:00:00.000Z', 0),
  ('exp_running', 'cus_exp_exp_rule', 'b', '2026-01-11T00:00:01.000Z', 0),
  ('exp_paused', 'cus_exp_paused', 'b', '2026-01-11T00:00:02.000Z', 0),
  ('exp_stopped', 'cus_exp_stopped', 'b', '2026-01-11T00:00:03.000Z', 0),
  ('exp_results', 'cus_exp_c1', 'a', '2026-08-26T00:00:00.000Z', 0),
  ('exp_results', 'cus_exp_c2', 'a', '2026-08-26T01:00:00.000Z', 0),
  ('exp_results', 'cus_exp_c3', 'b', '2026-08-27T00:00:00.000Z', 0),
  ('exp_results', 'cus_exp_c4', 'b', '2026-08-27T01:00:00.000Z', 0),
  ('exp_results', 'cus_exp_c5', 'b', '2026-08-28T00:00:00.000Z', 1),
  ('exp_results', 'cus_exp_c6', 'a', '2026-08-28T01:00:00.000Z', 1);

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
                          product_identifier, kind, is_sandbox, purchased_at, expires_at, revenue_usd,
                          country_code) values
  ('tx_exp_c1', 'proj_exp', 'cus_exp_c1', 'app_exp_ios', 'app_store', 'st_c1', 'com.exp.monthly',
   'one_time', 0, '2026-08-26T12:00:00.000Z', null, 9.99, 'US'),
  ('tx_exp_c1_refund', 'proj_exp', 'cus_exp_c1', 'app_exp_ios', 'app_store', 'st_c1',
   'com.exp.monthly', 'refund', 0, '2026-08-30T00:00:00.000Z', null, -9.99, 'US'),
  ('tx_exp_c2', 'proj_exp', 'cus_exp_c2', 'app_exp_ios', 'app_store', 'st_c2', 'com.exp.monthly',
   'purchase', 0, '2026-08-26T13:00:00.000Z', '2027-01-01T00:00:00.000Z', 4.99, 'US'),
  ('tx_exp_c3', 'proj_exp', 'cus_exp_c3', 'app_exp_ios', 'app_store', 'st_c3', 'com.exp.monthly',
   'one_time', 0, '2026-08-27T12:00:00.000Z', null, 4.99, 'DE'),
  ('tx_exp_c4', 'proj_exp', 'cus_exp_c4', 'app_exp_ios', 'app_store', 'st_c4', 'com.exp.monthly',
   'purchase', 0, '2026-08-27T13:00:00.000Z', '2026-08-30T13:00:00.000Z', 4.99, 'DE'),
  ('tx_exp_c5', 'proj_exp', 'cus_exp_c5', 'app_exp_ios', 'app_store', 'st_c5', 'com.exp.monthly',
   'one_time', 1, '2026-08-28T12:00:00.000Z', null, 1.99, 'US'),
  ('tx_exp_c6', 'proj_exp', 'cus_exp_c6', 'app_exp_ios', 'app_store', 'st_c6', 'com.exp.monthly',
   'one_time', 1, '2026-08-28T13:00:00.000Z', null, 2.99, 'DE');

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier,
                           is_sandbox, purchase_date, original_purchase_date, expires_date, period_type,
                           ownership_type, store_transaction_id, original_transaction_id) values
  ('sub_exp_c2', 'proj_exp', 'cus_exp_c2', 'app_exp_ios', 'app_store', 'st_c2', 'com.exp.monthly',
   0, '2026-08-26T13:00:00.000Z', '2026-08-26T13:00:00.000Z', '2027-01-01T00:00:00.000Z', 'normal',
   'PURCHASED', 'st_c2', 'st_c2'),
  ('sub_exp_c4', 'proj_exp', 'cus_exp_c4', 'app_exp_ios', 'app_store', 'st_c4', 'com.exp.monthly',
   0, '2026-08-27T13:00:00.000Z', '2026-08-27T13:00:00.000Z', '2026-08-30T13:00:00.000Z', 'normal',
   'PURCHASED', 'st_c4', 'st_c4');

insert into sdk_events (project_id, id, app_id, customer_id, app_user_id, type, is_sandbox, occurred_at, payload) values
  ('proj_exp', 'evt_exp_c3', 'app_exp_ios', 'cus_exp_c3', 'user_c3', 'paywall_impression', 0, '2026-08-27T12:30:00.000Z', '{}'),
  ('proj_exp', 'evt_exp_c4', 'app_exp_ios', 'cus_exp_c4', 'user_c4', 'paywall_impression', 0, '2026-08-28T09:00:00.000Z', '{}'),
  ('proj_exp', 'evt_exp_c5', 'app_exp_ios', 'cus_exp_c5', 'user_c5', 'custom_paywall_impression', 1, '2026-08-28T12:30:00.000Z', '{}');

insert into events (id, project_id, customer_id, type, environment, app_id, payload, event_timestamp_ms) values
  ('evt_exp_billing', 'proj_exp', 'cus_exp_c2', 'BILLING_ISSUE', 'production', 'app_exp_ios',
   '{"api_version":"1.0","event":{"type":"BILLING_ISSUE","store":"APP_STORE","product_id":"com.exp.monthly"}}',
   1787000000000);

-- The differential's write projects: one offering each and an audience to reference.
insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_exp_a_trial', 'proj_exp_a', 'a_trial', 'A trial', 0, null, 'active', '2026-01-03T00:00:09.000Z'),
  ('ofr_exp_b_trial', 'proj_exp_b', 'b_trial', 'B trial', 0, null, 'active', '2026-01-03T00:00:10.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkg_exp_a_trial', 'ofr_exp_a_trial', '$rc_weekly', 'Weekly', 0, '2026-01-04T00:00:08.000Z'),
  ('pkg_exp_b_trial', 'ofr_exp_b_trial', '$rc_weekly', 'Weekly', 0, '2026-01-04T00:00:09.000Z');

insert into package_products (package_id, product_id) values
  ('pkg_exp_a_trial', 'prod_exp_a_monthly'),
  ('pkg_exp_b_trial', 'prod_exp_b_monthly');

-- `proj_exp_live` — the differential's estimate fixture: its customers are seen relative to the
-- database's `now()`, so the seven-day window counts them whenever the two servers run (the
-- fixed-clock suite does not read this project).
insert into projects (id, name) values ('proj_exp_live', 'Live estimate');

insert into memberships (user_id, project_id, role) values ('usr_admin', 'proj_exp_live', 'admin');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country,
                       last_seen_platform) values
  ('cus_live_us1', 'proj_exp_live', 'live_us1', '2026-08-30T12:00:00.000Z', '2026-08-31T12:00:00.000Z', 'US', 'iOS'),
  ('cus_live_us2', 'proj_exp_live', 'live_us2', '2026-08-30T12:00:00.000Z', '2026-08-31T12:00:00.000Z', 'US', 'iOS'),
  ('cus_live_us3', 'proj_exp_live', 'live_us3', '2026-08-30T12:00:00.000Z', '2026-08-31T12:00:00.000Z', 'US', 'android'),
  ('cus_live_de1', 'proj_exp_live', 'live_de1', '2026-08-30T12:00:00.000Z', '2026-08-31T12:00:00.000Z', 'DE', 'android'),
  ('cus_live_de2', 'proj_exp_live', 'live_de2', '2026-08-30T12:00:00.000Z', '2026-08-31T12:00:00.000Z', 'DE', 'iOS'),
  ('cus_live_de3', 'proj_exp_live', 'live_de3', '2026-08-30T12:00:00.000Z', '2026-08-31T12:00:00.000Z', 'DE', 'iOS');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at)
select 'proj_exp_live', original_app_user_id, id, '2026-08-30T12:00:00.000Z'
from customers where project_id = 'proj_exp_live';
