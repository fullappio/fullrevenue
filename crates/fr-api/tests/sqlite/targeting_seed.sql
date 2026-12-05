-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/targeting.rs`, applied after the schema.
--
-- Two projects:
--   proj_trgt      the targeting fixture: a catalog (two apps, four offerings of which one is
--                  archived, packages and products), seven audiences, nine rules (two inactive or
--                  outside their window, one pointing at an archived offering), customers whose
--                  stored fields and attributes decide the rules, an offering override, an
--                  experiment enrolment, and the dashboard principals.
--   proj_trgt_open a second project whose only rule has no audience: it matches everyone, even a
--                  request without a customer.
--   proj_other     the cross-project 404s.
--
-- The test clock is 2026-09-01T12:00:00Z and the differential's servers run at the real time
-- (2026-11-30 in this repository's environment). Every window is far from both: `trgtexpired` ended
-- 2026-08-01, `trgtfuture` starts 2026-12-15. Timestamps are fixed so every golden assertion is
-- stable.

insert into projects (id, name) values
  ('proj_trgt', 'Targeting'),
  ('proj_trgt_open', 'Targeting open'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_member', 'member@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_trgt', 'admin'),
  ('usr_viewer', 'proj_trgt', 'viewer'),
  ('usr_member', 'proj_trgt', 'member'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_member', 'usr_member', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

-- sha256('sk_targeting_read') / sha256('sk_targeting_none')
insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_targeting_read', 'proj_trgt', 'offerings read',
   '62bde915a43d34a55bde6c2111f6b593d909abf13cb215fd03315d48a41ff25f', 'sk_targ', '["project_configuration:offerings:read"]'),
  ('key_targeting_none', 'proj_trgt', 'none',
   '687ecbe818dc502b8ea105f7e44295779431b7bcb807f4eed9fff75e09a3ce24', 'sk_none', '[]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_trgt_ios', 'proj_trgt', 'Scanner iOS', 'app_store', 'com.example.scanner', 'appl_trgt_ios012345', '{}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_trgt_play', 'proj_trgt', 'Scanner Play', 'play_store', null, 'goog_trgt_play01234', '{}', '{}', '2026-01-01T00:00:01.000Z'),
  ('app_trgt_open', 'proj_trgt_open', 'Open iOS', 'app_store', 'com.example.open', 'appl_trgt_open01234', '{}', '{}', '2026-01-01T00:00:02.000Z'),
  ('app_other', 'proj_other', 'Other iOS', 'app_store', 'com.example.other', 'appl_trgt_other0123', '{}', '{}', '2026-01-01T00:00:03.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_trgt_monthly', 'proj_trgt', 'app_trgt_ios', 'com.app.monthly', 'subscription', 'Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_trgt_annual', 'proj_trgt', 'app_trgt_ios', 'com.app.annual', 'subscription', 'Annual', 'P1Y', 'active', '2026-01-02T00:00:01.000Z'),
  ('prod_trgt_trial', 'proj_trgt', 'app_trgt_ios', 'com.app.trial', 'subscription', 'Trial', 'P1W', 'active', '2026-01-02T00:00:02.000Z'),
  ('prod_trgt_play', 'proj_trgt', 'app_trgt_play', 'play_monthly', 'subscription', 'Play monthly', 'P1M', 'active', '2026-01-02T00:00:03.000Z'),
  ('prod_open_monthly', 'proj_trgt_open', 'app_trgt_open', 'open.monthly', 'subscription', 'Open monthly', 'P1M', 'active', '2026-01-02T00:00:04.000Z'),
  ('prod_other_monthly', 'proj_other', 'app_other', 'other.monthly', 'subscription', 'Other monthly', 'P1M', 'active', '2026-01-02T00:00:05.000Z');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_trgt_default', 'proj_trgt', 'default', 'Standard', 1, null, 'active', '2026-01-03T00:00:00.000Z'),
  ('ofr_trgt_premium', 'proj_trgt', 'premium', 'Premium', 0, '{"tier":2}', 'active', '2026-01-03T00:00:01.000Z'),
  ('ofr_trgt_trial', 'proj_trgt', 'trial', 'Trial', 0, null, 'active', '2026-01-03T00:00:02.000Z'),
  ('ofr_trgt_legacy', 'proj_trgt', 'legacy', 'Legacy', 0, null, 'archived', '2026-01-03T00:00:03.000Z'),
  ('ofr_trgt_alt', 'proj_trgt', 'alternate', 'Alternate', 0, null, 'active', '2026-01-03T00:00:04.000Z'),
  ('ofr_open_default', 'proj_trgt_open', 'open_default', 'Open standard', 1, null, 'active', '2026-01-03T00:00:05.000Z'),
  ('ofr_open_rule', 'proj_trgt_open', 'open_rule', 'Open rule', 0, null, 'active', '2026-01-03T00:00:06.000Z'),
  ('ofr_other_default', 'proj_other', 'other', 'Other', 1, null, 'active', '2026-01-03T00:00:07.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkg_trgt_default', 'ofr_trgt_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:00.000Z'),
  ('pkg_trgt_premium', 'ofr_trgt_premium', '$rc_annual', 'Annual', 0, '2026-01-04T00:00:01.000Z'),
  ('pkg_trgt_trial', 'ofr_trgt_trial', '$rc_weekly', 'Weekly', 0, '2026-01-04T00:00:02.000Z'),
  ('pkg_open_default', 'ofr_open_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:03.000Z'),
  ('pkg_open_rule', 'ofr_open_rule', '$rc_annual', 'Annual', 0, '2026-01-04T00:00:04.000Z'),
  ('pkg_other_default', 'ofr_other_default', '$rc_monthly', 'Monthly', 0, '2026-01-04T00:00:05.000Z');

insert into package_products (package_id, product_id) values
  ('pkg_trgt_default', 'prod_trgt_monthly'),
  ('pkg_trgt_default', 'prod_trgt_play'),
  ('pkg_trgt_premium', 'prod_trgt_annual'),
  ('pkg_trgt_trial', 'prod_trgt_trial'),
  ('pkg_open_default', 'prod_open_monthly'),
  ('pkg_open_rule', 'prod_open_monthly'),
  ('pkg_other_default', 'prod_other_monthly');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('ent_trgt_pro', 'proj_trgt', 'pro', 'Pro', 'active', '2026-01-05T00:00:00.000Z'),
  ('ent_open_pro', 'proj_trgt_open', 'pro', 'Pro', 'active', '2026-01-05T00:00:01.000Z'),
  ('ent_other_pro', 'proj_other', 'pro', 'Pro', 'active', '2026-01-05T00:00:02.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_trgt_pro', 'prod_trgt_monthly'),
  ('ent_trgt_pro', 'prod_trgt_annual'),
  ('ent_trgt_pro', 'prod_trgt_trial'),
  ('ent_trgt_pro', 'prod_trgt_play'),
  ('ent_open_pro', 'prod_open_monthly'),
  ('ent_other_pro', 'prod_other_monthly');

-- The customers whose stored fields and attributes decide the rules.
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country,
                       last_seen_platform, last_seen_app_version, last_seen_sdk_version, offering_override_id) values
  ('cus_trgt_us', 'proj_trgt', 'user_us', '2026-01-06T00:00:00.000Z', '2026-01-07T00:00:00.000Z', 'us', 'iOS', '1.2.0', null, null),
  ('cus_trgt_de', 'proj_trgt', 'user_de', '2026-01-06T00:01:00.000Z', '2026-01-07T00:01:00.000Z', 'DE', 'android', null, null, null),
  ('cus_trgt_vip', 'proj_trgt', 'user_vip', '2026-01-06T00:02:00.000Z', '2026-01-07T00:02:00.000Z', null, null, null, null, null),
  ('cus_trgt_legacy', 'proj_trgt', 'user_legacy', '2026-01-06T00:03:00.000Z', '2026-01-07T00:03:00.000Z', null, null, null, null, null),
  ('cus_trgt_override', 'proj_trgt', 'user_override', '2026-01-06T00:04:00.000Z', '2026-01-07T00:04:00.000Z', 'us', null, null, null, 'ofr_trgt_premium'),
  ('cus_trgt_sdk', 'proj_trgt', 'user_sdk', '2026-01-06T00:05:00.000Z', '2026-01-07T00:05:00.000Z', null, null, null, '5.0.0', null),
  ('cus_trgt_exp', 'proj_trgt', 'user_exp', '2026-01-06T00:06:00.000Z', '2026-01-07T00:06:00.000Z', null, null, null, null, null),
  ('cus_trgt_exp_rule', 'proj_trgt', 'user_exp_rule', '2026-01-06T00:07:00.000Z', '2026-01-07T00:07:00.000Z', 'us', null, null, null, null),
  ('cus_trgt_plain', 'proj_trgt', 'user_plain', '2026-01-06T00:08:00.000Z', '2026-01-07T00:08:00.000Z', null, null, null, null, null),
  ('cus_trgt_fr', 'proj_trgt', 'user_fr', '2026-01-06T00:09:00.000Z', '2026-01-07T00:09:00.000Z', 'fr', null, null, null, null);

insert into customer_aliases (project_id, app_user_id, customer_id, created_at)
select 'proj_trgt', original_app_user_id, id, '2026-01-06T00:00:00.000Z'
from customers where project_id = 'proj_trgt';

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_trgt_vip', 'plan', 'vip', 1767744000000),
  ('cus_trgt_legacy', 'plan', 'legacy', 1767744000100),
  ('cus_trgt_us', '$email', 'us@example.com', 1767744000200);

-- Saved audiences; `rulesMatch` ORs the groups and ANDs their conditions.
insert into audiences (id, project_id, name, rules, created_at, updated_at) values
  ('audtrgtus00001', 'proj_trgt', 'US customers',
   '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"US"}]}]}', '2026-01-08T00:00:00.000Z', null),
  ('audtrgtand0001', 'proj_trgt', 'Android',
   '{"groups":[{"conditions":[{"field":"platform","operator":"is","value":"android"}]}]}', '2026-01-08T00:00:01.000Z', null),
  ('audtrgtsdk0001', 'proj_trgt', 'SDK 4.9+',
   '{"groups":[{"conditions":[{"field":"sdkVersion","operator":"greaterThan","value":"4.9"}]}]}', '2026-01-08T00:00:02.000Z', null),
  ('audtrgtstore01', 'proj_trgt', 'US storefront',
   '{"groups":[{"conditions":[{"field":"storefront","operator":"is","value":"US"}]}]}', '2026-01-08T00:00:03.000Z', null),
  ('audtrgtvip0001', 'proj_trgt', 'VIP plan',
   '{"groups":[{"conditions":[{"field":"customAttribute:plan","operator":"is","value":"vip"}]}]}', '2026-01-08T00:00:04.000Z', null),
  ('audtrgtlegacy1', 'proj_trgt', 'Legacy plan',
   '{"groups":[{"conditions":[{"field":"customAttribute:plan","operator":"is","value":"legacy"}]}]}', '2026-01-08T00:00:05.000Z', null),
  ('audtrgtnever01', 'proj_trgt', 'Never seen a purchase',
   '{"groups":[{"conditions":[{"field":"status","operator":"is","value":"never"}]}]}', '2026-01-08T00:00:06.000Z', null),
  ('audtrgtexp0001', 'proj_trgt', 'Nobody new (the experiment only serves its seeded enrolments)',
   '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"ZZ"}]}]}', '2026-01-08T00:00:09.000Z', null),
  ('aud_open_every', 'proj_trgt_open', 'Everyone',
   '{"groups":[]}', '2026-01-08T00:00:07.000Z', null),
  ('audother0000001', 'proj_other', 'Other project audience',
   '{"groups":[{"conditions":[{"field":"country","operator":"is","value":"US"}]}]}', '2026-01-08T00:00:08.000Z', null);

-- The rules, in the order they are tried. `position` 4 and 5 are outside their window, 6 is
-- inactive and 8 serves an archived offering (listed nowhere, so the project's current offering
-- stays). `trgtus00000001` revision 3 proves `targeting.revision` is the column.
insert into targeting_rules (id, project_id, name, audience_id, offering_id, placements, position, state,
                             starts_at, ends_at, revision, created_at) values
  ('trgtandroid001', 'proj_trgt', 'Android first', 'audtrgtand0001', 'ofr_trgt_premium',
   '{"onboarding_end":"ofr_trgt_trial","no_paywall":null}', 0, 'active', null, null, 1, '2026-01-09T00:00:00.000Z'),
  -- `legacy_gate`, `ghost` and `number` are placement values no SDK answer can carry (an archived
  -- offering, an unknown id, a hand-written non-string): the handler drops those entries.
  ('trgtus00000001', 'proj_trgt', 'US first', 'audtrgtus00001', 'ofr_trgt_trial',
   '{"gate":"ofr_trgt_premium","legacy_gate":"ofr_trgt_legacy","ghost":"ofr_ghost","number":3}', 1, 'active', null, null, 3, '2026-01-09T00:00:01.000Z'),
  ('trgtsdk0000001', 'proj_trgt', 'SDK 4.9+', 'audtrgtsdk0001', 'ofr_trgt_alt',
   '{}', 2, 'active', null, null, 1, '2026-01-09T00:00:02.000Z'),
  ('trgtstore00001', 'proj_trgt', 'US storefront', 'audtrgtstore01', 'ofr_trgt_premium',
   '{"store_gate":"ofr_trgt_trial"}', 3, 'active', null, null, 1, '2026-01-09T00:00:03.000Z'),
  ('trgtexpired001', 'proj_trgt', 'Expired window', null, 'ofr_trgt_premium',
   '{}', 4, 'active', null, '2026-08-01T00:00:00.000Z', 1, '2026-01-09T00:00:04.000Z'),
  ('trgtfuture0001', 'proj_trgt', 'Future window', null, 'ofr_trgt_premium',
   '{}', 5, 'active', '2026-12-15T00:00:00.000Z', null, 1, '2026-01-09T00:00:05.000Z'),
  ('trgtinactive01', 'proj_trgt', 'Inactive', null, 'ofr_trgt_premium',
   '{}', 6, 'inactive', null, null, 1, '2026-01-09T00:00:06.000Z'),
  -- Inside its window for both the fixed test clock (2026-09-01) and the differential's real clock
  -- (2026-11-30): `starts_at <= now < ends_at`.
  ('trgtvip0000001', 'proj_trgt', 'VIP', 'audtrgtvip0001', 'ofr_trgt_alt',
   '{"vip_gate":"ofr_trgt_premium"}', 7, 'active', '2026-08-01T00:00:00.000Z', '2026-12-15T00:00:00.000Z', 1, '2026-01-09T00:00:07.000Z'),
  ('trgtlegacy0001', 'proj_trgt', 'Legacy offering', 'audtrgtlegacy1', 'ofr_trgt_legacy',
   '{}', 8, 'active', null, null, 1, '2026-01-09T00:00:08.000Z'),
  ('trgtother00001', 'proj_other', 'Other rule', 'audother0000001', 'ofr_other_default',
   '{}', 0, 'inactive', null, null, 1, '2026-01-09T00:00:09.000Z'),
  ('trgtopen000001', 'proj_trgt_open', 'Everyone gets the rule', 'aud_open_every', 'ofr_open_rule',
   '{"gate":"ofr_open_default"}', 0, 'active', null, null, 2, '2026-01-09T00:00:10.000Z');

-- A running experiment whose enrolled customers get a variant: the Rust slice does not overlay it
-- (the block's recorded gap). `user_exp` matches no rule, `user_exp_rule` matches "US first". Its
-- audience matches nobody, so no other request enrolls and the seeded enrolments are the only
-- experiment customers (a held enrolment is served whatever the audience says).
insert into experiments (id, project_id, name, status, audience_id, enrollment_percent, offering_a, offering_b,
                         started_at, created_at, priority, enrollment, variants) values
  ('exp_trgt_0001', 'proj_trgt', 'Checkout copy', 'running', 'audtrgtexp0001', 100,
   'ofr_trgt_default', 'ofr_trgt_premium', '2026-01-10T00:00:00.000Z', '2026-01-10T00:00:00.000Z', 1, 'new_and_existing',
   '[{"id":"a","name":"Control","offering_id":"ofr_trgt_default","placements":{}},
     {"id":"b","name":"Treatment","offering_id":"ofr_trgt_premium","placements":{"gate":"ofr_trgt_trial"}}]');

insert into experiment_enrollments (experiment_id, customer_id, variant, enrolled_at) values
  ('exp_trgt_0001', 'cus_trgt_exp', 'b', '2026-01-11T00:00:00.000Z'),
  ('exp_trgt_0001', 'cus_trgt_exp_rule', 'b', '2026-01-11T00:00:01.000Z');
