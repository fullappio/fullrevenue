-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/assistant.rs`, applied after the schema. One project with three
-- roles, a second project for cross-project 404s, an offering and a customer alias for the @
-- mention picker, a Durable Object conversation and another member's conversation. The request
-- clock is 2026-09-01T12:00:00Z.

insert into projects (id, name) values
  ('proj_ai', 'Scanner'),
  ('proj_other', 'Other');

insert into users (id, email, name) values
  ('usr_ai_admin', 'ada@example.com', 'Ada Lovelace'),
  ('usr_ai_dev', 'dev@example.com', 'Grace Hopper'),
  ('usr_ai_viewer', 'vic@example.com', 'Vic Viewer'),
  ('usr_ai_other', 'eve@example.com', 'Eve Other');

insert into memberships (user_id, project_id, role) values
  ('usr_ai_admin', 'proj_ai', 'admin'),
  ('usr_ai_dev', 'proj_ai', 'developer'),
  ('usr_ai_viewer', 'proj_ai', 'viewer'),
  ('usr_ai_admin', 'proj_other', 'viewer'),
  ('usr_ai_other', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_ai_admin', 'usr_ai_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_ai_dev', 'usr_ai_dev', '2027-09-30T00:00:00.000Z'),
  ('sess_ai_viewer', 'usr_ai_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_ai_other', 'usr_ai_other', '2027-09-30T00:00:00.000Z');

-- sha256("sk_ai_all")
insert into api_keys (id, project_id, name, hash, prefix, permissions, created_at) values
  ('key_ai_all', 'proj_ai', 'Everything', '04e4b7055044b8bee3152d99ce5751fae104ddb3f193a0a0b69ebead78167e89', 'sk_ai', '["*"]', '2026-01-01T00:00:00.000Z');

insert into offerings (id, project_id, lookup_key, display_name, is_current, created_at) values
  ('off_ai_default', 'proj_ai', 'default', 'Default', 1, '2026-01-01T00:00:00.000Z'),
  ('off_ai_pro', 'proj_ai', 'pro', 'Pro', 0, '2026-01-02T00:00:00.000Z');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cus_ai_wren', 'proj_ai', 'wren_ios', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_ai', 'wren_ios', 'cus_ai_wren', '2026-01-01T00:00:00.000Z');

insert into ai_conversations (id, project_id, user_id, title, runtime, created_at, updated_at) values
  ('aic_other_member', 'proj_ai', 'usr_ai_dev', 'Dev answer', 'postgres', '2026-08-31T09:00:00.000Z', '2026-08-31T09:00:00.000Z'),
  ('aic_durable', 'proj_ai', 'usr_ai_admin', 'Cloud conversation', 'durable_object', '2026-08-31T10:00:00.000Z', '2026-08-31T10:00:00.000Z'),
  ('aic_foreign', 'proj_other', 'usr_ai_other', 'Other project', 'postgres', '2026-08-31T11:00:00.000Z', '2026-08-31T11:00:00.000Z');
