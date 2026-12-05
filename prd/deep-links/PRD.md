# Deep Links & First-Party Attribution (Grovs.io-Style) — PRD

## Problem
Apps need first-party Universal Links (iOS), App Links (Android), deferred deep links across store installs, dynamic in-app sharing/referral links, rich social previews, and deterministic revenue attribution — without paying or sending user data to third-party MMPs (Branch, AppsFlyer).

## Goals
1. **Pure domain crate (`crates/fr-links`)**: link slug/URL validation, Apple AASA & Android `assetlinks.json` generation, User-Agent classification, Google Play Install Referrer URL injection, OpenGraph HTML & smart interstitial rendering, privacy-preserving device fingerprint hashing, deterministic-first deferred click matching, and SVG QR code generation.
2. **Edge routing & OS verification files**:
   - `GET /.well-known/apple-app-site-association` (resolved from `Host` header against `link_domains` + `apps`)
   - `GET /.well-known/assetlinks.json` (resolved from `Host` header against `link_domains` + `apps`)
   - `GET /l/{project_id}/{slug}` (and `GET /l/{project_id}/{slug}/qr.svg`): records click, returns OG HTML for social crawlers, redirects mobile visitors to the store with deterministic tracking parameters (`&referrer=fr_click_id%3D...` on Google Play), or serves fallback/interstitial page.
3. **Deferred deep linking & attribution (`POST /v1/links/resolve`)**:
   - Priority order:
     1. Direct link URL (`direct`)
     2. Google Play Install Referrer `fr_click_id` (`play_referrer`, 100% deterministic)
     3. Opt-in clipboard/session token (`clipboard`, deterministic)
     4. Short-window privacy-preserving fingerprint match (`probabilistic`, configurable per project, off when consent is disabled)
   - Records `link_attributions` (first-touch and last-touch), writes reserved attributes (`$mediaSource`, `$campaign`, `$adGroup`, `$keyword`, `$deepLinkId`, `$referrerUserId`) to `customer_attributes` and `customer_attribution`, connecting clicks directly to verified FullRevenue subscription revenue (MRR/LTV/ROAS).
4. **Dynamic link creation from SDK (`POST /v1/links/create`)**: allows mobile apps to generate referral and content-sharing short links at runtime.
5. **Management API v2 & Leptos Dashboard**: domain/OS config, link CRUD, AASA/assetlinks preview, QR code preview, and per-link / project-wide attribution analytics (clicks, installs, deferred matches, conversions, revenue).

## Database Schema (`0003_onboardings_and_deep_links.sql`)
- `link_domains`: `id`, `project_id`, `domain`, `subdomain_slug`, `apple_team_id`, `android_sha256_fingerprints_json`, `default_scheme`, `fallback_url`, `probabilistic_matching`, `attribution_window_minutes`, `verified`, `created_at`, `updated_at`
- `deep_links`: `id`, `project_id`, `slug`, `name`, `route_path`, `payload_json`, `utm_source`, `utm_medium`, `utm_campaign`, `utm_term`, `utm_content`, `og_title`, `og_description`, `og_image_url`, `ios_fallback_url`, `android_fallback_url`, `web_fallback_url`, `created_by_user_id`, `referrer_app_user_id`, `max_clicks`, `expires_at`, `disabled`, `created_at`, `updated_at`
- `link_clicks`: `id`, `project_id`, `deep_link_id`, `slug`, `ip_hash`, `fingerprint_hash`, `platform`, `os_version`, `country`, `user_agent_kind`, `referrer`, `query_json`, `clicked_at`
- `link_attributions`: `id`, `project_id`, `customer_id`, `app_user_id`, `deep_link_id`, `click_id`, `match_type`, `is_first_touch`, `is_install`, `attributed_at`

## Privacy & GDPR
- Raw IP addresses are never stored in `link_clicks`; only truncated/salted SHA-256 hashes are kept.
- `POST /v1/links/resolve` respects `consent_enabled: false`: skips probabilistic matching and only resolves explicit direct links.
- Projects can toggle `probabilistic_matching` and configure `attribution_window_minutes` (default 30 min, range 5–1440 min).
