-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/organizations.rs`, applied after the schema. The clock of the test
-- is 2026-09-01T12:00:00Z for writes; every seeded row has a fixed timestamp.
--
-- Organizations: Acme Inc. (owner, admin, member, a custom-role developer and a deactivated member,
-- two projects, 25 seats), Empty (no projects), Other (another tenant), Locked (single sign-on
-- enforced on example.com) and one organization per Cloud plan (none, pro, enterprise and the old
-- "standard" name). All dashboard sessions are valid until 2027.
--
-- Custom roles: `role_catalog` (products + entitlements, every project of Acme), `role_project`
-- (the overview metrics, Second only) and `role_other` (Other's organization). `usr_org_dev` holds
-- `role_catalog` in proj_org_a and `role_project` in proj_org_b, both assigned by hand (no
-- `ee_membership_sources` row), exactly like the dashboard assigns them.

insert into users (id, email, name, password_hash, email_verified_at) values
  ('usr_org_owner', 'owner@example.com', 'Owner', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_admin', 'admin@example.com', 'Admin', null, '2026-01-01T00:00:00.000Z'),
  ('usr_org_member', 'member@example.com', 'Member', null, '2026-01-01T00:00:00.000Z'),
  ('usr_org_dev', 'dev@example.com', 'Dev', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_outsider', 'outsider@example.com', 'Outsider', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_inactive', 'inactive@example.com', 'Inactive', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_invitee', 'invitee@example.com', 'Invitee', null, '2026-01-01T00:00:00.000Z'),
  ('usr_org_invitee2', 'invitee2@example.com', 'Invitee Two', null, '2026-01-01T00:00:00.000Z'),
  ('usr_org_enforced', 'enforced@example.com', 'Enforced', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_enforced_sso', 'sso@example.com', 'SSO', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_plan_none', 'none@example.com', 'None', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_plan_pro', 'pro@example.com', 'Pro', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_plan_ent', 'enterprise@example.com', 'Enterprise', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_org_plan_standard', 'standard@example.com', 'Standard', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id) values
  ('proj_org_a', 'Scanner', 'usr_org_owner'),
  ('proj_org_b', 'Second', 'usr_org_owner'),
  ('proj_org_free', 'Free', 'usr_org_outsider'),
  ('proj_org_other', 'Other', 'usr_org_outsider');

insert into memberships (user_id, project_id, role) values
  ('usr_org_owner', 'proj_org_a', 'admin'),
  ('usr_org_admin', 'proj_org_a', 'admin'),
  ('usr_org_member', 'proj_org_a', 'viewer'),
  ('usr_org_dev', 'proj_org_a', 'role_catalog'),
  ('usr_org_inactive', 'proj_org_a', 'viewer'),
  ('usr_org_owner', 'proj_org_b', 'admin'),
  ('usr_org_dev', 'proj_org_b', 'role_project'),
  ('usr_org_outsider', 'proj_org_free', 'admin'),
  ('usr_org_owner', 'proj_org_free', 'admin'),
  ('usr_org_admin', 'proj_org_free', 'viewer'),
  ('usr_org_outsider', 'proj_org_other', 'admin');

insert into ee_organizations (id, name, region, audit_retention_days, sso_enforced, seats, billing_email, created_by, created_at, updated_at) values
  ('org_acme', 'Acme Inc.', 'us', 90, 0, 25, 'billing@example.com', 'usr_org_owner', '2026-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z'),
  ('org_empty', 'Empty', 'us', null, 0, null, null, 'usr_org_owner', '2026-01-03T00:00:00.000Z', '2026-01-03T00:00:00.000Z'),
  ('org_other', 'Other Org', 'us', null, 0, null, null, 'usr_org_outsider', '2026-01-04T00:00:00.000Z', '2026-01-04T00:00:00.000Z'),
  ('org_enforced', 'Locked', 'us', null, 1, null, null, 'usr_org_owner', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z'),
  ('org_plan_none', 'None plan', 'us', null, 0, null, null, 'usr_org_plan_none', '2026-01-06T00:00:00.000Z', '2026-01-06T00:00:00.000Z'),
  ('org_plan_pro', 'Pro plan', 'us', null, 0, null, null, 'usr_org_plan_pro', '2026-01-07T00:00:00.000Z', '2026-01-07T00:00:00.000Z'),
  ('org_plan_ent', 'Enterprise plan', 'us', null, 0, null, null, 'usr_org_plan_ent', '2026-01-08T00:00:00.000Z', '2026-01-08T00:00:00.000Z'),
  ('org_plan_standard', 'Standard plan', 'us', null, 0, null, null, 'usr_org_plan_standard', '2026-01-09T00:00:00.000Z', '2026-01-09T00:00:00.000Z');

insert into ee_org_members (org_id, user_id, role, source, active, sso_groups, created_at) values
  ('org_acme', 'usr_org_owner', 'owner', 'manual', 1, '[]', '2026-01-01T00:00:00.000Z'),
  ('org_acme', 'usr_org_admin', 'admin', 'manual', 1, '[]', '2026-01-01T00:01:00.000Z'),
  ('org_acme', 'usr_org_member', 'member', 'manual', 1, '[]', '2026-01-01T00:02:00.000Z'),
  ('org_acme', 'usr_org_dev', 'member', 'project', 1, '[]', '2026-01-01T00:03:00.000Z'),
  ('org_acme', 'usr_org_inactive', 'member', 'manual', 0, '[]', '2026-01-01T00:04:00.000Z'),
  ('org_empty', 'usr_org_owner', 'owner', 'manual', 1, '[]', '2026-01-03T00:00:00.000Z'),
  ('org_other', 'usr_org_outsider', 'owner', 'manual', 1, '[]', '2026-01-04T00:00:00.000Z'),
  ('org_enforced', 'usr_org_owner', 'owner', 'manual', 1, '[]', '2026-01-05T00:00:00.000Z'),
  ('org_enforced', 'usr_org_enforced', 'member', 'manual', 1, '[]', '2026-01-05T00:01:00.000Z'),
  ('org_plan_none', 'usr_org_plan_none', 'owner', 'manual', 1, '[]', '2026-01-06T00:00:00.000Z'),
  ('org_plan_pro', 'usr_org_plan_pro', 'owner', 'manual', 1, '[]', '2026-01-07T00:00:00.000Z'),
  ('org_plan_ent', 'usr_org_plan_ent', 'owner', 'manual', 1, '[]', '2026-01-08T00:00:00.000Z'),
  ('org_plan_standard', 'usr_org_plan_standard', 'owner', 'manual', 1, '[]', '2026-01-09T00:00:00.000Z');

insert into ee_org_projects (project_id, org_id, region, added_at) values
  ('proj_org_a', 'org_acme', 'us', '2026-01-10T00:00:00.000Z'),
  ('proj_org_b', 'org_acme', 'us', '2026-01-11T00:00:00.000Z');

insert into ee_custom_roles (id, org_id, project_id, name, description, scopes, created_at, updated_at) values
  ('role_catalog', 'org_acme', null, 'Catalog viewer', 'Reads products and entitlements',
   '["project_configuration:entitlements:read","project_configuration:entitlements:read_write","project_configuration:products:read"]',
   '2026-01-12T00:00:00.000Z', '2026-01-12T00:00:00.000Z'),
  ('role_project', 'org_acme', 'proj_org_b', 'B only', null,
   '["charts_metrics:overview:read"]', '2026-01-13T00:00:00.000Z', '2026-01-13T00:00:00.000Z'),
  ('role_other', 'org_other', null, 'Other role', null,
   '["project_configuration:products:read"]', '2026-01-14T00:00:00.000Z', '2026-01-14T00:00:00.000Z');

insert into billing_accounts (user_id, plan, status, updated_at) values
  ('usr_org_owner', 'pro', 'active', '2026-01-01T00:00:00.000Z'),
  ('usr_org_plan_none', 'none', 'none', '2026-01-06T00:00:00.000Z'),
  ('usr_org_plan_pro', 'pro', 'active', '2026-01-07T00:00:00.000Z'),
  ('usr_org_plan_ent', 'enterprise', 'active', '2026-01-08T00:00:00.000Z'),
  ('usr_org_plan_standard', 'standard', 'active', '2026-01-09T00:00:00.000Z');

insert into sessions (id, user_id, expires_at, created_at, last_seen_at) values
  ('sess_org_owner', 'usr_org_owner', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_admin', 'usr_org_admin', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_member', 'usr_org_member', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_dev', 'usr_org_dev', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_outsider', 'usr_org_outsider', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_inactive', 'usr_org_inactive', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_invitee', 'usr_org_invitee', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_enforced', 'usr_org_enforced', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_enforced_sso', 'usr_org_enforced_sso', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_plan_none', 'usr_org_plan_none', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_plan_pro', 'usr_org_plan_pro', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_plan_ent', 'usr_org_plan_ent', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_plan_standard', 'usr_org_plan_standard', '2027-09-30T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('sess_org_expired', 'usr_org_owner', '2026-09-01T11:59:59.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');

insert into ee_sso_connections (id, org_id, kind, name, enabled, config) values
  ('conn_enforced', 'org_enforced', 'oidc', 'Test IdP', 1,
   '{"issuer":"https://idp.example.com","client_id":"client"}');

insert into ee_sso_domains (domain, org_id, token, verified_at) values
  ('example.com', 'org_enforced', 'token', '2026-01-05T00:00:00.000Z');

-- The same person, once with a plain password session (sess_org_enforced) and once with a session
-- that began with the organization's SSO (sess_org_enforced_sso).
insert into ee_org_members (org_id, user_id, role, source, active, sso_groups, created_at) values
  ('org_enforced', 'usr_org_enforced_sso', 'member', 'sso', 1, '{}', '2026-01-05T00:02:00.000Z');

insert into ee_sso_sessions (session_id, org_id, connection_id, user_id) values
  ('sess_org_enforced_sso', 'org_enforced', 'conn_enforced', 'usr_org_enforced_sso');
