-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/scim.rs`, applied after the schema. The clock of the test is
-- 2026-09-01T12:00:00Z for writes; every seeded row has a fixed timestamp.
--
-- Acme Inc.: owner@acme.test owns it, alice@acme.test signed up with a password and confirmed her
-- address, and the organization verified acme.test. A role mapping gives the SCIM group "Eng" the
-- Viewer role in the organization's project. Other Org is another tenant with a token of its own.

insert into users (id, email, name, password_hash, email_verified_at) values
  ('usr_scim_owner', 'owner@acme.test', 'Owner', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_scim_alice', 'alice@acme.test', 'Alice', 'pbkdf2$seed', '2026-01-01T00:01:00.000Z'),
  ('usr_scim_other', 'owner@globex.test', 'Globex Owner', 'pbkdf2$seed', '2026-01-01T00:02:00.000Z');

insert into projects (id, name, owner_user_id) values
  ('proj_scim_acme', 'Scanner', 'usr_scim_owner'),
  ('proj_scim_other', 'Globex', 'usr_scim_other');

insert into memberships (user_id, project_id, role) values
  ('usr_scim_owner', 'proj_scim_acme', 'admin'),
  ('usr_scim_other', 'proj_scim_other', 'admin');

insert into sessions (id, user_id, expires_at, created_at, last_seen_at, method) values
  ('sess_scim_owner', 'usr_scim_owner', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password'),
  ('sess_scim_alice', 'usr_scim_alice', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password'),
  ('sess_scim_other', 'usr_scim_other', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password');

insert into ee_organizations (id, name, region, created_by, created_at, updated_at) values
  ('org_scim_acme', 'Acme', 'us', 'usr_scim_owner', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('org_scim_other', 'Globex', 'us', 'usr_scim_other', '2026-01-03T00:00:00.000Z', '2026-01-03T00:00:00.000Z');

insert into ee_org_members (org_id, user_id, role, source, active, sso_groups, created_at) values
  ('org_scim_acme', 'usr_scim_owner', 'owner', 'manual', 1, '[]', '2026-01-01T00:00:00.000Z'),
  ('org_scim_acme', 'usr_scim_alice', 'member', 'manual', 1, '[]', '2026-01-01T00:01:00.000Z'),
  ('org_scim_other', 'usr_scim_other', 'owner', 'manual', 1, '[]', '2026-01-03T00:00:00.000Z');

insert into ee_org_projects (project_id, org_id, region, added_at) values
  ('proj_scim_acme', 'org_scim_acme', 'us', '2026-01-04T00:00:00.000Z'),
  ('proj_scim_other', 'org_scim_other', 'us', '2026-01-04T00:00:00.000Z');

insert into ee_sso_domains (domain, org_id, token, verified_at, created_at) values
  ('acme.test', 'org_scim_acme', 'token_acme_scim', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z'),
  ('globex.test', 'org_scim_other', 'token_globex_scim', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z');

insert into ee_role_mappings (id, org_id, group_name, group_key, project_id, role, created_at) values
  ('map_scim_eng', 'org_scim_acme', 'Engineering', 'engineering', 'proj_scim_acme', 'viewer', '2026-01-06T00:00:00.000Z');
