# Onboardings (Adapty-Style Visual Flow Builder) — PRD

## Problem
Subscription apps need dynamic, multi-screen onboarding flows (quizzes, personalization, social proof, progress loaders, system permission prompts) that end on a native paywall and can be updated, localized, and A/B tested without an app store release.

## Goals
1. **Pure declarative document model (`crates/fr-onboardings`)**: zero I/O, deterministic validation, localization fallback, conditional screen branching, answer-to-attribute extraction, and starter templates.
2. **Server-driven SDK delivery (`GET /v1/subscribers/{app_user_id}/onboardings`)**: resolves the active published onboarding by `placement`, evaluates audience targeting, fills missing locale strings, and links directly to a paywall offering/placement.
3. **Event ingestion & automatic attribute sync (`POST /v1/subscribers/{app_user_id}/onboardings/{id}/events`)**: tracks screen-by-screen progression and automatically persists quiz answers mapped to `attribute_key` into `customer_attributes` (for targeting, paywall `custom_variables`, webhooks, and analytics).
4. **Management API v2 & Leptos Dashboard**: CRUD, draft/published versioning, strict pre-publish validation (`422` on invalid flows), template gallery, visual multi-screen editor with phone preview, and screen-by-screen drop-off analytics.

## Document Schema (`OnboardingDoc`)
- `version`: `1`
- `default_locale`: e.g. `"en_US"`
- `theme`: `{ background, surface, primary, text, muted_text, accent, corner_radius, font_family }`
- `screens`: non-empty ordered array of screens (`<= 30`), each with:
  - `id`: unique identifier
  - `kind`: `"welcome" | "quiz" | "input" | "info" | "loader" | "permission" | "paywall_handoff"`
  - `title_key`, `subtitle_key` (optional localization keys)
  - `blocks`: array of typed UI blocks (`heading`, `text`, `image`, `icon`, `video`, `lottie`, `single_choice`, `multi_choice`, `text_input`, `slider`, `date_picker`, `feature_list`, `progress_loader`, `permission_prompt`, `testimonial`, `spacer`, `button`)
  - `cta_label_key`: primary CTA label localization key
  - `skip_allowed`: boolean
  - `auto_advance_ms`: optional integer (for `loader` screens)
  - `answer_key`: optional state variable name
  - `attribute_key`: optional subscriber attribute name written on completion/submission
- `transitions`: array of conditional rules `{ from_screen_id, to_screen_id, condition: { op, answer_key, value }, priority }` supporting `always`, `eq`, `neq`, `in`, `contains`, `gt`, `lt`, `exists`.
- `localizations`: `Map<locale, Map<key, string>>`
- `exit_action`: `{ kind: "open_paywall" | "close" | "url" | "custom", offering_id?, placement_id?, url?, action_id? }`

## Validation Rules (`validate_onboarding`)
- Errors (block publish with HTTP 422):
  - Missing/empty `screens` or > 30 screens
  - Duplicate screen `id`s or invalid empty `id`
  - Unknown `kind` or unknown block `type`
  - Transition pointing to unknown `from_screen_id` or `to_screen_id`, or unknown condition `op`
  - Missing `default_locale` table or missing referenced localization key in `default_locale`
  - Quiz choice blocks without at least 1 option
  - Invalid `exit_action.kind`
- Warnings (allow publish, surfaced in editor):
  - Unreachable screens from screen 0
  - Cycles in transitions
  - Empty non-default locale overrides (which fall back to `default_locale`)

## Database Schema (`0003_onboardings_and_deep_links.sql`)
- `onboardings`: `id`, `project_id`, `identifier`, `name`, `placement`, `status` (`draft|published|archived`), `published_version_id`, `draft_version_id`, `audience_id`, `priority`, `created_at`, `updated_at`
- `onboarding_versions`: `id`, `onboarding_id`, `project_id`, `revision`, `state` (`draft|published`), `doc_json`, `created_at`
- `onboarding_events`: `id`, `project_id`, `app_id`, `onboarding_id`, `version_id`, `customer_id`, `app_user_id`, `session_id`, `event_type`, `screen_id`, `payload_json`, `environment`, `occurred_at`, `created_at`

## API Surface
- Management v2 (`/v2/projects/{project_id}/...`):
  - `GET /onboarding_templates`
  - `GET /onboardings`, `POST /onboardings`
  - `GET /onboardings/{id}`, `POST /onboardings/{id}`, `DELETE /onboardings/{id}`
  - `POST /onboardings/{id}/actions/validate`
  - `POST /onboardings/{id}/actions/publish`
  - `POST /onboardings/{id}/actions/unpublish`
  - `GET /onboardings/{id}/analytics`
- SDK v1:
  - `GET /v1/subscribers/{app_user_id}/onboardings` (`?placement=...&locale=...`)
  - `POST /v1/subscribers/{app_user_id}/onboardings/{onboarding_id}/events`
