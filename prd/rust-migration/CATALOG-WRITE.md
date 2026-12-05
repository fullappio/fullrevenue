# Block: v2 catalog writes

Status: routes ported and tested against Docker Postgres. Not committed (agent branch
`rust-migration`).

## Files

| file | what |
|---|---|
| `crates/fr-api/src/catalog_write.rs` (new) | 25 write routes (offerings, packages, entitlements, prices, in-app currencies, `create_in_store`, ownership transfer) |
| `crates/fr-api/src/web_domain.rs` (new) | `PUT …/web_domain`, `POST …/web_domain/actions/verify` |
| `crates/fr-db/src/catalog_write.rs` (new) | the SQL: offerings/packages/products/entitlements, `product_prices` under the product row lock, in-app currencies, project owner, web domain |
| `crates/fr-api/tests/catalog_write_postgres.rs` + `catalog_write_seed.sql` (new) | one Docker-Postgres test covering every route |

Edits to existing files (all `pub(crate)`/mounting only):

- `crates/fr-api/src/catalog.rs`: `shape_offerings`, `package_json` and `entitlement_json` are now
  `pub(crate)`; the two `#[path]` module declarations and the two `.merge(...)` lines below were
  added to `routes()`.
- `crates/fr-api/src/settings.rs`: `project_settings_json` (a `pub(crate)` wrapper over the existing
  `project_shape`), used by the ownership transfer answer.
- `crates/fr-db/src/web.rs`: `domain_from_row`, the shared row mapper the domain writes return.
- `crates/fr-db/src/lib.rs`: `pub mod catalog_write;`.

## Merge lines

`lib.rs` is untouched: `catalog::routes()` mounts both modules.

```rust
// crates/fr-api/src/catalog.rs, inside routes()
.merge(catalog_write::routes())
.merge(web_domain::routes())

#[path = "catalog_write.rs"]
pub(crate) mod catalog_write;

#[path = "web_domain.rs"]
pub(crate) mod web_domain;
```

If the router is merged centrally instead, move those two `#[path]` declarations to `lib.rs`
(`mod catalog_write; mod web_domain;`), delete the four lines from `catalog.rs`, and add
`.merge(catalog_write::routes()).merge(web_domain::routes())` to `router_with_state` — do not keep
both, or the paths are registered twice and axum panics at startup.

## Routes

| method | path | scope |
|---|---|---|
| POST | `/v2/projects/{id}/offerings/{offering_id}/actions/archive` | offerings:read_write |
| POST | `/v2/projects/{id}/offerings/{offering_id}/actions/unarchive` | offerings:read_write |
| POST | `/v2/projects/{id}/offerings/{offering_id}/actions/duplicate` | offerings:read_write |
| GET | `/v2/projects/{id}/offerings/{offering_id}/packages` | packages:read |
| POST | `/v2/projects/{id}/offerings/{offering_id}/packages` | packages:read_write |
| GET | `/v2/projects/{id}/packages/{package_id}` | packages:read |
| POST | `/v2/projects/{id}/packages/{package_id}` | packages:read_write |
| DELETE | `/v2/projects/{id}/packages/{package_id}` | packages:read_write |
| GET | `/v2/projects/{id}/packages/{package_id}/products` | packages:read |
| POST | `/v2/projects/{id}/packages/{package_id}/actions/attach_products` | packages:read_write |
| POST | `/v2/projects/{id}/packages/{package_id}/actions/detach_products` | packages:read_write |
| GET | `/v2/projects/{id}/entitlements/{entitlement_id}/products` | entitlements:read |
| POST | `/v2/projects/{id}/entitlements/{entitlement_id}/actions/attach_products` | entitlements:read_write |
| POST | `/v2/projects/{id}/entitlements/{entitlement_id}/actions/detach_products` | entitlements:read_write |
| GET | `/v2/projects/{id}/products/{product_id}/prices` | products:read |
| GET | `/v2/projects/{id}/products/{product_id}/test_store_prices` | products:read |
| POST | `/v2/projects/{id}/products/{product_id}/test_store_prices` | products:read_write |
| PATCH | `/v2/projects/{id}/products/{product_id}/prices/{currency}` | products:read_write |
| DELETE | `/v2/projects/{id}/products/{product_id}/prices/{currency}` | products:read_write |
| POST | `/v2/projects/{id}/products/{product_id}/create_in_store` | products:read_write |
| GET | `/v2/projects/{id}/virtual_currencies/{code}` | virtual_currencies:read |
| POST | `/v2/projects/{id}/virtual_currencies/{code}` | virtual_currencies:read_write |
| DELETE | `/v2/projects/{id}/virtual_currencies/{code}` | virtual_currencies:read_write |
| POST | `/v2/projects/{id}/actions/transfer_ownership` | projects:read_write |
| PUT | `/v2/projects/{id}/web_domain` | apps:read_write |
| POST | `/v2/projects/{id}/web_domain/actions/verify` | apps:read_write |

`GET …/web_domain` was already served by `crates/fr-api/src/web.rs`.

## Tests

`crates/fr-api/tests/catalog_write_postgres.rs` (Docker `postgres:16-alpine`, the real Drizzle
journal, one project plus a second one for cross-project ids) asserts, with full documents:

- auth: 401 without a principal, 403 for a read-only key and for a viewer, 404 for another
  project's ids;
- offerings: the current offering cannot be archived (422), a running experiment blocks an archive
  (409, exact message), a stopped one does not, archive/unarchive documents, and
  `unarchive_referenced_entities` reactivating the products its packages carry;
- duplicate: 409 on a taken lookup key, 400 on unknown members and a foreign source package, 400
  naming missing products, 409 on overlapping eligibility, 400 when there is no paywall to copy, and
  the 201 copy with packages in order, their products and a revision-1 paywall;
- packages: the ordered list with and without `expand=items.product`, create (default position),
  duplicate lookup key, negative position, detail expand, update keeping the position, delete and
  the 404 after it;
- attach/detach: the one-product-per-app conflict with the exact message, attach of another app's
  product, duplicate ids, a foreign product, the products list, detach, an empty detach list, and
  the database effect;
- entitlements: the products list, attach (deduplicated), detach, a foreign product;
- prices: Test Store list (default first, alphabetical, uppercase), the alias, the Web Billing
  Stripe price, the 400 for another store, add (existing currency updated, default kept), a new
  default (USD) on a product without one, duplicate currencies, update, unknown currency (404), a
  malformed currency (400), remove and the 404 after it;
- in-app currencies: the document, update with normalised grants, clearing the description and
  grants, an unknown grant product, a blank description, delete and its ledger/balance cascade;
- `create_in_store`: 404, the `Invalid input` union, the credentials error, the subscription's
  store information, another store's app, and the documented not-wired 422 `store_error`;
- web domain: the document and DNS records, reserved slug, another project's slug, another
  project's verified domain (web and Verified Metrics), server-owned domains, a slug+domain write
  that clears the check and mints a token, verify without a domain, a resolver failure, the
  six-a-minute limit, a wrong TXT, and the verified answer with `found`;
- ownership transfer: key refusal, viewer refusal, non-collaborator, non-admin, self transfer, the
  successful transfer document with `email_sent: false`, and the old owner's refusal afterwards.

The DNS check runs through a fake `SsoTransport`; no test reaches the network.

## Gaps (recorded)

- `create_in_store` ports the body union, the 404s, the store choice, the credentials and
  `store_information` errors exactly, but the App Store Connect and Play Developer calls themselves
  are not wired (no product-creation client in `fr-stores`), so a configured store answers the
  retryable 422 `store_error` documented in the module.
- `transfer_ownership` cannot recognise a FullRevenue AI caller (`principal.via`), and its email is
  plain text rather than the shared layout template; `email_sent` reports the mailer's answer.
- The TypeScript's per-host domain cache (`projectForHost`/`forgetHost`) is not ported, so there is
  nothing to invalidate.
- The v2 audit-log middleware and the Cloud go-live gate remain v2-wide gaps (`crates/fr-api/src/v2.rs`).