-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for `crates/fr-api/tests/web_checkout.rs`: one project with a Stripe web
-- provider, a purchase link, a monthly and a lifetime web product, two discounts and an iOS app
-- whose public key redeems. Fixed clock 2026-09-01T12:00:00Z.

insert into projects (id, name) values ('proj_checkout', 'Scanner');

insert into users (id, email) values ('usr_checkout', 'owner@example.com');

insert into memberships (user_id, project_id, role) values ('usr_checkout', 'proj_checkout', 'admin');

insert into sessions (id, user_id, expires_at) values ('sess_checkout', 'usr_checkout', '2027-09-30T00:00:00.000Z');

insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, secret_hints, created_at) values
  ('app_web', 'proj_checkout', 'Scanner Web', 'stripe', null, 'strp_scanner_web',
   '{"stripe_secret_key": "rk_test_51CheckoutFakeKey000000000000000"}', '{}', '2026-01-01T00:00:00.000Z'),
  ('app_ios', 'proj_checkout', 'Scanner iOS', 'app_store', 'com.scanner.app', 'appl_scanner_ios',
   '{}', '{}', '2026-01-02T00:00:00.000Z');

insert into web_domains (project_id, slug, verification_token, status, created_at) values
  ('proj_checkout', 'scanner', 'tok_scanner', 'none', '2026-01-01T00:00:00.000Z');

insert into web_configs (app_id, project_id, config, created_at, updated_at) values
  ('app_web', 'proj_checkout',
   '{"app_name": "Scanner", "terms_url": "https://scanner.example/terms", "privacy_url": "https://scanner.example/privacy", "support_email": "help@scanner.example", "app_scheme": "scanner", "redemption_link_hours": 24}',
   '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');

insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) values
  ('ent_pro', 'proj_checkout', 'pro', 'Pro', 'active', '2026-01-01T00:00:00.000Z');

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, state, created_at) values
  ('prod_monthly', 'proj_checkout', 'app_web', 'price_monthly', 'subscription', 'Pro monthly', 'P1M', 'active', '2026-01-02T00:00:00.000Z'),
  ('prod_annual', 'proj_checkout', 'app_web', 'price_annual', 'subscription', 'Pro annual', 'P1Y', 'active', '2026-01-02T12:00:00.000Z'),
  ('prod_lifetime', 'proj_checkout', 'app_web', 'price_lifetime', 'non_consumable', 'Lifetime', null, 'active', '2026-01-03T00:00:00.000Z');

insert into entitlement_products (entitlement_id, product_id) values
  ('ent_pro', 'prod_monthly'),
  ('ent_pro', 'prod_annual'),
  ('ent_pro', 'prod_lifetime');

insert into web_products (product_id, project_id, app_id, stripe_product_id, stripe_price_id, amount_minor, currency, interval, interval_count, trial_days, created_at) values
  ('prod_monthly', 'proj_checkout', 'app_web', 'stripe_prod_monthly', 'price_monthly', 999, 'usd', 'month', 1, 7, '2026-01-02T00:00:00.000Z'),
  ('prod_annual', 'proj_checkout', 'app_web', 'stripe_prod_annual', 'price_annual', 5999, 'usd', 'year', 1, null, '2026-01-02T12:00:00.000Z'),
  ('prod_lifetime', 'proj_checkout', 'app_web', 'stripe_prod_lifetime', 'price_lifetime', 9900, 'usd', null, null, null, '2026-01-03T00:00:00.000Z');

insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) values
  ('ofr_web', 'proj_checkout', 'web', 'Go Pro on the web', 1, null, 'active', '2026-01-01T00:00:00.000Z');

insert into packages (id, offering_id, lookup_key, display_name, position, created_at) values
  ('pkg_monthly', 'ofr_web', '$rc_monthly', 'Pro monthly', 0, '2026-01-01T00:00:00.000Z'),
  ('pkg_annual', 'ofr_web', '$rc_annual', 'Pro annual', 1, '2026-01-01T00:00:00.000Z'),
  ('pkg_lifetime', 'ofr_web', '$rc_lifetime', 'Lifetime', 2, '2026-01-01T00:00:01.000Z');

insert into package_products (package_id, product_id, eligibility_criteria) values
  ('pkg_monthly', 'prod_monthly', 'all'),
  ('pkg_annual', 'prod_annual', 'all'),
  ('pkg_lifetime', 'prod_lifetime', 'all');

insert into purchase_links (id, project_id, app_id, offering_id, name, slug, discount_id, expires_at, disabled_at, created_at) values
  ('plink_spring', 'proj_checkout', 'app_web', 'ofr_web', 'Go Pro on the web', 'spring-sale', null, null, null, '2026-02-01T00:00:00.000Z'),
  ('plink_half', 'proj_checkout', 'app_web', 'ofr_web', 'Half off', 'half-off', 'disc_half', null, null, '2026-02-01T12:00:00.000Z'),
  ('plink_old', 'proj_checkout', 'app_web', 'ofr_web', 'Old sale', 'old-sale', null, '2026-08-01T00:00:00.000Z', null, '2026-02-02T00:00:00.000Z'),
  ('plink_off', 'proj_checkout', 'app_web', 'ofr_web', 'Off sale', 'off-sale', null, null, '2026-02-03T00:00:00.000Z', '2026-02-03T00:00:00.000Z');

insert into funnels (id, project_id, app_id, name, slug, draft, published, published_at, created_at, updated_at) values
  ('fnl_quiz', 'proj_checkout', 'app_web', 'Quiz', 'focus-quiz',
   '{"theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}, "steps": [{"id": "goal", "type": "question", "title": "What do you want?", "attribute": "goal", "options": [{"id": "focus", "label": "Focus"}, {"id": "sleep", "label": "Sleep"}]}, {"id": "paywall", "type": "paywall", "title": "Unlock Scanner", "offering": "web", "allow_codes": true}, {"id": "success", "type": "success", "title": "You are in", "show_redemption": true}]}',
   '{"theme": {"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0}, "steps": [{"id": "goal", "type": "question", "title": "What do you want?", "attribute": "goal", "options": [{"id": "focus", "label": "Focus"}, {"id": "sleep", "label": "Sleep"}]}, {"id": "paywall", "type": "paywall", "title": "Unlock Scanner", "offering": "web", "allow_codes": true}, {"id": "success", "type": "success", "title": "You are in", "show_redemption": true}]}',
   '2026-02-01T00:00:00.000Z', '2026-02-01T00:00:00.000Z', '2026-02-01T00:00:00.000Z');

insert into discounts (id, project_id, identifier, customer_facing_name, type, percentage, fixed_amounts, duration_mode, time_window, eligibility, product_identifiers, max_redemptions, expires_at, disabled_at, times_redeemed, stripe, created_at, updated_at) values
  ('disc_half', 'proj_checkout', 'SAVE50', 'Save 50%', 'percentage', 50, null, 'one_time', null, 'everyone', null, null, null, null, 0, '{"app_web": {"coupon": "coupon_half"}}', '2026-01-05T00:00:00.000Z', '2026-01-05T00:00:00.000Z'),
  ('disc_cap', 'proj_checkout', 'LAST', 'Last one', 'percentage', 20, null, 'one_time', null, 'everyone', null, 1, null, null, 0, '{"app_web": {"coupon": "coupon_cap"}}', '2026-01-06T00:00:00.000Z', '2026-01-06T00:00:00.000Z');

insert into discount_codes (project_id, code_key, code, discount_id, times_redeemed, stripe, created_at) values
  ('proj_checkout', 'SPRING', 'SPRING', 'disc_half', 0, '{"app_web": "promo_spring"}', '2026-01-10T00:00:00.000Z'),
  ('proj_checkout', 'LAST', 'LAST', 'disc_cap', 0, '{"app_web": "promo_last"}', '2026-01-11T00:00:00.000Z');
