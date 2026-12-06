# Dynamic Multi-Instance & Multi-Project Connection — PRD

## Problem
External builders and tools (especially **FullApp Studio**, `fullappio/fullapp`) manage many mobile apps across multiple projects and multiple FullRevenue installations hosted in different Cloudflare accounts (e.g. `up.fullapp.io`, `up.vocostar.com`, `up.mabza.dev`, client-owned Workers, or self-hosted servers). Hardcoding a single host or project ID breaks multi-account workflows.

## Goals
1. **Zero-config instance discovery**: given only a base URL (e.g. `https://up.client.example`), a client discovers capabilities, SDK proxy URL, signing key URL, OAuth 2.1 metadata, and connection endpoints via `GET /.well-known/fullrevenue.json`.
2. **Dynamic project & app listing**: one authenticated endpoint (`GET /v2/connect/projects`) returns every project accessible on that instance (for either a dashboard session cookie, an OAuth 2.1 key, or a project-scoped `sk_` key).
3. **Single-roundtrip project manifest**: `GET /v2/connect/projects/{project_id}/manifest` returns everything an app generator needs in one call: instance URLs & public signing key, apps (with public SDK keys and bundle/package IDs), entitlements, offerings (with packages and paywall references), published onboardings, and deep-link configuration.
4. **Idempotent project bootstrap**: `POST /v2/connect/projects/{project_id}/bootstrap` creates or updates apps (App Store, Play Store, Test Store), default entitlement, and default offering so FullApp can wire a new Flutter app into any FullRevenue instance in one click.

## Endpoints

### `GET /.well-known/fullrevenue.json`
Public, CORS `*`, `Cache-Control: public, max-age=300`.
```json
{
  "object": "fullrevenue_instance",
  "name": "FullRevenue",
  "version": "1.0",
  "edition": "cloud",
  "api_base_url": "https://up.fullapp.io",
  "sdk_proxy_url": "https://up.fullapp.io",
  "signing_key_url": "https://up.fullapp.io/.well-known/fullrevenue-signing-key",
  "oauth_metadata_url": "https://up.fullapp.io/.well-known/oauth-authorization-server",
  "connect_url": "https://up.fullapp.io/v2/connect/projects",
  "features": {
    "paywalls": true,
    "onboardings": true,
    "deep_links": true,
    "experiments": true,
    "web_billing": true,
    "oauth": true
  }
}
```

### `GET /v2/connect/projects`
Authenticated via `fr_session` cookie or `Authorization: Bearer sk_...`.
Returns the instance summary plus all projects the caller can read, each with its apps summary and resource counts.

### `GET /v2/connect/projects/{project_id}/manifest`
Scope: `project_configuration:offerings:read`.
Returns the complete SDK/app-builder configuration bundle for `project_id`:
- `instance`: `api_base_url`, `sdk_proxy_url`, `signing_key_url`, `signing_key_public` (when configured)
- `project`: `id`, `name`
- `apps`: list of `{ id, name, type, bundle_id, public_key }`
- `entitlements`: list of `{ id, lookup_key, display_name }`
- `offerings`: list of `{ id, lookup_key, display_name, is_current, has_paywall, paywall_id, packages }`
- `paywalls`: list of `{ id, name, offering_id, revision, status, has_published, published_at, created_at }`
- `paywall_templates`: all 10 built-in gallery paywall templates (`id`, `name`, `description`, `screens`, `packages`, `tags`, `evidence`)
- `onboarding_templates`: all 5 built-in onboarding templates (`id`, `name`, `category`, `description`, `screen_count`)
- `onboardings`: list of `{ id, identifier, name, placement, status, has_published, revision }`
- `deep_links`: `{ domain, base_url, apple_team_id, android_sha256_fingerprints, default_scheme, fallback_url, probabilistic_matching, attribution_window_minutes, links_count }`

### `POST /v2/connect/projects/{project_id}/bootstrap`
Scope: `project_configuration:apps:read_write` (and `project_configuration:offerings:read_write`).
Idempotently provisions or updates:
- `apps` (by `type` + `bundle_id` or `name`),
- `entitlement` (`lookup_key`, `display_name`),
- `offering` (`lookup_key`, `display_name`, `is_current`),
- `deep_links` config (optional `apple_team_id`, `android_sha256_fingerprints`, `default_scheme`).
Returns the fresh manifest document (`200 OK`).

### `POST /v2/connect/projects/{project_id}/auto-paywall`
Scope: `project_configuration:offerings:read_write`.
One-click mobile paywall provisioning designed for FullApp Studio's dedicated **Paywall** workspace:
- Idempotently ensures the target entitlement (`pro` by default), offering (`default` by default), default packages (`$rc_annual`, `$rc_monthly`) and matching per-app products exist.
- Builds a gallery paywall from `template_id` (`trial_timeline` by default, or any of the 10 built-in templates) with optional brand colors, app name, terms/privacy URLs, and locale.
- Repairs, validates against the offering's packages, attaches to the offering (updating in place when `replace_existing` is true), and publishes immediately when `publish` is true (default `true`).
- Returns `{ object: "auto_paywall_result", paywall, template_id, offering_id, entitlement_id, packages_created, published, manifest }`.

### `POST /v2/connect/projects/{project_id}/auto-onboarding`
Scope: `project_configuration:offerings:read_write`.
One-click mobile onboarding provisioning designed for FullApp Studio's dedicated **Onboarding** workspace:
- Builds an Adapty-style onboarding from `template_id` (`fitness_quiz` by default, or any of the 5 built-in templates) and links its paywall handoff to `exit_offering_id` (or the project's current offering).
- Applies optional theme colors (`accent_color`, `background_color`), validates the document, upserts by `identifier`, and publishes immediately when `publish` is true (default `true`).
- Returns `{ object: "auto_onboarding_result", onboarding, template_id, published, manifest }`.

## Compatibility & Security
- Never returns secret store credentials (`apps.secrets`) or secret API keys (`sk_...`). Only public SDK keys (`appl_`, `goog_`, `test_`, etc.) are included in manifests.
- Works identically on Cloudflare Workers (D1) and self-hosted native SQLite (`fullrevenue`).
- Zero impact on existing RevenueCat `/v1/*` and `/v2/*` contract routes.
