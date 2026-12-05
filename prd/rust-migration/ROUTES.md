# Route inventory (migration checklist)

Generated from `apps/server/src/routes` and `ee/server` by `tools/inventory/scan.mjs`.

- routes: **1008** (baseline 1008)
- by method: POST 265, GET 669, DELETE 53, PUT 8, ALL 3, PATCH 10
- tables: **116** (baseline 116)

Port status is tracked in `STATUS.md`; a route is done only when its differential test passes.

## Routes by file

| file | routes |
|---|---:|
| `apps/server/src/routes/account.ts` | 29 |
| `apps/server/src/routes/ads-public.ts` | 2 |
| `apps/server/src/routes/assets.ts` | 3 |
| `apps/server/src/routes/auth.ts` | 15 |
| `apps/server/src/routes/billing.ts` | 4 |
| `apps/server/src/routes/data-export-download.ts` | 1 |
| `apps/server/src/routes/identity.ts` | 7 |
| `apps/server/src/routes/imports.ts` | 9 |
| `apps/server/src/routes/insights-public.ts` | 2 |
| `apps/server/src/routes/lifecycle-public.ts` | 13 |
| `apps/server/src/routes/oauth.ts` | 11 |
| `apps/server/src/routes/pay.ts` | 9 |
| `apps/server/src/routes/rest-v1.ts` | 7 |
| `apps/server/src/routes/sdk.ts` | 94 |
| `apps/server/src/routes/share.ts` | 4 |
| `apps/server/src/routes/support-apps.ts` | 1 |
| `apps/server/src/routes/v2/account-overview.ts` | 3 |
| `apps/server/src/routes/v2/ads.ts` | 31 |
| `apps/server/src/routes/v2/apps.ts` | 12 |
| `apps/server/src/routes/v2/assistant.ts` | 38 |
| `apps/server/src/routes/v2/attribution.ts` | 2 |
| `apps/server/src/routes/v2/audit.ts` | 3 |
| `apps/server/src/routes/v2/auth.ts` | 19 |
| `apps/server/src/routes/v2/benchmarks.ts` | 7 |
| `apps/server/src/routes/v2/billing-excluded.ts` | 3 |
| `apps/server/src/routes/v2/chart-extras.ts` | 19 |
| `apps/server/src/routes/v2/charts.ts` | 7 |
| `apps/server/src/routes/v2/common.ts` | 2 |
| `apps/server/src/routes/v2/customer-extras.ts` | 13 |
| `apps/server/src/routes/v2/customer-lists.ts` | 4 |
| `apps/server/src/routes/v2/customers.ts` | 37 |
| `apps/server/src/routes/v2/data-exports.ts` | 18 |
| `apps/server/src/routes/v2/discounts.ts` | 21 |
| `apps/server/src/routes/v2/entitlements.ts` | 18 |
| `apps/server/src/routes/v2/experiments.ts` | 17 |
| `apps/server/src/routes/v2/extensions.ts` | 26 |
| `apps/server/src/routes/v2/import.ts` | 6 |
| `apps/server/src/routes/v2/index.ts` | 2 |
| `apps/server/src/routes/v2/integrations.ts` | 10 |
| `apps/server/src/routes/v2/live-gate.ts` | 3 |
| `apps/server/src/routes/v2/members.ts` | 11 |
| `apps/server/src/routes/v2/metrics.ts` | 5 |
| `apps/server/src/routes/v2/moves.ts` | 24 |
| `apps/server/src/routes/v2/offerings.ts` | 32 |
| `apps/server/src/routes/v2/partner-integrations.ts` | 22 |
| `apps/server/src/routes/v2/payment-recovery.ts` | 14 |
| `apps/server/src/routes/v2/paywalls.ts` | 37 |
| `apps/server/src/routes/v2/product-editor.ts` | 17 |
| `apps/server/src/routes/v2/products.ts` | 24 |
| `apps/server/src/routes/v2/project-settings.ts` | 31 |
| `apps/server/src/routes/v2/projects.ts` | 4 |
| `apps/server/src/routes/v2/refund-control.ts` | 8 |
| `apps/server/src/routes/v2/retention.ts` | 14 |
| `apps/server/src/routes/v2/saved-charts.ts` | 9 |
| `apps/server/src/routes/v2/setup.ts` | 19 |
| `apps/server/src/routes/v2/shapes.ts` | 2 |
| `apps/server/src/routes/v2/store-import.ts` | 3 |
| `apps/server/src/routes/v2/store-ops.ts` | 6 |
| `apps/server/src/routes/v2/stripe-connect.ts` | 6 |
| `apps/server/src/routes/v2/subscriber-auth.ts` | 2 |
| `apps/server/src/routes/v2/support.ts` | 10 |
| `apps/server/src/routes/v2/targeting.ts` | 25 |
| `apps/server/src/routes/v2/virtual-currencies.ts` | 14 |
| `apps/server/src/routes/v2/web.ts` | 49 |
| `apps/server/src/routes/v2/winback.ts` | 16 |
| `apps/server/src/routes/verified.ts` | 4 |
| `ee/server/exports.ts` | 3 |
| `ee/server/index.ts` | 1 |
| `ee/server/orgs.ts` | 26 |
| `ee/server/scim/routes.ts` | 23 |
| `ee/server/sso/domains.ts` | 4 |
| `ee/server/sso/routes.ts` | 11 |

<details><summary>All routes</summary>

| method | path | file |
|---|---|---|
| POST | `/auth/2fa/disable` | `apps/server/src/routes/account.ts` |
| POST | `/auth/2fa/enable` | `apps/server/src/routes/account.ts` |
| POST | `/auth/2fa/recovery_codes` | `apps/server/src/routes/account.ts` |
| POST | `/auth/2fa/setup` | `apps/server/src/routes/account.ts` |
| GET | `/auth/account/delete` | `apps/server/src/routes/account.ts` |
| POST | `/auth/account/delete` | `apps/server/src/routes/account.ts` |
| GET | `/auth/account/projects` | `apps/server/src/routes/account.ts` |
| DELETE | `/auth/email/change` | `apps/server/src/routes/account.ts` |
| POST | `/auth/email/change` | `apps/server/src/routes/account.ts` |
| POST | `/auth/email/change/confirm` | `apps/server/src/routes/account.ts` |
| GET | `/auth/fx` | `apps/server/src/routes/account.ts` |
| GET | `/auth/journeys/feedback/:token` | `apps/server/src/routes/account.ts` |
| POST | `/auth/journeys/feedback/:token` | `apps/server/src/routes/account.ts` |
| GET | `/auth/journeys/path/:token` | `apps/server/src/routes/account.ts` |
| POST | `/auth/journeys/path/:token` | `apps/server/src/routes/account.ts` |
| GET | `/auth/journeys/unsubscribe/:token` | `apps/server/src/routes/account.ts` |
| POST | `/auth/journeys/unsubscribe/:token` | `apps/server/src/routes/account.ts` |
| GET | `/auth/notifications` | `apps/server/src/routes/account.ts` |
| PUT | `/auth/notifications/:project_id` | `apps/server/src/routes/account.ts` |
| GET | `/auth/notifications/unsubscribe/:token` | `apps/server/src/routes/account.ts` |
| POST | `/auth/notifications/unsubscribe/:token` | `apps/server/src/routes/account.ts` |
| GET | `/auth/oauth_tokens` | `apps/server/src/routes/account.ts` |
| DELETE | `/auth/oauth_tokens/:id` | `apps/server/src/routes/account.ts` |
| POST | `/auth/password/change` | `apps/server/src/routes/account.ts` |
| GET | `/auth/sessions` | `apps/server/src/routes/account.ts` |
| DELETE | `/auth/sessions/:id` | `apps/server/src/routes/account.ts` |
| POST | `/auth/sessions/revoke_others` | `apps/server/src/routes/account.ts` |
| GET | `/auth/stripe_accounts` | `apps/server/src/routes/account.ts` |
| GET | `user` | `apps/server/src/routes/account.ts` |
| GET | `/v1/ads/admob/oauth/callback` | `apps/server/src/routes/ads-public.ts` |
| GET | `/v1/ads/admob/ssv` | `apps/server/src/routes/ads-public.ts` |
| GET | `/assets/:project_id/:object` | `apps/server/src/routes/assets.ts` |
| GET | `/assets/icons/:file` | `apps/server/src/routes/assets.ts` |
| GET | `/blobs/:ref` | `apps/server/src/routes/assets.ts` |
| GET | `/auth/config` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/email/verify` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/email/verify/resend` | `apps/server/src/routes/auth.ts` |
| GET | `/auth/invites/:token` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/invites/:token/accept` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/login` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/login/2fa` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/logout` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/logout/all` | `apps/server/src/routes/auth.ts` |
| GET | `/auth/me` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/me` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/password/check` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/password/forgot` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/password/reset` | `apps/server/src/routes/auth.ts` |
| POST | `/auth/signup` | `apps/server/src/routes/auth.ts` |
| GET | `/v2/billing` | `apps/server/src/routes/billing.ts` |
| POST | `/v2/billing/checkout` | `apps/server/src/routes/billing.ts` |
| POST | `/v2/billing/portal` | `apps/server/src/routes/billing.ts` |
| POST | `/v2/billing/stripe/webhook` | `apps/server/src/routes/billing.ts` |
| GET | `/v2/data-exports/download/:token` | `apps/server/src/routes/data-export-download.ts` |
| GET | `/.well-known/jwks.json` | `apps/server/src/routes/identity.ts` |
| POST | `/auth/login` | `apps/server/src/routes/identity.ts` |
| POST | `/auth/revoke` | `apps/server/src/routes/identity.ts` |
| POST | `/auth/token` | `apps/server/src/routes/identity.ts` |
| POST | `/v1/auth/login` | `apps/server/src/routes/identity.ts` |
| POST | `/v1/auth/revoke` | `apps/server/src/routes/identity.ts` |
| POST | `/v1/auth/token` | `apps/server/src/routes/identity.ts` |
| GET | `/v2/exports/download/:token` | `apps/server/src/routes/imports.ts` |
| GET | `/v2/imports` | `apps/server/src/routes/imports.ts` |
| POST | `/v2/imports` | `apps/server/src/routes/imports.ts` |
| GET | `/v2/imports/:id` | `apps/server/src/routes/imports.ts` |
| PUT | `/v2/imports/:id/files/*` | `apps/server/src/routes/imports.ts` |
| POST | `/v2/imports/:id/finish` | `apps/server/src/routes/imports.ts` |
| POST | `/v2/imports/:id/members` | `apps/server/src/routes/imports.ts` |
| POST | `/v2/imports/:id/verify` | `apps/server/src/routes/imports.ts` |
| POST | `/v2/imports/tokens` | `apps/server/src/routes/imports.ts` |
| GET | `/auth/insights/unsubscribe` | `apps/server/src/routes/insights-public.ts` |
| POST | `/auth/insights/unsubscribe` | `apps/server/src/routes/insights-public.ts` |
| GET | `/v1/recovery/c/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| POST | `/v1/recovery/c/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/v1/recovery/done/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/v1/recovery/l/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/v1/recovery/p/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| POST | `/v1/recovery/p/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/v1/recovery/u/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| POST | `/v1/recovery/u/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| POST | `/v1/retention/apple/:appId` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/v1/winback/c/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/v1/winback/o/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/v1/winback/u/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| POST | `/v1/winback/u/:token` | `apps/server/src/routes/lifecycle-public.ts` |
| GET | `/.well-known/oauth-authorization-server` | `apps/server/src/routes/oauth.ts` |
| GET | `/oauth/authorize` | `apps/server/src/routes/oauth.ts` |
| POST | `/oauth/authorize` | `apps/server/src/routes/oauth.ts` |
| POST | `/oauth/register` | `apps/server/src/routes/oauth.ts` |
| POST | `/oauth/token` | `apps/server/src/routes/oauth.ts` |
| GET | `code` | `apps/server/src/routes/oauth.ts` |
| GET | `content-type` | `apps/server/src/routes/oauth.ts` |
| GET | `email` | `apps/server/src/routes/oauth.ts` |
| GET | `email` | `apps/server/src/routes/oauth.ts` |
| GET | `password` | `apps/server/src/routes/oauth.ts` |
| GET | `password` | `apps/server/src/routes/oauth.ts` |
| ALL | `*` | `apps/server/src/routes/pay.ts` |
| GET | `/:project/_/cancel` | `apps/server/src/routes/pay.ts` |
| GET | `/:project/_/success` | `apps/server/src/routes/pay.ts` |
| GET | `/:project/:slug` | `apps/server/src/routes/pay.ts` |
| GET | `/:project/:slug/success` | `apps/server/src/routes/pay.ts` |
| POST | `/api/checkout` | `apps/server/src/routes/pay.ts` |
| POST | `/api/discount` | `apps/server/src/routes/pay.ts` |
| POST | `/api/events` | `apps/server/src/routes/pay.ts` |
| GET | `/r/:token` | `apps/server/src/routes/pay.ts` |
| DELETE | `/v1/subscribers/:id` | `apps/server/src/routes/rest-v1.ts` |
| POST | `/v1/subscribers/:id/entitlements/:ent/promotional` | `apps/server/src/routes/rest-v1.ts` |
| POST | `/v1/subscribers/:id/entitlements/:ent/revoke_promotionals` | `apps/server/src/routes/rest-v1.ts` |
| POST | `/v1/subscribers/:id/offerings/:offering/override` | `apps/server/src/routes/rest-v1.ts` |
| DELETE | `/v1/subscribers/:id/offerings/override` | `apps/server/src/routes/rest-v1.ts` |
| GET | `auth` | `apps/server/src/routes/rest-v1.ts` |
| GET | `auth` | `apps/server/src/routes/rest-v1.ts` |
| GET | `/rcbilling/v1/branding` | `apps/server/src/routes/sdk.ts` |
| GET | `/rcbilling/v1/checkout/:session` | `apps/server/src/routes/sdk.ts` |
| PATCH | `/rcbilling/v1/checkout/:session` | `apps/server/src/routes/sdk.ts` |
| POST | `/rcbilling/v1/checkout/:session/complete` | `apps/server/src/routes/sdk.ts` |
| POST | `/rcbilling/v1/checkout/prepare` | `apps/server/src/routes/sdk.ts` |
| POST | `/rcbilling/v1/checkout/start` | `apps/server/src/routes/sdk.ts` |
| GET | `/rcbilling/v1/customer/offering_products` | `apps/server/src/routes/sdk.ts` |
| GET | `/rcbilling/v1/customer/products` | `apps/server/src/routes/sdk.ts` |
| POST | `/rcbilling/v1/hosted-checkout` | `apps/server/src/routes/sdk.ts` |
| POST | `/rcbilling/v1/purchase` | `apps/server/src/routes/sdk.ts` |
| GET | `/rcbilling/v1/subscribers/:id/offering_products` | `apps/server/src/routes/sdk.ts` |
| GET | `/rcbilling/v1/subscribers/:id/products` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/config/:domain` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/config/:domain` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customer` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customer/ads/reward_verifications/:client_transaction_id` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customer/adservices_attribution` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customer/attributes` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customer/attributes` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customer/attribution` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customer/customercenter` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customer/customercenter/support/create-ticket` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customer/health_report` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customer/intro_eligibility` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customer/offerings` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customer/restore/eligibility` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customer/virtual_currencies` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customer/virtual_currencies/spend` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/customercenter/:id` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/customercenter/support/create-ticket` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/diagnostics` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/events` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/external_purchase_tokens` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/health` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/health/connectivity` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/offerings` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/offers` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/product_entitlement_mapping` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/receipts` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/receipts/amazon/:storeUserId/:receiptId` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/receipts/amazon/*` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/ads/reward_verifications/:tx` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/:id/adservices_attribution` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/:id/alias` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/attributes` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/:id/attributes` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/:id/attribution` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/health_report` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/health_report_availability` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/:id/intro_eligibility` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/offerings` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/:id/restore/eligibility` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/virtual_currencies` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/workflows` | `apps/server/src/routes/sdk.ts` |
| GET | `/v1/subscribers/:id/workflows/:workflow` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/identify` | `apps/server/src/routes/sdk.ts` |
| POST | `/v1/subscribers/redeem_purchase` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `app` | `apps/server/src/routes/sdk.ts` |
| GET | `auth` | `apps/server/src/routes/sdk.ts` |
| GET | `auth` | `apps/server/src/routes/sdk.ts` |
| GET | `auth` | `apps/server/src/routes/sdk.ts` |
| GET | `auth` | `apps/server/src/routes/sdk.ts` |
| GET | `auth` | `apps/server/src/routes/sdk.ts` |
| GET | `auth` | `apps/server/src/routes/sdk.ts` |
| GET | `currency` | `apps/server/src/routes/sdk.ts` |
| GET | `/share/charts/:token` | `apps/server/src/routes/share.ts` |
| GET | `/share/charts/:token/chart.svg` | `apps/server/src/routes/share.ts` |
| GET | `/share/charts/:token/og.png` | `apps/server/src/routes/share.ts` |
| GET | `/share/first-sale/:token` | `apps/server/src/routes/share.ts` |
| POST | `/v1/support/intercom/:projectId/canvas` | `apps/server/src/routes/support-apps.ts` |
| GET | `/v2/overview` | `apps/server/src/routes/v2/account-overview.ts` |
| GET | `/v2/overview/transactions` | `apps/server/src/routes/v2/account-overview.ts` |
| GET | `principal` | `apps/server/src/routes/v2/account-overview.ts` |
| DELETE | `/v2/projects/:project_id/ads/admob` | `apps/server/src/routes/v2/ads.ts` |
| GET | `/v2/projects/:project_id/ads/admob` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/admob/connect` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/admob/finish` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/admob/refresh` | `apps/server/src/routes/v2/ads.ts` |
| GET | `/v2/projects/:project_id/ads/apple_search_ads/report` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/apple_search_ads/sync` | `apps/server/src/routes/v2/ads.ts` |
| GET | `/v2/projects/:project_id/ads/overview` | `apps/server/src/routes/v2/ads.ts` |
| GET | `/v2/projects/:project_id/ads/reward_rules` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/reward_rules` | `apps/server/src/routes/v2/ads.ts` |
| DELETE | `/v2/projects/:project_id/ads/reward_rules/:rule_id` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/reward_rules/:rule_id` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/reward_rules/actions/reorder` | `apps/server/src/routes/v2/ads.ts` |
| GET | `/v2/projects/:project_id/ads/reward_verifications` | `apps/server/src/routes/v2/ads.ts` |
| POST | `/v2/projects/:project_id/ads/reward_verifications/test` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/ads.ts` |
| GET | `/v2/projects/:project_id/apps` | `apps/server/src/routes/v2/apps.ts` |
| POST | `/v2/projects/:project_id/apps` | `apps/server/src/routes/v2/apps.ts` |
| DELETE | `/v2/projects/:project_id/apps/:app_id` | `apps/server/src/routes/v2/apps.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id` | `apps/server/src/routes/v2/apps.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id` | `apps/server/src/routes/v2/apps.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/public_api_keys` | `apps/server/src/routes/v2/apps.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/apps.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/apps.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/apps.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/apps.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/apps.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/apps.ts` |
| GET | `/v2/projects/:project_id/ai` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/ai/conversations` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/conversations` | `apps/server/src/routes/v2/assistant.ts` |
| DELETE | `/v2/projects/:project_id/ai/conversations/:conversation_id` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/ai/conversations/:conversation_id` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/conversations/:conversation_id` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/conversations/:conversation_id/chat` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/conversations/:conversation_id/stop` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/ai/conversations/:conversation_id/stream` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/files` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/ai/files/:file_id` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/ai/first_sale` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/first_sale/dismiss` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/ai/insights` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/insights/refresh` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/ai/mentions` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/settings` | `apps/server/src/routes/v2/assistant.ts` |
| POST | `/v2/projects/:project_id/ai/storekit` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `principal` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `principal` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `principal` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `principal` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `principal` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/assistant.ts` |
| GET | `/v2/projects/:project_id/attribution/report` | `apps/server/src/routes/v2/attribution.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/attribution.ts` |
| GET | `/v2/projects/:project_id/audit_logs` | `apps/server/src/routes/v2/audit.ts` |
| GET | `principal` | `apps/server/src/routes/v2/audit.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/audit.ts` |
| GET | `/v2/projects/:project_id/auth/identities` | `apps/server/src/routes/v2/auth.ts` |
| DELETE | `/v2/projects/:project_id/auth/identities/:provider_id/:subject` | `apps/server/src/routes/v2/auth.ts` |
| GET | `/v2/projects/:project_id/auth/identities/:provider_id/:subject` | `apps/server/src/routes/v2/auth.ts` |
| GET | `/v2/projects/:project_id/auth/providers` | `apps/server/src/routes/v2/auth.ts` |
| POST | `/v2/projects/:project_id/auth/providers` | `apps/server/src/routes/v2/auth.ts` |
| DELETE | `/v2/projects/:project_id/auth/providers/:provider_id` | `apps/server/src/routes/v2/auth.ts` |
| GET | `/v2/projects/:project_id/auth/providers/:provider_id` | `apps/server/src/routes/v2/auth.ts` |
| POST | `/v2/projects/:project_id/auth/providers/:provider_id` | `apps/server/src/routes/v2/auth.ts` |
| POST | `/v2/projects/:project_id/auth/providers/:provider_id/actions/test` | `apps/server/src/routes/v2/auth.ts` |
| GET | `/v2/projects/:project_id/auth/settings` | `apps/server/src/routes/v2/auth.ts` |
| POST | `/v2/projects/:project_id/auth/settings` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/auth.ts` |
| GET | `/v2/projects/:project_id/benchmarks` | `apps/server/src/routes/v2/benchmarks.ts` |
| GET | `/v2/projects/:project_id/benchmarks/settings` | `apps/server/src/routes/v2/benchmarks.ts` |
| POST | `/v2/projects/:project_id/benchmarks/settings` | `apps/server/src/routes/v2/benchmarks.ts` |
| GET | `principal` | `apps/server/src/routes/v2/benchmarks.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/benchmarks.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/benchmarks.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/benchmarks.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/invoices` | `apps/server/src/routes/v2/billing-excluded.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/invoices/:invoice_id/file` | `apps/server/src/routes/v2/billing-excluded.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/billing-excluded.ts` |
| GET | `/v2/projects/:project_id/chart_annotations` | `apps/server/src/routes/v2/chart-extras.ts` |
| POST | `/v2/projects/:project_id/chart_annotations` | `apps/server/src/routes/v2/chart-extras.ts` |
| DELETE | `/v2/projects/:project_id/chart_annotations/:annotation_id` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `/v2/projects/:project_id/chart_annotations/:annotation_id` | `apps/server/src/routes/v2/chart-extras.ts` |
| PATCH | `/v2/projects/:project_id/chart_annotations/:annotation_id` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `/v2/projects/:project_id/chart_shares` | `apps/server/src/routes/v2/chart-extras.ts` |
| POST | `/v2/projects/:project_id/chart_shares` | `apps/server/src/routes/v2/chart-extras.ts` |
| DELETE | `/v2/projects/:project_id/chart_shares/:share_id` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `/v2/projects/:project_id/charts/:chart_name/customers` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `environment` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `principal` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `principal` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/chart-extras.ts` |
| GET | `/v2/projects/:project_id/charts/:chart_name` | `apps/server/src/routes/v2/charts.ts` |
| GET | `/v2/projects/:project_id/charts/:chart_name/options` | `apps/server/src/routes/v2/charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/charts.ts` |
| GET | `principal` | `apps/server/src/routes/v2/common.ts` |
| DELETE | `starting_after` | `apps/server/src/routes/v2/common.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/store_kit_config` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `/v2/projects/:project_id/customer_center_config` | `apps/server/src/routes/v2/customer-extras.ts` |
| POST | `/v2/projects/:project_id/customer_center_config` | `apps/server/src/routes/v2/customer-extras.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/actions/transfer` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/customer_center` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `/v2/projects/:project_id/subscriptions/:subscription_id/authenticated_management_url` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-extras.ts` |
| GET | `/v2/projects/:project_id/customer_lists` | `apps/server/src/routes/v2/customer-lists.ts` |
| GET | `/v2/projects/:project_id/customer_lists/export` | `apps/server/src/routes/v2/customer-lists.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-lists.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customer-lists.ts` |
| GET | `/v2/projects/:project_id/customers` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/customers` | `apps/server/src/routes/v2/customers.ts` |
| DELETE | `/v2/projects/:project_id/customers/:customer_id` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/actions/assign_offering` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/actions/grant_entitlement` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/actions/revoke_granted_entitlement` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/active_entitlements` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/aliases` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/attributes` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/attributes` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/attribution` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/events` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/purchases` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/subscriptions` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/purchases` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/purchases/:purchase_id` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/purchases/:purchase_id/actions/refund` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/purchases/:purchase_id/entitlements` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/subscriptions` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/subscriptions/:subscription_id` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/subscriptions/:subscription_id/actions/cancel` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/subscriptions/:subscription_id/actions/extend` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/subscriptions/:subscription_id/actions/refund` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/subscriptions/:subscription_id/entitlements` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/subscriptions/:subscription_id/transactions` | `apps/server/src/routes/v2/customers.ts` |
| POST | `/v2/projects/:project_id/subscriptions/:subscription_id/transactions/:transaction_id/actions/refund` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/customers.ts` |
| GET | `/v2/projects/:project_id/integrations/exports` | `apps/server/src/routes/v2/data-exports.ts` |
| POST | `/v2/projects/:project_id/integrations/exports` | `apps/server/src/routes/v2/data-exports.ts` |
| DELETE | `/v2/projects/:project_id/integrations/exports/:export_id` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `/v2/projects/:project_id/integrations/exports/:export_id` | `apps/server/src/routes/v2/data-exports.ts` |
| POST | `/v2/projects/:project_id/integrations/exports/:export_id` | `apps/server/src/routes/v2/data-exports.ts` |
| POST | `/v2/projects/:project_id/integrations/exports/:export_id/actions/check` | `apps/server/src/routes/v2/data-exports.ts` |
| POST | `/v2/projects/:project_id/integrations/exports/:export_id/actions/run` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `/v2/projects/:project_id/integrations/exports/:export_id/runs` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `/v2/projects/:project_id/integrations/exports/columns` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/data-exports.ts` |
| GET | `/v2/projects/:project_id/discounts` | `apps/server/src/routes/v2/discounts.ts` |
| POST | `/v2/projects/:project_id/discounts` | `apps/server/src/routes/v2/discounts.ts` |
| DELETE | `/v2/projects/:project_id/discounts/:discount_id` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `/v2/projects/:project_id/discounts/:discount_id` | `apps/server/src/routes/v2/discounts.ts` |
| PATCH | `/v2/projects/:project_id/discounts/:discount_id` | `apps/server/src/routes/v2/discounts.ts` |
| POST | `/v2/projects/:project_id/discounts/:discount_id/actions/disable` | `apps/server/src/routes/v2/discounts.ts` |
| POST | `/v2/projects/:project_id/discounts/:discount_id/actions/enable` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `/v2/projects/:project_id/discounts/:discount_id/discount_codes` | `apps/server/src/routes/v2/discounts.ts` |
| POST | `/v2/projects/:project_id/discounts/:discount_id/discount_codes` | `apps/server/src/routes/v2/discounts.ts` |
| DELETE | `/v2/projects/:project_id/discounts/:discount_id/discount_codes/:discount_code` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `/v2/projects/:project_id/web_discounts` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/discounts.ts` |
| GET | `/v2/projects/:project_id/entitlements` | `apps/server/src/routes/v2/entitlements.ts` |
| POST | `/v2/projects/:project_id/entitlements` | `apps/server/src/routes/v2/entitlements.ts` |
| DELETE | `/v2/projects/:project_id/entitlements/:entitlement_id` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `/v2/projects/:project_id/entitlements/:entitlement_id` | `apps/server/src/routes/v2/entitlements.ts` |
| POST | `/v2/projects/:project_id/entitlements/:entitlement_id` | `apps/server/src/routes/v2/entitlements.ts` |
| POST | `/v2/projects/:project_id/entitlements/:entitlement_id/actions/${action}` | `apps/server/src/routes/v2/entitlements.ts` |
| POST | `/v2/projects/:project_id/entitlements/:entitlement_id/actions/attach_products` | `apps/server/src/routes/v2/entitlements.ts` |
| POST | `/v2/projects/:project_id/entitlements/:entitlement_id/actions/detach_products` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `/v2/projects/:project_id/entitlements/:entitlement_id/products` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/entitlements.ts` |
| GET | `/v2/projects/:project_id/experiments` | `apps/server/src/routes/v2/experiments.ts` |
| POST | `/v2/projects/:project_id/experiments` | `apps/server/src/routes/v2/experiments.ts` |
| DELETE | `/v2/projects/:project_id/experiments/:experiment_id` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `/v2/projects/:project_id/experiments/:experiment_id` | `apps/server/src/routes/v2/experiments.ts` |
| POST | `/v2/projects/:project_id/experiments/:experiment_id` | `apps/server/src/routes/v2/experiments.ts` |
| POST | `/v2/projects/:project_id/experiments/:experiment_id/actions/pause` | `apps/server/src/routes/v2/experiments.ts` |
| POST | `/v2/projects/:project_id/experiments/:experiment_id/actions/start` | `apps/server/src/routes/v2/experiments.ts` |
| POST | `/v2/projects/:project_id/experiments/:experiment_id/actions/stop` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `/v2/projects/:project_id/experiments/:experiment_id/results` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `/v2/projects/:project_id/experiments/:experiment_id/results/export` | `apps/server/src/routes/v2/experiments.ts` |
| POST | `/v2/projects/:project_id/experiments/actions/estimate` | `apps/server/src/routes/v2/experiments.ts` |
| POST | `/v2/projects/:project_id/experiments/actions/reorder` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/experiments.ts` |
| GET | `/v2/projects/:project_id/api_keys` | `apps/server/src/routes/v2/extensions.ts` |
| POST | `/v2/projects/:project_id/api_keys` | `apps/server/src/routes/v2/extensions.ts` |
| DELETE | `/v2/projects/:project_id/api_keys/:key_id` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/customer_summaries` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/events` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/metrics/history` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/setup_health` | `apps/server/src/routes/v2/extensions.ts` |
| POST | `/v2/projects/:project_id/test_purchases` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/transactions` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/webhooks` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/webhooks/:webhook_id/deliveries` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `/v2/projects/:project_id/webhooks/:webhook_id/deliveries/:delivery_id` | `apps/server/src/routes/v2/extensions.ts` |
| POST | `/v2/projects/:project_id/webhooks/:webhook_id/deliveries/:delivery_id/retry` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `principal` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `principal` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/extensions.ts` |
| POST | `/v2/projects/:project_id/import/apps/:app_id/public_key` | `apps/server/src/routes/v2/import.ts` |
| POST | `/v2/projects/:project_id/import/customers` | `apps/server/src/routes/v2/import.ts` |
| GET | `/v2/projects/:project_id/import/status` | `apps/server/src/routes/v2/import.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/import.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/import.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/import.ts` |
| ALL | `/v2/*` | `apps/server/src/routes/v2/index.ts` |
| GET | `principal` | `apps/server/src/routes/v2/index.ts` |
| GET | `/v2/projects/:project_id/integrations/webhooks` | `apps/server/src/routes/v2/integrations.ts` |
| POST | `/v2/projects/:project_id/integrations/webhooks` | `apps/server/src/routes/v2/integrations.ts` |
| DELETE | `/v2/projects/:project_id/integrations/webhooks/:webhook_integration_id` | `apps/server/src/routes/v2/integrations.ts` |
| GET | `/v2/projects/:project_id/integrations/webhooks/:webhook_integration_id` | `apps/server/src/routes/v2/integrations.ts` |
| POST | `/v2/projects/:project_id/integrations/webhooks/:webhook_integration_id` | `apps/server/src/routes/v2/integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/integrations.ts` |
| GET | `deps` | `apps/server/src/routes/v2/live-gate.ts` |
| GET | `principal` | `apps/server/src/routes/v2/live-gate.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/live-gate.ts` |
| DELETE | `/v2/projects/:project_id/collaborators/:user_id` | `apps/server/src/routes/v2/members.ts` |
| POST | `/v2/projects/:project_id/collaborators/:user_id` | `apps/server/src/routes/v2/members.ts` |
| GET | `/v2/projects/:project_id/invites` | `apps/server/src/routes/v2/members.ts` |
| POST | `/v2/projects/:project_id/invites` | `apps/server/src/routes/v2/members.ts` |
| DELETE | `/v2/projects/:project_id/invites/:invite_id` | `apps/server/src/routes/v2/members.ts` |
| POST | `/v2/projects/:project_id/invites/:invite_id/actions/resend` | `apps/server/src/routes/v2/members.ts` |
| GET | `principal` | `apps/server/src/routes/v2/members.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/members.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/members.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/members.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/members.ts` |
| GET | `/v2/projects/:project_id/metrics/overview` | `apps/server/src/routes/v2/metrics.ts` |
| GET | `/v2/projects/:project_id/metrics/revenue` | `apps/server/src/routes/v2/metrics.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/metrics.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/metrics.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/metrics.ts` |
| GET | `/v2/projects/:project_id/export` | `apps/server/src/routes/v2/moves.ts` |
| GET | `/v2/projects/:project_id/exports` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/exports` | `apps/server/src/routes/v2/moves.ts` |
| DELETE | `/v2/projects/:project_id/exports/:export_id` | `apps/server/src/routes/v2/moves.ts` |
| GET | `/v2/projects/:project_id/exports/:export_id` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/exports/:export_id/actions/advance` | `apps/server/src/routes/v2/moves.ts` |
| GET | `/v2/projects/:project_id/exports/:export_id/files/*` | `apps/server/src/routes/v2/moves.ts` |
| GET | `/v2/projects/:project_id/move` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/move` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/move/actions/advance` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/move/cancel` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/move/finish` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/move/forward` | `apps/server/src/routes/v2/moves.ts` |
| POST | `/v2/projects/:project_id/move/pause` | `apps/server/src/routes/v2/moves.ts` |
| GET | `principal` | `apps/server/src/routes/v2/moves.ts` |
| GET | `principal` | `apps/server/src/routes/v2/moves.ts` |
| GET | `principal` | `apps/server/src/routes/v2/moves.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/moves.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/moves.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/moves.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/moves.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/moves.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/moves.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/moves.ts` |
| GET | `/v2/projects/:project_id/offerings` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/offerings` | `apps/server/src/routes/v2/offerings.ts` |
| DELETE | `/v2/projects/:project_id/offerings/:offering_id` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `/v2/projects/:project_id/offerings/:offering_id` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/offerings/:offering_id` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/offerings/:offering_id/actions/archive` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/offerings/:offering_id/actions/duplicate` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/offerings/:offering_id/actions/unarchive` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `/v2/projects/:project_id/offerings/:offering_id/packages` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/offerings/:offering_id/packages` | `apps/server/src/routes/v2/offerings.ts` |
| DELETE | `/v2/projects/:project_id/packages/:package_id` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `/v2/projects/:project_id/packages/:package_id` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/packages/:package_id` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/packages/:package_id/actions/attach_products` | `apps/server/src/routes/v2/offerings.ts` |
| POST | `/v2/projects/:project_id/packages/:package_id/actions/detach_products` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `/v2/projects/:project_id/packages/:package_id/products` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/offerings.ts` |
| GET | `/v2/projects/:project_id/integrations/catalog` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `/v2/projects/:project_id/integrations/partners` | `apps/server/src/routes/v2/partner-integrations.ts` |
| POST | `/v2/projects/:project_id/integrations/partners` | `apps/server/src/routes/v2/partner-integrations.ts` |
| DELETE | `/v2/projects/:project_id/integrations/partners/:integration_id` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `/v2/projects/:project_id/integrations/partners/:integration_id` | `apps/server/src/routes/v2/partner-integrations.ts` |
| POST | `/v2/projects/:project_id/integrations/partners/:integration_id` | `apps/server/src/routes/v2/partner-integrations.ts` |
| POST | `/v2/projects/:project_id/integrations/partners/:integration_id/actions/replay` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `/v2/projects/:project_id/integrations/partners/:integration_id/deliveries` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `/v2/projects/:project_id/integrations/partners/:integration_id/deliveries/:delivery_id` | `apps/server/src/routes/v2/partner-integrations.ts` |
| POST | `/v2/projects/:project_id/integrations/partners/:integration_id/deliveries/:delivery_id/retry` | `apps/server/src/routes/v2/partner-integrations.ts` |
| POST | `/v2/projects/:project_id/integrations/partners/:integration_id/test` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `principal` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/partner-integrations.ts` |
| GET | `/v2/projects/:project_id/payment_recovery` | `apps/server/src/routes/v2/payment-recovery.ts` |
| POST | `/v2/projects/:project_id/payment_recovery` | `apps/server/src/routes/v2/payment-recovery.ts` |
| POST | `/v2/projects/:project_id/payment_recovery/actions/run` | `apps/server/src/routes/v2/payment-recovery.ts` |
| POST | `/v2/projects/:project_id/payment_recovery/actions/send_test` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `/v2/projects/:project_id/payment_recovery/cases` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `/v2/projects/:project_id/payment_recovery/stats` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/payment-recovery.ts` |
| GET | `/v2/projects/:project_id/fonts` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/fonts` | `apps/server/src/routes/v2/paywalls.ts` |
| DELETE | `/v2/projects/:project_id/fonts/:font_id` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/media_assets` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/media_assets` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/paywall_templates` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/paywalls` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls` | `apps/server/src/routes/v2/paywalls.ts` |
| DELETE | `/v2/projects/:project_id/paywalls/:paywall_id` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/paywalls/:paywall_id` | `apps/server/src/routes/v2/paywalls.ts` |
| PATCH | `/v2/projects/:project_id/paywalls/:paywall_id` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/:paywall_id/actions/attach_offering` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/:paywall_id/actions/detach_offering` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/:paywall_id/actions/duplicate` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/:paywall_id/actions/publish` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/:paywall_id/actions/unpublish` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/paywalls/:paywall_id/template` | `apps/server/src/routes/v2/paywalls.ts` |
| PUT | `/v2/projects/:project_id/paywalls/:paywall_id/template` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/paywalls/:paywall_id/versions` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/:paywall_id/versions` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/paywalls/:paywall_id/versions/:version_id` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/:paywall_id/versions/:version_id/actions/restore` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `/v2/projects/:project_id/paywalls/ai` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/generate` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/paywalls/validate` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `principal` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/paywalls.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/store_prices/actions/refresh` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/store_products/export.csv` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `/v2/projects/:project_id/product_edits` | `apps/server/src/routes/v2/product-editor.ts` |
| POST | `/v2/projects/:project_id/product_edits` | `apps/server/src/routes/v2/product-editor.ts` |
| DELETE | `/v2/projects/:project_id/product_edits/:edit_id` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `/v2/projects/:project_id/product_edits/:edit_id` | `apps/server/src/routes/v2/product-editor.ts` |
| POST | `/v2/projects/:project_id/product_edits/:edit_id` | `apps/server/src/routes/v2/product-editor.ts` |
| POST | `/v2/projects/:project_id/product_edits/:edit_id/actions/${action}` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `/v2/projects/:project_id/store_prices` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `${l.appId}\|${l.storeIdentifier}` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `${l.appId}\|${l.storeIdentifier}` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `principal` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `principal` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/product-editor.ts` |
| GET | `/v2/projects/:project_id/products` | `apps/server/src/routes/v2/products.ts` |
| POST | `/v2/projects/:project_id/products` | `apps/server/src/routes/v2/products.ts` |
| DELETE | `/v2/projects/:project_id/products/:product_id` | `apps/server/src/routes/v2/products.ts` |
| GET | `/v2/projects/:project_id/products/:product_id` | `apps/server/src/routes/v2/products.ts` |
| POST | `/v2/projects/:project_id/products/:product_id` | `apps/server/src/routes/v2/products.ts` |
| POST | `/v2/projects/:project_id/products/:product_id/actions/${action}` | `apps/server/src/routes/v2/products.ts` |
| GET | `/v2/projects/:project_id/products/:product_id/prices` | `apps/server/src/routes/v2/products.ts` |
| DELETE | `/v2/projects/:project_id/products/:product_id/prices/:currency` | `apps/server/src/routes/v2/products.ts` |
| PATCH | `/v2/projects/:project_id/products/:product_id/prices/:currency` | `apps/server/src/routes/v2/products.ts` |
| GET | `/v2/projects/:project_id/products/:product_id/test_store_prices` | `apps/server/src/routes/v2/products.ts` |
| POST | `/v2/projects/:project_id/products/:product_id/test_store_prices` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/products.ts` |
| GET | `/v2/projects/:project_id/blocked_customers` | `apps/server/src/routes/v2/project-settings.ts` |
| POST | `/v2/projects/:project_id/blocked_customers` | `apps/server/src/routes/v2/project-settings.ts` |
| DELETE | `/v2/projects/:project_id/blocked_customers/:app_user_id` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `/v2/projects/:project_id/blocked_customers/:app_user_id` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `/v2/projects/:project_id/brand` | `apps/server/src/routes/v2/project-settings.ts` |
| POST | `/v2/projects/:project_id/brand` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `/v2/projects/:project_id/verified_metrics` | `apps/server/src/routes/v2/project-settings.ts` |
| POST | `/v2/projects/:project_id/verified_metrics` | `apps/server/src/routes/v2/project-settings.ts` |
| POST | `/v2/projects/:project_id/verified_metrics/actions/publish` | `apps/server/src/routes/v2/project-settings.ts` |
| POST | `/v2/projects/:project_id/verified_metrics/actions/unpublish` | `apps/server/src/routes/v2/project-settings.ts` |
| PUT | `/v2/projects/:project_id/verified_metrics/domain` | `apps/server/src/routes/v2/project-settings.ts` |
| POST | `/v2/projects/:project_id/verified_metrics/domain/actions/verify` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `/v2/projects/:project_id/verified_metrics/monthly_history` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `/v2/projects/:project_id/verified_metrics/slug_availability` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `principal` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/project-settings.ts` |
| GET | `/v2/projects` | `apps/server/src/routes/v2/projects.ts` |
| POST | `/v2/projects` | `apps/server/src/routes/v2/projects.ts` |
| GET | `principal` | `apps/server/src/routes/v2/projects.ts` |
| GET | `principal` | `apps/server/src/routes/v2/projects.ts` |
| GET | `/v2/projects/:project_id/refund_control` | `apps/server/src/routes/v2/refund-control.ts` |
| POST | `/v2/projects/:project_id/refund_control` | `apps/server/src/routes/v2/refund-control.ts` |
| GET | `/v2/projects/:project_id/refund_control/stats` | `apps/server/src/routes/v2/refund-control.ts` |
| GET | `/v2/projects/:project_id/refund_requests` | `apps/server/src/routes/v2/refund-control.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/refund-control.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/refund-control.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/refund-control.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/refund-control.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/retention_messaging` | `apps/server/src/routes/v2/retention.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/retention_messaging` | `apps/server/src/routes/v2/retention.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/retention_messaging/actions/sync` | `apps/server/src/routes/v2/retention.ts` |
| GET | `/v2/projects/:project_id/retention_offers` | `apps/server/src/routes/v2/retention.ts` |
| POST | `/v2/projects/:project_id/retention_offers` | `apps/server/src/routes/v2/retention.ts` |
| DELETE | `/v2/projects/:project_id/retention_offers/:offer_id` | `apps/server/src/routes/v2/retention.ts` |
| POST | `/v2/projects/:project_id/retention_offers/:offer_id` | `apps/server/src/routes/v2/retention.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/retention.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/retention.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/retention.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/retention.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/retention.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/retention.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/retention.ts` |
| GET | `/v2/projects/:project_id/saved_charts` | `apps/server/src/routes/v2/saved-charts.ts` |
| POST | `/v2/projects/:project_id/saved_charts` | `apps/server/src/routes/v2/saved-charts.ts` |
| DELETE | `/v2/projects/:project_id/saved_charts/:saved_chart_id` | `apps/server/src/routes/v2/saved-charts.ts` |
| GET | `/v2/projects/:project_id/saved_charts/:saved_chart_id` | `apps/server/src/routes/v2/saved-charts.ts` |
| PATCH | `/v2/projects/:project_id/saved_charts/:saved_chart_id` | `apps/server/src/routes/v2/saved-charts.ts` |
| GET | `principal` | `apps/server/src/routes/v2/saved-charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/saved-charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/saved-charts.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/saved-charts.ts` |
| DELETE | `/v2/projects/:project_id` | `apps/server/src/routes/v2/setup.ts` |
| GET | `/v2/projects/:project_id` | `apps/server/src/routes/v2/setup.ts` |
| POST | `/v2/projects/:project_id` | `apps/server/src/routes/v2/setup.ts` |
| POST | `/v2/projects/:project_id/actions/transfer_ownership` | `apps/server/src/routes/v2/setup.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/actions/apply_notification_settings` | `apps/server/src/routes/v2/setup.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/actions/mass_extend` | `apps/server/src/routes/v2/setup.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/actions/verify_app_store_connect_key` | `apps/server/src/routes/v2/setup.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/actions/verify_credentials` | `apps/server/src/routes/v2/setup.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/mass_extensions/:request_id` | `apps/server/src/routes/v2/setup.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/sample_app` | `apps/server/src/routes/v2/setup.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/store_settings` | `apps/server/src/routes/v2/setup.ts` |
| GET | `/v2/projects/:project_id/collaborators` | `apps/server/src/routes/v2/setup.ts` |
| POST | `/v2/projects/:project_id/integrations/webhooks/:webhook_integration_id/test` | `apps/server/src/routes/v2/setup.ts` |
| GET | `principal` | `apps/server/src/routes/v2/setup.ts` |
| GET | `principal` | `apps/server/src/routes/v2/setup.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/setup.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/setup.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/setup.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/setup.ts` |
| GET | `${p.appId}\|${p.storeIdentifier}` | `apps/server/src/routes/v2/shapes.ts` |
| GET | `${p.appId}\|${p.storeIdentifier}` | `apps/server/src/routes/v2/shapes.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/store_products` | `apps/server/src/routes/v2/store-import.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/store_products/actions/import` | `apps/server/src/routes/v2/store-import.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/store-import.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/actions/restore_purchase_by_order_id` | `apps/server/src/routes/v2/store-ops.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/win_back_offers` | `apps/server/src/routes/v2/store-ops.ts` |
| POST | `/v2/projects/:project_id/products/:product_id/create_in_store` | `apps/server/src/routes/v2/store-ops.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/store-ops.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/store-ops.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/store-ops.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/stripe_connect` | `apps/server/src/routes/v2/stripe-connect.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/stripe_connect/actions/disconnect` | `apps/server/src/routes/v2/stripe-connect.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/stripe_connect/actions/finish` | `apps/server/src/routes/v2/stripe-connect.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/stripe_connect/actions/start` | `apps/server/src/routes/v2/stripe-connect.ts` |
| GET | `principal` | `apps/server/src/routes/v2/stripe-connect.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/stripe-connect.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/authenticate` | `apps/server/src/routes/v2/subscriber-auth.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/subscriber-auth.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/support_summary` | `apps/server/src/routes/v2/support.ts` |
| GET | `/v2/projects/:project_id/support_summaries` | `apps/server/src/routes/v2/support.ts` |
| GET | `/v2/projects/:project_id/support_tickets` | `apps/server/src/routes/v2/support.ts` |
| GET | `/v2/projects/:project_id/support_tickets/:ticket_id` | `apps/server/src/routes/v2/support.ts` |
| POST | `/v2/projects/:project_id/support_tickets/:ticket_id` | `apps/server/src/routes/v2/support.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/support.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/support.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/support.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/support.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/support.ts` |
| GET | `/v2/projects/:project_id/audiences` | `apps/server/src/routes/v2/targeting.ts` |
| POST | `/v2/projects/:project_id/audiences` | `apps/server/src/routes/v2/targeting.ts` |
| DELETE | `/v2/projects/:project_id/audiences/:audience_id` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `/v2/projects/:project_id/audiences/:audience_id` | `apps/server/src/routes/v2/targeting.ts` |
| POST | `/v2/projects/:project_id/audiences/:audience_id` | `apps/server/src/routes/v2/targeting.ts` |
| POST | `/v2/projects/:project_id/audiences/actions/preview` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `/v2/projects/:project_id/audiences/filter_options` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `/v2/projects/:project_id/targeting_rules` | `apps/server/src/routes/v2/targeting.ts` |
| POST | `/v2/projects/:project_id/targeting_rules` | `apps/server/src/routes/v2/targeting.ts` |
| DELETE | `/v2/projects/:project_id/targeting_rules/:rule_id` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `/v2/projects/:project_id/targeting_rules/:rule_id` | `apps/server/src/routes/v2/targeting.ts` |
| POST | `/v2/projects/:project_id/targeting_rules/:rule_id` | `apps/server/src/routes/v2/targeting.ts` |
| POST | `/v2/projects/:project_id/targeting_rules/actions/reorder` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/targeting.ts` |
| GET | `/v2/projects/:project_id/customers/:customer_id/virtual_currencies` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/virtual_currencies/transactions` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| POST | `/v2/projects/:project_id/customers/:customer_id/virtual_currencies/update_balance` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `/v2/projects/:project_id/virtual_currencies` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| POST | `/v2/projects/:project_id/virtual_currencies` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| DELETE | `/v2/projects/:project_id/virtual_currencies/:virtual_currency_code` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `/v2/projects/:project_id/virtual_currencies/:virtual_currency_code` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| POST | `/v2/projects/:project_id/virtual_currencies/:virtual_currency_code` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| POST | `/v2/projects/:project_id/virtual_currencies/:virtual_currency_code/actions/${action}` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/virtual-currencies.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/web_config` | `apps/server/src/routes/v2/web.ts` |
| PUT | `/v2/projects/:project_id/apps/:app_id/web_config` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/apps/:app_id/web_products` | `apps/server/src/routes/v2/web.ts` |
| POST | `/v2/projects/:project_id/apps/:app_id/web_products` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/funnels` | `apps/server/src/routes/v2/web.ts` |
| POST | `/v2/projects/:project_id/funnels` | `apps/server/src/routes/v2/web.ts` |
| DELETE | `/v2/projects/:project_id/funnels/:funnel_id` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/funnels/:funnel_id` | `apps/server/src/routes/v2/web.ts` |
| PATCH | `/v2/projects/:project_id/funnels/:funnel_id` | `apps/server/src/routes/v2/web.ts` |
| POST | `/v2/projects/:project_id/funnels/:funnel_id/actions/publish` | `apps/server/src/routes/v2/web.ts` |
| POST | `/v2/projects/:project_id/funnels/:funnel_id/actions/unpublish` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/funnels/:funnel_id/analytics` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/funnels/:funnel_id/preview_data` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/funnels/ai` | `apps/server/src/routes/v2/web.ts` |
| POST | `/v2/projects/:project_id/funnels/generate` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/purchase_links` | `apps/server/src/routes/v2/web.ts` |
| POST | `/v2/projects/:project_id/purchase_links` | `apps/server/src/routes/v2/web.ts` |
| DELETE | `/v2/projects/:project_id/purchase_links/:link_id` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/purchase_links/:link_id` | `apps/server/src/routes/v2/web.ts` |
| PATCH | `/v2/projects/:project_id/purchase_links/:link_id` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/web` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/web_domain` | `apps/server/src/routes/v2/web.ts` |
| PUT | `/v2/projects/:project_id/web_domain` | `apps/server/src/routes/v2/web.ts` |
| POST | `/v2/projects/:project_id/web_domain/actions/verify` | `apps/server/src/routes/v2/web.ts` |
| GET | `principal` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/web.ts` |
| GET | `/v2/projects/:project_id/winback_campaigns` | `apps/server/src/routes/v2/winback.ts` |
| POST | `/v2/projects/:project_id/winback_campaigns` | `apps/server/src/routes/v2/winback.ts` |
| DELETE | `/v2/projects/:project_id/winback_campaigns/:campaign_id` | `apps/server/src/routes/v2/winback.ts` |
| GET | `/v2/projects/:project_id/winback_campaigns/:campaign_id` | `apps/server/src/routes/v2/winback.ts` |
| POST | `/v2/projects/:project_id/winback_campaigns/:campaign_id` | `apps/server/src/routes/v2/winback.ts` |
| POST | `/v2/projects/:project_id/winback_campaigns/:campaign_id/actions/preview` | `apps/server/src/routes/v2/winback.ts` |
| POST | `/v2/projects/:project_id/winback_campaigns/:campaign_id/actions/run` | `apps/server/src/routes/v2/winback.ts` |
| POST | `/v2/projects/:project_id/winback_campaigns/:campaign_id/actions/send_test` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `projectId` | `apps/server/src/routes/v2/winback.ts` |
| GET | `/verified/:slug` | `apps/server/src/routes/verified.ts` |
| GET | `/verified/:slug/icon` | `apps/server/src/routes/verified.ts` |
| GET | `/verified/:slug/metrics.json` | `apps/server/src/routes/verified.ts` |
| GET | `/verified/:slug/og.png` | `apps/server/src/routes/verified.ts` |
| GET | `/v2/organizations/:org_id/exports/:kind` | `ee/server/exports.ts` |
| GET | `/v2/organizations/:org_id/exports/public_key` | `ee/server/exports.ts` |
| GET | `${x.m.projectId}\|${x.u.id}` | `ee/server/exports.ts` |
| GET | `/v2/enterprise` | `ee/server/index.ts` |
| GET | `/v2/organizations` | `ee/server/orgs.ts` |
| POST | `/v2/organizations` | `ee/server/orgs.ts` |
| DELETE | `/v2/organizations/:org_id` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/audit_logs` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/members` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/members` | `ee/server/orgs.ts` |
| DELETE | `/v2/organizations/:org_id/members/:user_id` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/members/:user_id` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/overview` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/projects` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/projects` | `ee/server/orgs.ts` |
| DELETE | `/v2/organizations/:org_id/projects/:project_id` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/projects/:project_id/members` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/projects/:project_id/members/:user_id` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/projects/:project_id/region` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/role_mappings` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/role_mappings` | `ee/server/orgs.ts` |
| DELETE | `/v2/organizations/:org_id/role_mappings/:mapping_id` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/roles` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/roles` | `ee/server/orgs.ts` |
| DELETE | `/v2/organizations/:org_id/roles/:role_id` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/roles/:role_id` | `ee/server/orgs.ts` |
| POST | `/v2/organizations/:org_id/roles/:role_id` | `ee/server/orgs.ts` |
| GET | `/v2/organizations/:org_id/scopes` | `ee/server/orgs.ts` |
| ALL | `/scim/v2/*` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/Groups` | `ee/server/scim/routes.ts` |
| POST | `/scim/v2/Groups` | `ee/server/scim/routes.ts` |
| DELETE | `/scim/v2/Groups/:id` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/Groups/:id` | `ee/server/scim/routes.ts` |
| PATCH | `/scim/v2/Groups/:id` | `ee/server/scim/routes.ts` |
| PUT | `/scim/v2/Groups/:id` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/ResourceTypes` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/ResourceTypes/:name` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/Schemas` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/Schemas/:id` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/ServiceProviderConfig` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/Users` | `ee/server/scim/routes.ts` |
| POST | `/scim/v2/Users` | `ee/server/scim/routes.ts` |
| DELETE | `/scim/v2/Users/:id` | `ee/server/scim/routes.ts` |
| GET | `/scim/v2/Users/:id` | `ee/server/scim/routes.ts` |
| PATCH | `/scim/v2/Users/:id` | `ee/server/scim/routes.ts` |
| PUT | `/scim/v2/Users/:id` | `ee/server/scim/routes.ts` |
| GET | `/v2/organizations/:org_id/scim/groups` | `ee/server/scim/routes.ts` |
| GET | `/v2/organizations/:org_id/scim/tokens` | `ee/server/scim/routes.ts` |
| POST | `/v2/organizations/:org_id/scim/tokens` | `ee/server/scim/routes.ts` |
| DELETE | `/v2/organizations/:org_id/scim/tokens/:token_id` | `ee/server/scim/routes.ts` |
| GET | `scim` | `ee/server/scim/routes.ts` |
| GET | `/v2/organizations/:org_id/sso/domains` | `ee/server/sso/domains.ts` |
| POST | `/v2/organizations/:org_id/sso/domains` | `ee/server/sso/domains.ts` |
| DELETE | `/v2/organizations/:org_id/sso/domains/:domain` | `ee/server/sso/domains.ts` |
| POST | `/v2/organizations/:org_id/sso/domains/:domain/actions/verify` | `ee/server/sso/domains.ts` |
| GET | `/sso/connections/:id/start` | `ee/server/sso/routes.ts` |
| POST | `/sso/lookup` | `ee/server/sso/routes.ts` |
| GET | `/sso/oidc/:id/callback` | `ee/server/sso/routes.ts` |
| POST | `/sso/saml/:id/acs` | `ee/server/sso/routes.ts` |
| GET | `/sso/saml/:id/metadata` | `ee/server/sso/routes.ts` |
| GET | `/sso/start` | `ee/server/sso/routes.ts` |
| GET | `/v2/organizations/:org_id/sso/connections` | `ee/server/sso/routes.ts` |
| POST | `/v2/organizations/:org_id/sso/connections` | `ee/server/sso/routes.ts` |
| DELETE | `/v2/organizations/:org_id/sso/connections/:connection_id` | `ee/server/sso/routes.ts` |
| GET | `/v2/organizations/:org_id/sso/connections/:connection_id` | `ee/server/sso/routes.ts` |
| POST | `/v2/organizations/:org_id/sso/connections/:connection_id` | `ee/server/sso/routes.ts` |

</details>

## Tables

| # | table |
|---:|---|
| 1 | `ad_reward_rules` |
| 2 | `ad_reward_verifications` |
| 3 | `ad_units` |
| 4 | `ai_conversations` |
| 5 | `ai_files` |
| 6 | `ai_insights` |
| 7 | `ai_messages` |
| 8 | `ai_share_cards` |
| 9 | `ai_stream_chunks` |
| 10 | `ai_streams` |
| 11 | `ai_tool_runs` |
| 12 | `ai_usage` |
| 13 | `alerts` |
| 14 | `anomaly_checks` |
| 15 | `api_keys` |
| 16 | `apps` |
| 17 | `archive_blobs` |
| 18 | `audiences` |
| 19 | `audit_logs` |
| 20 | `auth_providers` |
| 21 | `auth_tokens` |
| 22 | `benchmark_aggregates` |
| 23 | `benchmark_project_values` |
| 24 | `benchmark_runs` |
| 25 | `billing_accounts` |
| 26 | `billing_invoices` |
| 27 | `billing_meter_reports` |
| 28 | `billing_notices` |
| 29 | `billing_usage` |
| 30 | `blocked_customers` |
| 31 | `chart_annotations` |
| 32 | `chart_rollup_state` |
| 33 | `chart_rollups` |
| 34 | `chart_shares` |
| 35 | `config_blobs` |
| 36 | `customer_activity` |
| 37 | `customer_aliases` |
| 38 | `customer_attributes` |
| 39 | `customer_attribution` |
| 40 | `customer_counts` |
| 41 | `customers` |
| 42 | `discount_codes` |
| 43 | `discounts` |
| 44 | `email_suppressions` |
| 45 | `entitlement_products` |
| 46 | `entitlements` |
| 47 | `events` |
| 48 | `experiment_enrollments` |
| 49 | `experiments` |
| 50 | `export_jobs` |
| 51 | `export_runs` |
| 52 | `funnel_events` |
| 53 | `funnels` |
| 54 | `fx_rates` |
| 55 | `identity_links` |
| 56 | `identity_sessions` |
| 57 | `integration_deliveries` |
| 58 | `integrations` |
| 59 | `invites` |
| 60 | `journey_feedback` |
| 61 | `journey_sends` |
| 62 | `media_assets` |
| 63 | `memberships` |
| 64 | `non_subscriptions` |
| 65 | `notification_prefs` |
| 66 | `notification_sends` |
| 67 | `oauth_clients` |
| 68 | `oauth_codes` |
| 69 | `offerings` |
| 70 | `package_products` |
| 71 | `packages` |
| 72 | `paywall_versions` |
| 73 | `paywalls` |
| 74 | `product_edit_rows` |
| 75 | `product_edits` |
| 76 | `product_prices` |
| 77 | `products` |
| 78 | `project_exports` |
| 79 | `project_imports` |
| 80 | `project_moves` |
| 81 | `projects` |
| 82 | `purchase_links` |
| 83 | `rate_limits` |
| 84 | `recovery_cases` |
| 85 | `recovery_messages` |
| 86 | `recovery_portal_links` |
| 87 | `refund_policies` |
| 88 | `refund_requests` |
| 89 | `retention_offers` |
| 90 | `saved_charts` |
| 91 | `sdk_events` |
| 92 | `sdk_versions` |
| 93 | `sessions` |
| 94 | `store_listing_syncs` |
| 95 | `store_listings` |
| 96 | `store_notifications` |
| 97 | `stripe_connections` |
| 98 | `subscriber_tokens` |
| 99 | `subscriptions` |
| 100 | `support_tickets` |
| 101 | `targeting_rules` |
| 102 | `transactions` |
| 103 | `two_factor_recovery_codes` |
| 104 | `users` |
| 105 | `verified_pages` |
| 106 | `virtual_currencies` |
| 107 | `virtual_currency_balances` |
| 108 | `virtual_currency_transactions` |
| 109 | `web_checkouts` |
| 110 | `web_configs` |
| 111 | `web_domains` |
| 112 | `web_products` |
| 113 | `webhook_deliveries` |
| 114 | `webhooks` |
| 115 | `winback_campaigns` |
| 116 | `winback_sends` |
