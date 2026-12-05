-- SQLite/D1 seed. Timestamps are RFC 3339 UTC with milliseconds, booleans 0/1, JSON as text.

-- Seed for charts.rs: one project with two apps, products,
-- subscriptions, one-time purchases, refunds, trials, attribution, custom attributes, SDK events,
-- activity days, annotations and a saved chart. Fixed August 2026 dates: the chart requests pass
-- explicit start_date/end_date, so the servers' clocks only affect `last_computed_at`.

insert into projects (id, name, benchmarks_share, benchmarks_category, benchmarks_shared_at) values
  ('proj_charts_diff', 'Charts diff', 0, null, null),
  ('proj_charts_write_a', 'Charts writes A', 0, null, null),
  ('proj_charts_write_b', 'Charts writes B', 0, null, null),
  ('proj_charts_other', 'Other', 0, null, null);

insert into users (id, email, name) values
  ('usr_ch_admin', 'admin@charts.test', 'Ada Admin'),
  ('usr_ch_viewer', 'viewer@charts.test', 'Vic Viewer'),
  ('usr_ch_member', 'member@charts.test', 'Max Member'),
  ('usr_ch_outsider', 'outsider@charts.test', null);

insert into memberships (user_id, project_id, role) values
  ('usr_ch_admin', 'proj_charts_diff', 'admin'),
  ('usr_ch_admin', 'proj_charts_write_a', 'admin'),
  ('usr_ch_admin', 'proj_charts_write_b', 'admin'),
  ('usr_ch_viewer', 'proj_charts_diff', 'viewer'),
  ('usr_ch_member', 'proj_charts_diff', 'member'),
  ('usr_ch_outsider', 'proj_charts_other', 'admin');

insert into sessions (id, user_id, expires_at) values
  ('sess_ch_admin', 'usr_ch_admin', '2099-01-01T00:00:00.000Z'),
  ('sess_ch_viewer', 'usr_ch_viewer', '2099-01-01T00:00:00.000Z'),
  ('sess_ch_member', 'usr_ch_member', '2099-01-01T00:00:00.000Z'),
  ('sess_ch_outsider', 'usr_ch_outsider', '2099-01-01T00:00:00.000Z'),
  ('sess_ch_expired', 'usr_ch_admin', '2020-01-01T00:00:00.000Z');

insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_ch_read', 'proj_charts_diff', 'read', '78943200817001bd60b6e240c8ffd1b5e6d0acd1a17f6c6c43cd6db1f277d222', 'sk_chr_', '["charts_metrics:charts:read", "customer_information:customers:read"]'),
  ('key_ch_write', 'proj_charts_diff', 'write', 'c84649b9f3fae4d70d1bc5df570e6d132443dcd5b09d5bb567bc873558358a75', 'sk_chw_', '["charts_metrics:charts:read_write"]'),
  ('key_ch_none', 'proj_charts_diff', 'none', '6909053aa632fc8aa1ce1c572f38accd4fa4faab5670e7fc4959b16a9d6e7dfa', 'sk_chn_', '[]'),
  ('key_ch_other', 'proj_charts_other', 'other', '8e07771aabb0b1bb18ced6b26c08ff7daecfd9ab508e8dc9553a66525e3c506a', 'sk_cho_', '["*"]');

insert into apps (id, project_id, name, type, public_key) values
  ('app_charts_ios', 'proj_charts_diff', 'Charts iOS', 'app_store', 'appl_ch_ios'),
  ('app_charts_android', 'proj_charts_diff', 'Charts Android', 'play_store', 'appl_ch_android');

insert into offerings (id, project_id, lookup_key, display_name, is_current) values
  ('ofr_ch_default', 'proj_charts_diff', 'default', 'Default', 1),
  ('ofr_ch_premium', 'proj_charts_diff', 'premium', 'Premium', 0);

insert into products (id, project_id, app_id, store_identifier, type, display_name, duration) values
  ('prod_ch_ios_monthly', 'proj_charts_diff', 'app_charts_ios', 'charts_pro_monthly', 'subscription', 'Pro Monthly', 'P1M'),
  ('prod_ch_ios_yearly', 'proj_charts_diff', 'app_charts_ios', 'charts_pro_yearly', 'subscription', 'Pro Yearly', 'P1Y'),
  ('prod_ch_ios_lifetime', 'proj_charts_diff', 'app_charts_ios', 'charts_lifetime', 'non_consumable', 'Lifetime', null),
  ('prod_ch_android_monthly', 'proj_charts_diff', 'app_charts_android', 'charts_pro_monthly', 'subscription', 'Pro Monthly (Play)', 'P1M');

insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_country, last_seen_platform, last_seen_app_version) values
  ('cus_ch_ana', 'proj_charts_diff', 'ana', '2026-06-01T00:00:00.000Z', '2026-08-30T00:00:00.000Z', 'US', 'iOS', '1.2.0'),
  ('cus_ch_ben', 'proj_charts_diff', 'ben', '2026-07-15T00:00:00.000Z', '2026-08-29T00:00:00.000Z', 'DE', 'Android', '2.0.1'),
  ('cus_ch_chen', 'proj_charts_diff', 'chen', '2026-08-01T00:00:00.000Z', '2026-08-20T00:00:00.000Z', 'CN', 'iOS', '1.2.0'),
  ('cus_ch_dora', 'proj_charts_diff', 'dora', '2026-08-05T00:00:00.000Z', '2026-08-28T00:00:00.000Z', 'BR', 'Android', '2.0.1'),
  ('cus_ch_eli', 'proj_charts_diff', 'eli', '2026-08-10T00:00:00.000Z', '2026-08-31T00:00:00.000Z', 'GB', 'iOS', '1.3.0'),
  ('cus_ch_fara', 'proj_charts_diff', 'fara', '2026-08-12T00:00:00.000Z', '2026-08-30T00:00:00.000Z', 'JP', 'Android', '2.0.1'),
  ('cus_ch_gus', 'proj_charts_diff', 'gus', '2026-08-20T00:00:00.000Z', '2026-08-25T00:00:00.000Z', 'US', 'iOS', '1.3.0');

insert into customer_aliases (project_id, app_user_id, customer_id, created_at) values
  ('proj_charts_diff', '$RCAnonymousID:ben-anon', 'cus_ch_ben', '2026-07-14T00:00:00.000Z'),
  ('proj_charts_diff', 'ben@example.com', 'cus_ch_ben', '2026-07-16T00:00:00.000Z');

insert into customer_attribution (customer_id, project_id, media_source, campaign, ad_group, keyword, ad, creative) values
  ('cus_ch_ana', 'proj_charts_diff', 'Meta', 'Summer', 'US', 'sale', null, null),
  ('cus_ch_ben', 'proj_charts_diff', 'Google', 'Brand', 'EU', null, null, null),
  ('cus_ch_dora', 'proj_charts_diff', 'Meta', 'Summer', 'BR', 'sale', null, null),
  ('cus_ch_fara', 'proj_charts_diff', 'TikTok', 'Launch', 'JP', null, null, null);

insert into customer_attributes (customer_id, key, value, updated_at_ms) values
  ('cus_ch_ana', 'plan', 'pro', 0),
  ('cus_ch_ben', 'plan', 'pro', 0),
  ('cus_ch_chen', 'plan', 'free', 0),
  ('cus_ch_dora', 'plan', 'free', 0),
  ('cus_ch_eli', 'plan', 'pro', 0),
  ('cus_ch_ana', '$email', 'ana@example.com', 0);

insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier, kind, is_sandbox, purchased_at, expires_at, revenue_usd, price_amount, price_currency, country_code, offer_type, tax_amount) values
  ('tx_ch_ana_trial', 'proj_charts_diff', 'cus_ch_ana', 'app_charts_ios', 'app_store', 'stx_ch_ana', 'charts_pro_monthly', 'trial', 0, '2026-07-20T10:00:00.000Z', '2026-07-27T10:00:00.000Z', 0, 0, 'USD', 'US', null, null),
  ('tx_ch_ana_purchase', 'proj_charts_diff', 'cus_ch_ana', 'app_charts_ios', 'app_store', 'stx_ch_ana', 'charts_pro_monthly', 'purchase', 0, '2026-07-27T10:00:00.000Z', '2026-08-27T10:00:00.000Z', 9.99, 9.99, 'USD', 'US', null, null),
  ('tx_ch_ana_renewal', 'proj_charts_diff', 'cus_ch_ana', 'app_charts_ios', 'app_store', 'stx_ch_ana', 'charts_pro_monthly', 'renewal', 0, '2026-08-27T10:00:00.000Z', '2026-09-27T10:00:00.000Z', 9.99, 9.99, 'USD', 'US', null, null),
  ('tx_ch_ana_sandbox', 'proj_charts_diff', 'cus_ch_ana', 'app_charts_ios', 'app_store', 'stx_ch_ana_sandbox', 'charts_pro_monthly', 'purchase', 1, '2026-08-20T10:00:00.000Z', '2026-09-20T10:00:00.000Z', 7.99, 7.99, 'USD', 'US', null, null),
  ('tx_ch_ben_purchase', 'proj_charts_diff', 'cus_ch_ben', 'app_charts_android', 'play_store', 'stx_ch_ben', 'charts_pro_monthly', 'purchase', 0, '2026-08-01T09:00:00.000Z', '2026-09-01T09:00:00.000Z', 4.99, 4.99, 'EUR', 'DE', null, null),
  ('tx_ch_chen_lifetime', 'proj_charts_diff', 'cus_ch_chen', 'app_charts_ios', 'app_store', 'stx_ch_chen', 'charts_lifetime', 'one_time', 0, '2026-08-05T12:00:00.000Z', null, 19.99, 19.99, 'USD', 'CN', null, null),
  ('tx_ch_dora_purchase', 'proj_charts_diff', 'cus_ch_dora', 'app_charts_android', 'play_store', 'stx_ch_dora', 'charts_pro_monthly', 'purchase', 0, '2026-08-10T15:00:00.000Z', '2026-09-10T15:00:00.000Z', 9.99, 9.99, 'BRL', 'BR', null, null),
  ('tx_ch_dora_refund', 'proj_charts_diff', 'cus_ch_dora', 'app_charts_android', 'play_store', 'stx_ch_dora', 'charts_pro_monthly', 'refund', 0, '2026-08-12T15:00:00.000Z', null, -9.99, -9.99, 'BRL', 'BR', null, null),
  ('tx_ch_eli_trial', 'proj_charts_diff', 'cus_ch_eli', 'app_charts_ios', 'app_store', 'stx_ch_eli', 'charts_pro_yearly', 'trial', 0, '2026-08-15T08:00:00.000Z', '2026-08-22T08:00:00.000Z', 0, 0, 'USD', 'GB', null, null),
  ('tx_ch_eli_purchase', 'proj_charts_diff', 'cus_ch_eli', 'app_charts_ios', 'app_store', 'stx_ch_eli', 'charts_pro_yearly', 'purchase', 0, '2026-08-22T08:00:00.000Z', '2027-08-22T08:00:00.000Z', 49.99, 49.99, 'USD', 'GB', 'introductory', null),
  ('tx_ch_fara_purchase', 'proj_charts_diff', 'cus_ch_fara', 'app_charts_android', 'play_store', 'stx_ch_fara', 'charts_pro_monthly', 'purchase', 0, '2026-08-18T18:00:00.000Z', '2026-09-18T18:00:00.000Z', 2.99, 2.99, 'USD', 'JP', null, null),
  ('tx_ch_ana_ad_revenue', 'proj_charts_diff', 'cus_ch_ana', 'app_charts_ios', 'app_store', 'stx_ch_ana_ad', 'charts_pro_monthly', 'renewal', 0, '2026-08-03T10:00:00.000Z', '2026-09-03T10:00:00.000Z', 3.0, 3.0, 'USD', 'US', null, null);

insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, ownership_type, price_amount, price_currency, price_usd, country_code, presented_offering_id, cancel_survey_reason) values
  ('sub_ch_ana', 'proj_charts_diff', 'cus_ch_ana', 'app_charts_ios', 'app_store', 'cus_ch_ana|app_store|charts_pro_monthly', 'charts_pro_monthly', 0, '2026-07-27T10:00:00.000Z', '2026-07-20T10:00:00.000Z', '2026-09-27T10:00:00.000Z', 'normal', 'PURCHASED', 9.99, 'USD', 9.99, 'US', 'ofr_ch_default', null),
  ('sub_ch_ben', 'proj_charts_diff', 'cus_ch_ben', 'app_charts_android', 'play_store', 'cus_ch_ben|play_store|charts_pro_monthly', 'charts_pro_monthly', 0, '2026-08-01T09:00:00.000Z', '2026-08-01T09:00:00.000Z', '2026-09-01T09:00:00.000Z', 'normal', 'PURCHASED', 4.99, 'EUR', 4.99, 'DE', 'ofr_ch_premium', 'CANCEL_SURVEY_REASON_COST_RELATED'),
  ('sub_ch_eli', 'proj_charts_diff', 'cus_ch_eli', 'app_charts_ios', 'app_store', 'cus_ch_eli|app_store|charts_pro_yearly', 'charts_pro_yearly', 0, '2026-08-22T08:00:00.000Z', '2026-08-15T08:00:00.000Z', '2027-08-22T08:00:00.000Z', 'normal', 'PURCHASED', 49.99, 'USD', 49.99, 'GB', 'ofr_ch_default', null),
  ('sub_ch_dora', 'proj_charts_diff', 'cus_ch_dora', 'app_charts_android', 'play_store', 'cus_ch_dora|play_store|charts_pro_monthly', 'charts_pro_monthly', 0, '2026-08-10T15:00:00.000Z', '2026-08-10T15:00:00.000Z', '2026-09-10T15:00:00.000Z', 'normal', 'PURCHASED', 9.99, 'BRL', 9.99, 'BR', 'ofr_ch_premium', null);

update subscriptions set refunded_at = '2026-08-12T15:00:00.000Z' where id = 'sub_ch_dora';

insert into non_subscriptions (id, project_id, customer_id, app_id, store, product_identifier, store_transaction_id, is_sandbox, purchase_date, price_amount, price_currency, price_usd, country_code, presented_offering_id) values
  ('ns_ch_chen', 'proj_charts_diff', 'cus_ch_chen', 'app_charts_ios', 'app_store', 'charts_lifetime', 'stx_ch_chen', 0, '2026-08-05T12:00:00.000Z', 19.99, 'USD', 19.99, 'CN', 'ofr_ch_default');

insert into events (id, project_id, customer_id, type, environment, app_id, payload, event_timestamp_ms) values
  ('ev_ch_ben_cancel', 'proj_charts_diff', 'cus_ch_ben', 'CANCELLATION', 'production', 'app_charts_android', '{"event": {"store": "PLAY_STORE", "product_id": "charts_pro_monthly", "cancel_reason": "CANCEL_SURVEY_REASON_COST_RELATED"}}', 1786342800000);

insert into sdk_events (id, project_id, app_id, customer_id, app_user_id, type, is_sandbox, occurred_at, payload) values
  ('sdk_ch_ad1', 'proj_charts_diff', 'app_charts_ios', 'cus_ch_ana', 'ana', 'rc_ads_ad_revenue', 0, '2026-08-03T10:00:00.000Z', '{"revenue_micros": 1250000, "currency": "USD"}'),
  ('sdk_ch_ad2', 'proj_charts_diff', 'app_charts_ios', 'cus_ch_ana', 'ana', 'rc_ads_ad_revenue', 0, '2026-08-10T10:00:00.000Z', '{"revenue_micros": 2000000, "currency": "EUR"}'),
  ('sdk_ch_ad3', 'proj_charts_diff', 'app_charts_android', null, 'ghost', 'rc_ads_ad_revenue', 0, '2026-08-11T10:00:00.000Z', '{"revenue_micros": 500000, "currency": "USD"}'),
  ('sdk_ch_paywall1', 'proj_charts_diff', 'app_charts_ios', 'cus_ch_ana', 'ana', 'paywall_impression', 0, '2026-08-14T10:00:00.000Z', '{"paywall_id": "pw_ch_default", "offering_id": "ofr_ch_default"}'),
  ('sdk_ch_paywall2', 'proj_charts_diff', 'app_charts_ios', 'cus_ch_eli', 'eli', 'paywall_impression', 0, '2026-08-15T10:00:00.000Z', '{"paywall_id": "pw_ch_default", "offering_id": "ofr_ch_default"}'),
  ('sdk_ch_paywall_buy', 'proj_charts_diff', 'app_charts_ios', 'cus_ch_eli', 'eli', 'paywall_purchase_initiated', 0, '2026-08-15T10:05:00.000Z', '{"paywall_id": "pw_ch_default", "offering_id": "ofr_ch_default"}');

insert into paywalls (id, project_id, name, revision, draft, published, created_at) values
  ('pw_ch_default', 'proj_charts_diff', 'Default paywall', 1, '{}', '{}', '2026-08-01T00:00:00.000Z');

insert into customer_activity (project_id, customer_id, day)
select 'proj_charts_diff', 'cus_ch_ana', substr(day, 1, 10)
from (with recursive gs_day_1(d) as (select '2026-08-01T00:00:00.000Z' union all select strftime('%Y-%m-%dT%H:%M:%fZ', d, '+1 day') from gs_day_1 where d < '2026-08-30T00:00:00.000Z') select d as day from gs_day_1) day;

insert into chart_annotations (id, project_id, start_date, end_date, title, description, created_by, created_at, updated_at) values
  ('chartannot_ch_one', 'proj_charts_diff', '2026-08-10', '2026-08-10', 'Paywall launch', 'The new paywall shipped.', 'usr_ch_admin', '2026-08-10T12:00:00.000Z', '2026-08-10T12:00:00.000Z'),
  ('chartannot_ch_range', 'proj_charts_diff', '2026-08-20', '2026-08-22', 'Promo weekend', null, 'usr_ch_admin', '2026-08-20T12:00:00.000Z', '2026-08-21T12:00:00.000Z');

insert into saved_charts (id, project_id, name, chart_name, view, created_by, created_at, updated_at) values
  ('sc_ch_revenue', 'proj_charts_diff', 'August revenue', 'revenue', '{"start": "2026-08-01", "end": "2026-08-31", "res": "day", "segment": "store", "env": "production"}', 'usr_ch_admin', '2026-08-31T12:00:00.000Z', '2026-08-31T12:00:00.000Z');
