-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/web_billing.rs`, applied after the schema.
--
-- The clock of the Rust test is 2026-09-01T12:00:00Z. Timestamps are fixed so every golden
-- assertion is stable; the 30-day funnel window therefore starts at 2026-08-02T12:00:00Z.
--
-- Projects:
--   proj_web     "Web Shop"      no web_domains row yet (GET /web creates slug `web-shop`)
--   proj_custom  "Custom Pages"  a verified custom domain `pay.acme.test`
--   proj_other   "Other"         another project for the 404s
--
-- Apps of proj_web:
--   app_stripe   Stripe, no key (web_config saved), created first
--   app_stripe2  Stripe, a legacy plain `rk_test_…` key (restricted_key), created next
--   app_ios      App Store (not a web provider)
--
-- Purchase links: `spring-sale` (active, 3 checkouts/2 purchases), `legacy` (disabled) and
-- `old-sale` (expired on 2026-08-01).
--
-- Funnels: `fnl_published` (published, no changes), `fnl_changes` (published with a newer draft),
-- `fnl_draft` (never published) and `fnl_broken` (draft without a success step: publish problems).

insert into projects (id, name) values
  ('proj_web', 'Web Shop'),
  ('proj_custom', 'Custom Pages'),
  ('proj_keys', 'Keyed'),
  ('proj_other', 'Other');

insert into users (id, email) values
  ('usr_admin', 'admin@example.com'),
  ('usr_viewer', 'viewer@example.com'),
  ('usr_member', 'member@example.com'),
  ('usr_outsider', 'outsider@example.com');

insert into memberships (user_id, project_id, role) values
  ('usr_admin', 'proj_web', 'admin'),
  ('usr_viewer', 'proj_web', 'viewer'),
  ('usr_member', 'proj_web', 'member'),
  ('usr_admin', 'proj_custom', 'admin'),
  ('usr_admin', 'proj_keys', 'admin'),
  ('usr_outsider', 'proj_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_admin', 'usr_admin', '2027-09-30T00:00:00.000Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00.000Z'),
  ('sess_member', 'usr_member', '2027-09-30T00:00:00.000Z'),
  ('sess_outsider', 'usr_outsider', '2027-09-30T00:00:00.000Z'),
  ('sess_expired', 'usr_admin', '2026-09-01T11:59:59.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_web_rw', 'proj_web', 'web rw', 'd4a4bb3f17f60fbc70539929728700184594b0b190445b10ed1297f6307874f7', 'sk_web_', '["project_configuration:apps:read_write","project_configuration:offerings:read_write","project_configuration:products:read_write","project_configuration:discounts:read_write"]'),
  ('key_disc_read', 'proj_web', 'discounts read', '73e21d0cbbf8516dc39c34de82ae2c160a70408de8e317d2825d171e9593e1bb', 'sk_disc_', '["project_configuration:discounts:read"]'),
  ('key_none', 'proj_web', 'none', 'e032693c838d40fc35da54a0db2c5c2a76fb434e6c79a4f0ec14c160ce7f0528', 'sk_none_', '[]'),
  ('key_other', 'proj_other', 'other', 'e3f9a8967bb609b715cb37ea2bdde04ed8b9f94a1111a166f900b625898bfecc', 'sk_other_', '["*"]');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_stripe', 'proj_web', 'Acme Web', 'stripe', null, 'strp_acme_web', '{}',
   '{}', '2026-01-01T00:00:00.000Z'),
  ('app_stripe2', 'proj_web', 'Acme Web Two', 'stripe', null, 'strp_acme_web_2',
   '{}', '{}', '2026-01-02T00:00:00.000Z'),
  ('app_ios', 'proj_web', 'Acme iOS', 'app_store', 'com.acme.app', 'appl_acme_ios', '{}',
   '{}', '2026-01-03T00:00:00.000Z'),
  ('app_other', 'proj_other', 'Other Stripe', 'stripe', null, 'strp_other', '{}', '{}',
   '2026-01-04T00:00:00.000Z'),
  ('app_restricted', 'proj_keys', 'Restricted', 'stripe', null, 'strp_restricted',
   '{"stripe_secret_key": "rk_test_legacy1234"}', '{}', '2026-01-05T00:00:00.000Z'),
  ('app_connect', 'proj_keys', 'Connected', 'stripe', null, 'strp_connect',
   '{"stripe_connect_mode": "test"}',
   '{"stripe_connect_account_id": "acct_…4321", "stripe_secret_key": "sk_live_…wxyz"}',
   '2026-01-06T00:00:00.000Z');

insert into web_configs (app_id, project_id, config, created_at, updated_at) values
  ('app_stripe', 'proj_web',
   '{"app_name": "Acme", "logo_url": "https://cdn.acme.test/logo.png", "theme": {"background": "#0A0A0A", "text": "#FAFAFA", "accent": "#F7B500", "button_text": "#0A0A0A", "corner_radius": 0}, "terms_url": "https://acme.test/terms", "privacy_url": "https://acme.test/privacy", "support_email": "help@acme.test", "success_mode": "redirect", "success_redirect_url": "https://acme.test/welcome", "success_title": "Welcome", "success_body": "Enjoy", "cancel_url": "https://acme.test/cancel", "app_scheme": "acme", "app_store_url": "https://apps.apple.com/app/id123", "play_store_url": "https://play.google.com/store/apps/details?id=com.acme", "redemption_link_hours": 48}',
   '2026-03-01T00:00:00.000Z', '2026-03-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_web_monthly', 'proj_web', 'app_stripe', 'price_month_123', 'subscription', 'Monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_web_year', 'proj_web', 'app_stripe', 'price_year_123', 'subscription', 'Yearly', 'P1Y', 'active', '2026-01-03T00:00:00.000Z'),
  ('prod_web_once', 'proj_web', 'app_stripe2', 'price_once_123', 'consumable', 'Coins', null, 'active', '2026-01-04T00:00:00.000Z'),
  ('prod_ios', 'proj_web', 'app_ios', 'com.acme.monthly', 'subscription', 'iOS Monthly', 'P1M', 'active', '2026-01-05T00:00:00.000Z');

insert into web_products (product_id, project_id, app_id, stripe_product_id, stripe_price_id, amount_minor, currency, interval, interval_count, trial_days, created_at) values
  ('prod_web_monthly', 'proj_web', 'app_stripe', 'stripe_prod_month', 'price_month_123', 999, 'usd', 'month', 1, 7, '2026-01-02T00:00:00.000Z'),
  ('prod_web_year', 'proj_web', 'app_stripe', 'stripe_prod_year', 'price_year_123', 9999, 'usd', 'year', 1, null, '2026-01-03T00:00:00.000Z'),
  ('prod_web_once', 'proj_web', 'app_stripe2', 'stripe_prod_once', 'price_once_123', 500, 'eur', null, null, null, '2026-01-04T00:00:00.000Z');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_default', 'proj_web', 'default', 'Standard plans', 1, null, 'active', '2026-01-01T00:00:00.000Z'),
  ('ofr_second', 'proj_web', 'second', 'Second plans', 0, null, 'active', '2026-01-01T00:00:01.000Z'),
  ('ofr_ios', 'proj_web', 'ios', 'iOS plans', 0, null, 'active', '2026-01-01T00:00:02.000Z');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_custom', 'proj_custom', 'custom', 'Custom plans', 1, null, 'active', '2026-01-01T00:00:10.000Z'),
  ('ofr_keyed', 'proj_keys', 'keyed', 'Keyed plans', 1, null, 'active', '2026-01-01T00:00:11.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkg_default_monthly', 'ofr_default', '$rc_monthly', 'Monthly', 0, '2026-01-01T00:00:00.000Z'),
  ('pkg_default_annual', 'ofr_default', '$rc_annual', 'Annual', 1, '2026-01-01T00:00:01.000Z'),
  ('pkg_second_coins', 'ofr_second', 'coins', 'Coins', 0, '2026-01-01T00:00:02.000Z'),
  ('pkg_ios_monthly', 'ofr_ios', '$rc_monthly', 'iOS Monthly', 0, '2026-01-01T00:00:03.000Z');

insert into package_products (package_id, product_id, eligibility_criteria) values
  ('pkg_default_monthly', 'prod_web_monthly', 'all'),
  ('pkg_default_annual', 'prod_web_year', 'all'),
  ('pkg_second_coins', 'prod_web_once', 'all'),
  ('pkg_ios_monthly', 'prod_ios', 'all');

insert into purchase_links (id, project_id, app_id, offering_id, name, slug, discount_id, expires_at, disabled_at, created_at) values
  ('plink_spring', 'proj_web', 'app_stripe', 'ofr_default', 'Spring sale', 'spring-sale', null, null, null, '2026-02-01T00:00:00.000Z'),
  ('plink_legacy', 'proj_web', 'app_stripe', 'ofr_second', 'Legacy link', 'legacy', null, null, '2026-02-02T00:00:00.000Z', '2026-02-02T00:00:00.000Z'),
  ('plink_old', 'proj_web', 'app_stripe', 'ofr_default', 'Old sale', 'old-sale', null, '2026-08-01T00:00:00.000Z', null, '2026-02-03T00:00:00.000Z');

insert into web_checkouts (id, project_id, app_id, source_type, source_id, app_user_id, status, created_at) values
  ('chk_1', 'proj_web', 'app_stripe', 'purchase_link', 'plink_spring', 'user_1', 'completed', '2026-02-10T00:00:00.000Z'),
  ('chk_2', 'proj_web', 'app_stripe', 'purchase_link', 'plink_spring', 'user_2', 'completed', '2026-02-11T00:00:00.000Z'),
  ('chk_3', 'proj_web', 'app_stripe', 'purchase_link', 'plink_spring', 'user_3', 'created', '2026-02-12T00:00:00.000Z'),
  ('chk_4', 'proj_web', 'app_stripe', 'purchase_link', 'plink_legacy', 'user_4', 'expired', '2026-02-13T00:00:00.000Z'),
  ('chk_5', 'proj_web', 'app_stripe', 'funnel', 'fnl_published', 'user_5', 'completed', '2026-02-14T00:00:00.000Z');

-- The funnel document every seeded funnel starts from (paywall, then success).
-- theme: Ink.

insert into funnels (id, project_id, app_id, name, slug, draft, published, published_at, created_at, updated_at) values
  ('fnl_published', 'proj_web', 'app_stripe', 'Published funnel', 'published-funnel',
   '{"theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}, "steps": [{"id": "paywall", "type": "paywall", "title": "Unlock everything", "subtitle": null, "allow_codes": true}, {"id": "success", "type": "success", "title": "You are in", "subtitle": null, "show_redemption": true}]}',
   '{"theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}, "steps": [{"id": "paywall", "type": "paywall", "title": "Unlock everything", "subtitle": null, "allow_codes": true}, {"id": "success", "type": "success", "title": "You are in", "subtitle": null, "show_redemption": true}]}',
   '2026-02-01T00:00:00.000Z', '2026-02-01T00:00:00.000Z', '2026-02-01T00:00:00.000Z'),
  ('fnl_changes', 'proj_web', 'app_stripe', 'Funnel with changes', 'changed-funnel',
   '{"theme": {"background": "#0A0A0A", "text": "#FAFAFA", "accent": "#F7B500", "button_text": "#0A0A0A", "corner_radius": 0}, "steps": [{"id": "paywall", "type": "paywall", "title": "New title", "subtitle": null}, {"id": "success", "type": "success", "title": "You are in", "subtitle": null, "show_redemption": true}]}',
   '{"theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}, "steps": [{"id": "paywall", "type": "paywall", "title": "Old title", "subtitle": null}, {"id": "success", "type": "success", "title": "You are in", "subtitle": null, "show_redemption": true}]}',
   '2026-02-02T00:00:00.000Z', '2026-02-02T00:00:00.000Z', '2026-02-03T00:00:00.000Z'),
  ('fnl_draft', 'proj_web', null, 'Draft funnel', 'draft-funnel',
   '{"theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}, "steps": [{"id": "paywall", "type": "paywall", "title": "Draft title", "subtitle": null}, {"id": "success", "type": "success", "title": "You are in", "subtitle": null, "show_redemption": true}]}',
   null, null, '2026-02-04T00:00:00.000Z', '2026-02-04T00:00:00.000Z'),
  ('fnl_broken', 'proj_web', 'app_stripe', 'Broken funnel', 'broken-funnel',
   '{"theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}, "steps": [{"id": "paywall", "type": "paywall", "title": "Only a paywall", "subtitle": null}]}',
   null, null, '2026-02-05T00:00:00.000Z', '2026-02-05T00:00:00.000Z');

-- Views and purchases in the 30-day window (2026-08-02T12:00Z .. 2026-09-01T12:00Z), plus one view
-- outside it and one other event type that the counts ignore.
insert into funnel_events (id, project_id, funnel_id, session_id, type, step_id, step_index, app_user_id, properties, revenue_usd, created_at) values
  ('fev_1', 'proj_web', 'fnl_published', 's1', 'funnel_viewed', null, null, null, '{}', null, '2026-08-10T00:00:00.000Z'),
  ('fev_2', 'proj_web', 'fnl_published', 's2', 'funnel_viewed', null, null, null, '{}', null, '2026-08-11T00:00:00.000Z'),
  ('fev_3', 'proj_web', 'fnl_published', 's3', 'funnel_viewed', null, null, null, '{}', null, '2026-08-12T00:00:00.000Z'),
  ('fev_4', 'proj_web', 'fnl_published', 's1', 'purchase', null, null, 'user_1', '{}', 9.99, '2026-08-13T00:00:00.000Z'),
  ('fev_5', 'proj_web', 'fnl_published', 's2', 'purchase', null, null, 'user_2', '{}', 9.99, '2026-08-14T00:00:00.000Z'),
  ('fev_6', 'proj_web', 'fnl_published', 's9', 'funnel_viewed', null, null, null, '{}', null, '2026-01-01T00:00:00.000Z'),
  ('fev_7', 'proj_web', 'fnl_published', 's1', 'step_viewed', 'paywall', 0, null, '{}', null, '2026-08-13T00:00:00.000Z'),
  ('fev_8', 'proj_web', 'fnl_changes', 'c1', 'funnel_viewed', null, null, null, '{}', null, '2026-08-20T00:00:00.000Z');

insert into discounts (id, project_id, identifier, customer_facing_name, type, percentage, fixed_amounts, duration_mode, time_window, eligibility, product_identifiers, max_redemptions, expires_at, disabled_at, times_redeemed, stripe, created_at, updated_at) values
  ('disc_pct', 'proj_web', 'SAVE20', 'Save 20%', 'percentage', 20, null, 'one_time', null, 'everyone', null, null, null, null, 3, '{}', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z'),
  ('disc_fixed', 'proj_web', 'FIVE', 'Five off', 'fixed_amount', null, '{"USD": 5, "EUR": 4.5}', 'time_window', 'P3M', 'never_purchased', '["prod_web_monthly"]', 100, '2026-12-01T00:00:00.000Z', null, 3, '{"app_stripe": {"coupon": "coupon_five"}}', '2026-01-06T00:00:00.000Z', '2026-01-06T00:00:00.000Z'),
  ('disc_disabled', 'proj_web', 'OFF', 'Disabled', 'percentage', 10, null, 'forever', null, 'everyone', null, null, null, '2026-03-01T00:00:00.000Z', 0, '{}', '2026-01-07T00:00:00.000Z', '2026-03-01T00:00:00.000Z'),
  ('disc_used', 'proj_web', 'USED', 'Used up', 'percentage', 15, null, 'one_time', null, 'never_subscribed', null, 2, null, null, 2, '{}', '2026-01-08T00:00:00.000Z', '2026-01-08T00:00:00.000Z'),
  ('disc_old', 'proj_web', 'OLD', 'Expired', 'percentage', 5, null, 'forever', null, 'everyone', '[]', null, '2026-01-01T00:00:00.000Z', null, 0, '{}', '2026-01-09T00:00:00.000Z', '2026-01-09T00:00:00.000Z'),
  ('disc_other', 'proj_other', 'OTHER', 'Other', 'percentage', 5, null, 'one_time', null, 'everyone', null, null, null, null, 0, '{}', '2026-01-14T00:00:00.000Z', '2026-01-14T00:00:00.000Z');

insert into discount_codes (project_id, code_key, code, discount_id, times_redeemed, stripe, created_at) values
  ('proj_web', 'SPRING', 'SPRING', 'disc_pct', 2, '{"app_stripe": "promo_spring"}', '2026-01-10T00:00:00.000Z'),
  ('proj_web', 'FALL', 'Fall', 'disc_pct', 0, '{}', '2026-01-11T00:00:00.000Z'),
  ('proj_web', 'ONCE', 'ONCE', 'disc_fixed', 1, '{}', '2026-01-12T00:00:00.000Z'),
  ('proj_other', 'OTHER', 'OTHER', 'disc_other', 0, '{}', '2026-01-13T00:00:00.000Z');

-- The verified custom domain of proj_custom (the differential never touches it).
insert into web_domains (project_id, slug, custom_domain, verification_token, status, verified_at, checked_at, error, created_at) values
  ('proj_custom', 'custom-pages', 'pay.acme.test', 'tok_custom', 'verified', '2026-04-01T00:00:00.000Z', '2026-04-02T00:00:00.000Z', null, '2026-03-15T00:00:00.000Z');
