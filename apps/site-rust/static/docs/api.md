---
title: "What APIs does FullRevenue have?"
description: "FullRevenue serves the SDK endpoints, REST API v1, REST API v2 with extensions, store notification endpoints and webhooks, all described in one OpenAPI 3.1 document."
url: https://up.vocostar.com/docs/api
---

# What APIs does FullRevenue have?

One FullRevenue server answers every API below on one port. The reference is generated from [openapi.yaml](https://up.vocostar.com/docs/api/openapi.yaml) (OpenAPI 3.1), which a script checks against the server's route files on every change, so a path in these pages exists in the code.

| API | Paths | Auth | Operations | Reference |
|---|---|---|---|---|
| SDK endpoints and store notifications | `/v1/...`, `/rcbilling/...` | public app key | 74 | [SDK endpoints](https://up.vocostar.com/docs/api/sdk-endpoints.md) |
| REST API v1 | `/v1/subscribers/...` | secret key | 10 | [REST API v1](https://up.vocostar.com/docs/api/rest-v1.md) |
| REST API v2 | `/v2/projects/...` | secret key or dashboard session | 181 | [REST API v2](https://up.vocostar.com/docs/api/rest-v2.md) |
| FullRevenue extensions | `/v2/...`, `/auth/...`, `/oauth/...`, `/pay/...` | secret key, session or none | 300 | [Extensions](https://up.vocostar.com/docs/api/extensions.md) |
| FullRevenue Enterprise | `/v2/enterprise`, `/v2/organizations/...`, `/sso/...`, `/scim/v2/...` | session, SCIM token or none | 65 | [Enterprise](https://up.vocostar.com/docs/api/enterprise.md) |
| Webhooks (sent by FullRevenue) | your URL | HMAC signature | 29 event types | [Webhook events](https://up.vocostar.com/docs/api/webhook-events.md) |

## Quick example

```bash
export FULLREVENUE_URL=http://localhost:8787 SECRET_KEY=sk_... PROJECT_ID=proj...
curl -s "$FULLREVENUE_URL/v2/projects/$PROJECT_ID/customers/user_1" -H "Authorization: Bearer $SECRET_KEY"
```

```json
{
  "object": "customer",
  "id": "user_1",
  "project_id": "proj18pzzkao",
  "first_seen_at": 1790800914012,
  "last_seen_at": 1790800914034,
  "last_seen_app_version": null,
  "last_seen_country": null,
  "last_seen_platform": null,
  "last_seen_platform_version": null,
  "active_entitlements": {
    "object": "list",
    "items": [
      {
        "object": "customer.active_entitlement",
        "entitlement_id": "entl1v0bp6r0qs",
        "expires_at": 1793392914000
      }
    ],
    "next_page": null,
    "url": "/v2/projects/proj18pzzkao/customers/user_1/active_entitlements"
  },
  "experiment": null
}
```

## Conventions

- **Compatible first.** Paths, field names, list envelopes and error formats follow RevenueCat's public API. Operations that exist only in FullRevenue are marked "FullRevenue extension" and carry `x-fullrevenue-extension: true` in the OpenAPI document.
- **Timestamps.** REST v2 and webhooks use epoch milliseconds. SDK customer info uses ISO 8601 strings in UTC with whole seconds.
- **IDs.** Customers are addressed by any of their app user ids. Other objects have prefixed ids: `proj`, `app`, `prod`, `entl`, `ofrng`, `pkge`, `sub_`, `wh_`, `key_`.
- **Pagination.** `limit` (1 to 100, default 20) and `starting_after`; follow `next_page`.

## Use the OpenAPI document

- Import [openapi.yaml](https://up.vocostar.com/docs/api/openapi.yaml) into Postman, Insomnia or Bruno, or generate a client with any OpenAPI 3.1 generator.
- Each operation's `x-source` names the server file that implements it, and `x-scopes` lists the permissions it needs.

## Related

- [Authentication](https://up.vocostar.com/docs/api/authentication.md)
- [Errors](https://up.vocostar.com/docs/api/errors.md)
- [Quickstart](https://up.vocostar.com/docs/getting-started/quickstart.md)
