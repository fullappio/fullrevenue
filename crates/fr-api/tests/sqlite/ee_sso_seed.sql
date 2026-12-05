-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/sso.rs`, applied after the schema. The clock of the test is
-- 2026-09-01T12:00:00Z for writes; every seeded row has a fixed timestamp.
--
-- Acme Inc. (owner@acme.test owner, ada@acme.test admin, mia@acme.test member with a project role,
-- cara@contractor.test member on an unverified domain) verified acme.test. Other Org
-- (outsider@other.test owner) verified other.test and holds an unverified claim on beta.test.

insert into users (id, email, name, password_hash, email_verified_at) values
  ('usr_sso_owner', 'owner@acme.test', 'Owner', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_sso_ada', 'ada@acme.test', 'Ada', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_sso_mia', 'mia@acme.test', 'Mia', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_sso_cara', 'cara@contractor.test', 'Cara', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_sso_outsider', 'outsider@other.test', 'Outsider', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id) values
  ('proj_sso_acme', 'Scanner', 'usr_sso_owner');

insert into memberships (user_id, project_id, role) values
  ('usr_sso_owner', 'proj_sso_acme', 'admin'),
  ('usr_sso_mia', 'proj_sso_acme', 'developer'),
  ('usr_sso_cara', 'proj_sso_acme', 'developer');

insert into sessions (id, user_id, expires_at, created_at, last_seen_at, method) values
  ('sess_sso_owner', 'usr_sso_owner', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password'),
  ('sess_sso_ada', 'usr_sso_ada', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password'),
  ('sess_sso_mia', 'usr_sso_mia', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password'),
  ('sess_sso_cara', 'usr_sso_cara', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password'),
  ('sess_sso_outsider', 'usr_sso_outsider', '2027-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z', '2026-01-02T00:00:00.000Z', 'password');

insert into ee_organizations (id, name, region, sso_enforced, created_by, created_at, updated_at) values
  ('org_sso_acme', 'Acme', 'us', 0, 'usr_sso_owner', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z'),
  ('org_sso_other', 'Other Org', 'us', 0, 'usr_sso_outsider', '2026-01-03T00:00:00.000Z', '2026-01-03T00:00:00.000Z');

insert into ee_org_members (org_id, user_id, role, source, active, sso_groups, created_at) values
  ('org_sso_acme', 'usr_sso_owner', 'owner', 'manual', 1, '[]', '2026-01-01T00:00:00.000Z'),
  ('org_sso_acme', 'usr_sso_ada', 'admin', 'manual', 1, '[]', '2026-01-01T00:01:00.000Z'),
  ('org_sso_acme', 'usr_sso_mia', 'member', 'manual', 1, '[]', '2026-01-01T00:02:00.000Z'),
  ('org_sso_acme', 'usr_sso_cara', 'member', 'manual', 1, '[]', '2026-01-01T00:03:00.000Z'),
  ('org_sso_other', 'usr_sso_outsider', 'owner', 'manual', 1, '[]', '2026-01-03T00:00:00.000Z');

insert into ee_org_projects (project_id, org_id, region, added_at) values
  ('proj_sso_acme', 'org_sso_acme', 'us', '2026-01-04T00:00:00.000Z');

insert into ee_sso_domains (domain, org_id, token, verified_at, created_at) values
  ('acme.test', 'org_sso_acme', 'token_acme_seed', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z'),
  ('other.test', 'org_sso_other', 'token_other_seed', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z'),
  ('beta.test', 'org_sso_other', 'token_beta_seed', null, '2026-01-06T00:00:00.000Z');
