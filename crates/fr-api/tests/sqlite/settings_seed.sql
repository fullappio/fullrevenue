-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for the settings/audit/export tests (`crates/fr-api/src/settings.rs`). Clock:
-- 2026-09-01T12:00:00Z. Every session is valid until 2027.

insert into users (id, email, name, password_hash, email_verified_at) values
  ('usr_set_owner', 'owner@example.com', 'Owner', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_set_admin', 'admin@example.com', 'Admin', null, '2026-01-01T00:00:00.000Z'),
  ('usr_set_dev', 'dev@example.com', 'Dev', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z'),
  ('usr_set_viewer', 'viewer@example.com', 'Viewer', null, '2026-01-01T00:00:00.000Z'),
  ('usr_set_outsider', 'outsider@example.com', 'Outsider', 'pbkdf2$seed', '2026-01-01T00:00:00.000Z');

insert into sessions (id, user_id, expires_at) values
  ('sess_set_owner', 'usr_set_owner', '2027-01-01T00:00:00.000Z'),
  ('sess_set_admin', 'usr_set_admin', '2027-01-01T00:00:00.000Z'),
  ('sess_set_dev', 'usr_set_dev', '2027-01-01T00:00:00.000Z'),
  ('sess_set_viewer', 'usr_set_viewer', '2027-01-01T00:00:00.000Z'),
  ('sess_set_outsider', 'usr_set_outsider', '2027-01-01T00:00:00.000Z');

insert into projects (id, name, owner_user_id, transfer_behavior, sandbox_transfer_behavior, sandbox_testing_access, sandbox_testers) values
  ('proj_set', 'Scanner Pro', 'usr_set_owner', 'transfer', 'keep', 'allowlist', '["tester-1","tester-2"]'),
  ('proj_set_other', 'Other', 'usr_set_outsider', 'transfer', null, 'anybody', '[]');

insert into memberships (user_id, project_id, role) values
  ('usr_set_owner', 'proj_set', 'admin'),
  ('usr_set_admin', 'proj_set', 'admin'),
  ('usr_set_dev', 'proj_set', 'developer'),
  ('usr_set_viewer', 'proj_set', 'viewer'),
  ('usr_set_outsider', 'proj_set_other', 'admin');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cust_set_blocked', 'proj_set', 'blocked_user', '2026-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z');

insert into customer_aliases (project_id, app_user_id, customer_id) values
  ('proj_set', 'blocked_user', 'cust_set_blocked');

insert into blocked_customers (project_id, app_user_id, note, blocked_by, blocked_at) values
  ('proj_set', 'blocked_user', 'Fraud', 'usr_set_owner', '2026-08-01T10:00:00.000Z');

insert into audit_logs (id, project_id, action_type, target_type, target_identifier, actor_type, actor_identifier, additional_data, occurred_at) values
  ('log_set_1', 'proj_set', 'product_created', 'product', 'prod_1', 'user', 'usr_set_owner', '{"method":"POST","status":201}', '2026-08-30T09:00:00.000Z'),
  ('log_set_2', 'proj_set', 'product_updated', 'product', 'prod_1', 'api_key', 'key_set', '{"method":"POST","status":200}', '2026-08-31T09:00:00.000Z'),
  ('log_set_3', 'proj_set', 'project_updated', 'project', 'proj_set', 'user', 'usr_set_admin', '{"method":"PATCH","status":200}', '2026-09-01T09:00:00.000Z');

insert into invites (id, project_id, email, role, token_hash, invited_by, expires_at, last_sent_at, created_at) values
  ('inv_set_open', 'proj_set', 'invitee@example.com', 'developer', 'hash_open', 'usr_set_owner', '2026-09-05T00:00:00.000Z', '2026-08-29T00:00:00.000Z', '2026-08-29T00:00:00.000Z'),
  ('inv_set_expired', 'proj_set', 'expired@example.com', 'viewer', 'hash_expired', 'usr_set_owner', '2026-08-30T00:00:00.000Z', '2026-08-23T00:00:00.000Z', '2026-08-23T00:00:00.000Z');

insert into verified_pages (project_id, slug, display_name, chart_type, metrics, status, created_at, updated_at) values
  ('proj_set_other', 'taken', 'Taken', 'number_sparkline',
   '[{"id":"mrr","visible":true},{"id":"revenue","visible":true},{"id":"active_subscriptions","visible":true},{"id":"active_trials","visible":true},{"id":"new_customers","visible":true},{"id":"active_users","visible":true}]',
   'published', '2026-08-01T00:00:00.000Z', '2026-08-01T00:00:00.000Z');

insert into ee_organizations (id, name, region, audit_retention_days, sso_enforced, seats, billing_email, created_by, created_at, updated_at) values
  ('org_set', 'Settings Org', 'us', 90, 0, 10, 'billing@example.com', 'usr_set_owner', '2026-01-01T00:00:00.000Z', '2026-01-02T00:00:00.000Z');

insert into ee_org_members (org_id, user_id, role, source, active, sso_groups, created_at) values
  ('org_set', 'usr_set_owner', 'owner', 'manual', 1, '[]', '2026-01-01T00:00:00.000Z'),
  ('org_set', 'usr_set_admin', 'admin', 'manual', 1, '[]', '2026-01-01T00:01:00.000Z'),
  ('org_set', 'usr_set_dev', 'member', 'project', 1, '[]', '2026-01-01T00:02:00.000Z');

insert into ee_org_projects (project_id, org_id, region, added_at) values
  ('proj_set', 'org_set', 'us', '2026-01-10T00:00:00.000Z');

insert into ee_custom_roles (id, org_id, project_id, name, description, scopes, created_at, updated_at) values
  ('role_set_support', 'org_set', null, 'Support', null, '["customer_information:customers:read"]', '2026-01-12T00:00:00.000Z', '2026-01-12T00:00:00.000Z');

insert into ee_org_audit_logs (id, org_id, action, actor_type, actor_id, target_type, target_id, data, occurred_at) values
  ('oal_set_1', 'org_set', 'member_added', 'user', 'usr_set_owner', 'organization_member', 'usr_set_admin', '{"role":"admin"}', '2026-08-31T08:00:00.000Z');

-- Old rows the retention purge removes (90-day retention at 2026-09-01).
insert into audit_logs (id, project_id, action_type, target_type, target_identifier, actor_type, actor_identifier, additional_data, occurred_at) values
  ('log_set_old', 'proj_set', 'product_deleted', 'product', 'prod_old', 'user', 'usr_set_owner', '{}', '2025-01-01T00:00:00.000Z');

insert into ee_org_audit_logs (id, org_id, action, actor_type, target_type, data, occurred_at) values
  ('oal_set_old', 'org_set', 'role_deleted', 'user', 'custom_role', '{}', '2025-01-01T00:00:00.000Z');
