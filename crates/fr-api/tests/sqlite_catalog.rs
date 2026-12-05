//! The catalog block on SQLite: every ported statement of `fr_db::catalog`, `catalog_v2`,
//! `catalog_write`, `store_listings` and `product_edits` runs on the real driver, and its return
//! shapes survive the port.

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::json;

use fr_db::Executor;
use fr_db::catalog;
use fr_db::catalog_v2;
use fr_db::catalog_write::{
    self, CurrencyFields, NewOffering, NewPackage, NewProduct, NewVirtualCurrency, OfferingFields,
    ProductFields,
};
use fr_db::product_edits::{self as edits, CommitLockError, NewProductEdit, NewProductEditLine};
use fr_db::store_listings::{self, NewStoreListing};

/// The suites' fixed clock.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0)
        .single()
        .expect("a valid instant")
}

/// An in-memory database with the generated schema and one project, one app and one user.
///
/// The client is in "D1 mode": an interactive transaction fails at once, so a ported statement left
/// on `client.transaction()` fails this suite instead of passing on a driver that allows one.
async fn database() -> fr_db::Client {
    let client = fr_db::open_sqlite_memory()
        .expect("an in-memory database")
        .with_d1_mode(true);
    fr_db::migrations_sqlite::apply(&client, false)
        .await
        .expect("the SQLite schema");
    client
        .execute(
            "insert into users (id, email) values ($1, $2)",
            &[&"usr_1", &"admin@example.com"],
        )
        .await
        .expect("the user");
    client
        .execute(
            "insert into projects (id, name, owner_user_id) values ($1, $2, $3)",
            &[&"proj_1", &"Catalog", &"usr_1"],
        )
        .await
        .expect("the project");
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&"proj_2", &"Other"],
        )
        .await
        .expect("the other project");
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"app_1",
                &"proj_1",
                &"Scanner iOS",
                &"app_store",
                &"com.example.scanner",
                &"appl_0123456789abcdee",
                &json!({"subscription_key_id": "KEY1"}),
            ],
        )
        .await
        .expect("the app");
    client
}

/// The refusal a lock attempt answered. `QueryError` has no `PartialEq`, so only the two ways a
/// claim can be refused are compared.
fn refused(result: Result<edits::ProductEditRow, CommitLockError>) -> CommitLockError {
    match result {
        Err(error) => error,
        Ok(row) => panic!("expected a refusal, got the claimed row {}", row.id),
    }
}

#[tokio::test]
async fn offerings_packages_products_and_entitlements_run_on_sqlite() {
    let client = database().await;

    // ---- Offerings ------------------------------------------------------------------------
    let offering = catalog_write::insert_offering(
        &client,
        &NewOffering {
            id: "ofrng_1",
            project_id: "proj_1",
            lookup_key: "default",
            display_name: "Default",
            metadata: Some(&json!({ "theme": "dark" })),
            is_current: true,
            created_at: now(),
        },
    )
    .await
    .expect("the offering");
    assert_eq!(offering.id, "ofrng_1");
    assert_eq!(offering.state, "active");
    assert!(offering.is_current);
    assert_eq!(offering.metadata, Some(json!({ "theme": "dark" })));
    assert_eq!(offering.created_at, now());
    assert_eq!(
        catalog_write::offering_count(&client, "proj_1")
            .await
            .expect("the count"),
        1
    );
    assert_eq!(
        catalog_write::offering_id_for_lookup(&client, "proj_1", "default")
            .await
            .expect("the lookup"),
        Some("ofrng_1".to_owned())
    );

    // `metadata: null` clears the column, an absent field leaves it alone.
    let cleared = catalog_write::update_offering(
        &client,
        "proj_1",
        "ofrng_1",
        &OfferingFields {
            display_name: Some("Default offering"),
            is_current: None,
            metadata: Some(None),
        },
    )
    .await
    .expect("the update")
    .expect("the row");
    assert_eq!(cleared.display_name, "Default offering");
    assert_eq!(cleared.metadata, None);
    assert!(cleared.is_current, "is_current was not in the update");

    // The array columns and the project filter of the reads.
    let active = catalog::active_offerings(&client, "proj_1")
        .await
        .expect("the active offerings");
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].lookup_key, "default");
    assert_eq!(
        catalog::offering_keys(&client, "proj_1")
            .await
            .expect("the offering keys")
            .len(),
        1
    );
    assert!(
        catalog_v2::offering(&client, "proj_2", "ofrng_1")
            .await
            .expect("the other project's offering")
            .is_none(),
        "an offering of another project must not be found"
    );

    // ---- Packages -------------------------------------------------------------------------
    let package = catalog_write::insert_package(
        &client,
        &NewPackage {
            id: "pkge_1",
            offering_id: "ofrng_1",
            lookup_key: "$rc_monthly",
            display_name: "Monthly",
            position: 0,
            created_at: now(),
        },
    )
    .await
    .expect("the package");
    assert_eq!(package.offering_id, "ofrng_1");
    assert_eq!(package.position, 0);

    let packages = catalog_write::packages_of_offering(&client, "ofrng_1")
        .await
        .expect("the packages");
    assert_eq!(packages.len(), 1);
    assert_eq!(
        catalog::packages_for(&client, &["ofrng_1".to_owned()])
            .await
            .expect("the offering id array")
            .len(),
        1
    );
    assert_eq!(
        catalog_write::package_in_project(&client, "proj_1", "pkge_1")
            .await
            .expect("the package in the project")
            .map(|row| row.id),
        Some("pkge_1".to_owned())
    );

    let moved = catalog_write::update_package(&client, "pkge_1", Some("Monthly plan"), Some(3))
        .await
        .expect("the package update")
        .expect("the row");
    assert_eq!(moved.display_name, "Monthly plan");
    assert_eq!(moved.position, 3);

    // ---- Products -------------------------------------------------------------------------
    let product = catalog_write::insert_product(
        &client,
        &NewProduct {
            id: "prod_1",
            project_id: "proj_1",
            app_id: "app_1",
            store_identifier: "pro_monthly",
            product_type: "subscription",
            display_name: Some("Pro Monthly"),
            duration: Some("P1M"),
            created_at: now(),
        },
    )
    .await
    .expect("the product");
    assert_eq!(product.product_type, "subscription");
    assert_eq!(product.duration.as_deref(), Some("P1M"));
    assert_eq!(product.state, "active");
    assert_eq!(product.test_store_price_micros, None);

    let updated = catalog_write::update_product(
        &client,
        "proj_1",
        "prod_1",
        &ProductFields {
            display_name: Some("Pro"),
            product_type: None,
            set_duration: Some(Some("P1Y")),
        },
    )
    .await
    .expect("the product update")
    .expect("the row");
    assert_eq!(updated.display_name.as_deref(), Some("Pro"));
    assert_eq!(updated.duration.as_deref(), Some("P1Y"));
    // `subscription: { duration: null }` clears the column.
    let updated = catalog_write::update_product(
        &client,
        "proj_1",
        "prod_1",
        &ProductFields {
            display_name: None,
            product_type: None,
            set_duration: Some(None),
        },
    )
    .await
    .expect("the duration clear")
    .expect("the row");
    assert_eq!(updated.duration, None);

    assert_eq!(
        catalog_v2::products(&client, "proj_1", None)
            .await
            .expect("the products")
            .len(),
        1
    );
    assert_eq!(
        catalog_v2::products(&client, "proj_1", Some("app_1"))
            .await
            .expect("the app filter")
            .len(),
        1
    );
    assert!(
        catalog_v2::products(&client, "proj_1", Some("app_missing"))
            .await
            .expect("the empty app filter")
            .is_empty()
    );
    assert_eq!(
        catalog::products_for_app(&client, "app_1")
            .await
            .expect("the app's products")
            .len(),
        1
    );
    assert_eq!(
        catalog::apps_for_project(&client, "proj_1")
            .await
            .expect("the apps")
            .first()
            .map(|row| row.app_type.clone()),
        Some("app_store".to_owned())
    );
    assert_eq!(
        catalog::project_brand(&client, "proj_1")
            .await
            .expect("the brand"),
        None
    );

    // ---- Entitlements and the attach/detach pair ------------------------------------------
    let entitlement =
        catalog_write::insert_entitlement(&client, "ent_1", "proj_1", "pro", "Pro", now())
            .await
            .expect("the entitlement");
    assert_eq!(entitlement.lookup_key, "pro");
    assert_eq!(
        catalog_write::entitlement_id_for_lookup(&client, "proj_1", "pro")
            .await
            .expect("the lookup"),
        Some("ent_1".to_owned())
    );
    assert_eq!(
        catalog_write::update_entitlement(&client, "proj_1", "ent_1", "Pro access")
            .await
            .expect("the entitlement update")
            .expect("the row")
            .display_name,
        "Pro access"
    );

    // `unnest($2)` / `json_each($2)`: the attach is idempotent.
    catalog_write::attach_entitlement_products(&client, "ent_1", &["prod_1".to_owned()])
        .await
        .expect("the attach");
    catalog_write::attach_entitlement_products(&client, "ent_1", &["prod_1".to_owned()])
        .await
        .expect("the idempotent attach");

    let attached = catalog_v2::entitlement_products(&client, "proj_1", &["ent_1".to_owned()])
        .await
        .expect("the attached products");
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].entitlement_id, "ent_1");
    assert_eq!(attached[0].product.id, "prod_1");

    let mapping = catalog::product_entitlement_rows(&client, "proj_1", None)
        .await
        .expect("the offline mapping");
    assert_eq!(mapping.len(), 1);
    assert_eq!(mapping[0].entitlement_lookup_key, "pro");
    assert_eq!(mapping[0].store_identifier, "pro_monthly");
    assert_eq!(mapping[0].product_type, "subscription");
    assert_eq!(mapping[0].app_type, "app_store");
    assert!(
        catalog::product_entitlement_rows(&client, "proj_1", Some("app_missing"))
            .await
            .expect("the app filter")
            .is_empty()
    );

    // The store import's attach: every product of every entitlement, from two arrays
    // (`unnest($1) cross join unnest($2)` → `json_each` twice).
    catalog_write::insert_product(
        &client,
        &NewProduct {
            id: "prod_2",
            project_id: "proj_1",
            app_id: "app_1",
            store_identifier: "pro_annual",
            product_type: "subscription",
            display_name: Some("Pro Annual"),
            duration: Some("P1Y"),
            created_at: now(),
        },
    )
    .await
    .expect("the second product");
    store_listings::attach_entitlement_products(
        &client,
        &["ent_1".to_owned()],
        &["prod_1".to_owned(), "prod_2".to_owned()],
    )
    .await
    .expect("the cross join attach");
    let attached = catalog_v2::entitlement_products(&client, "proj_1", &["ent_1".to_owned()])
        .await
        .expect("the attached products");
    assert_eq!(
        attached
            .iter()
            .map(|row| row.product.id.as_str())
            .collect::<Vec<_>>(),
        vec!["prod_1", "prod_2"],
        "one row per product, in the products' created order"
    );

    // ---- Package products (`on conflict … do update`) -------------------------------------
    catalog_write::upsert_package_product(&client, "pkge_1", "prod_1", "all")
        .await
        .expect("the attach");
    catalog_write::upsert_package_product(&client, "pkge_1", "prod_1", "google_sdk")
        .await
        .expect("the re-attach");
    let package_products = catalog_v2::package_products(&client, "proj_1", &["pkge_1".to_owned()])
        .await
        .expect("the package's products");
    assert_eq!(package_products.len(), 1);
    assert_eq!(package_products[0].eligibility_criteria, "google_sdk");
    assert_eq!(
        catalog::package_products_for(&client, &["pkge_1".to_owned()], Some("app_1"))
            .await
            .expect("the app's package products")
            .len(),
        1
    );

    // `missing_product_ids`: the ids the project does not know, in the caller's order.
    assert_eq!(
        catalog_write::missing_product_ids(
            &client,
            "proj_1",
            &["prod_1".to_owned(), "prod_missing".to_owned()]
        )
        .await
        .expect("the missing ids"),
        vec!["prod_missing".to_owned()]
    );
    catalog_write::set_products_state(&client, "proj_1", &["prod_1".to_owned()], "archived")
        .await
        .expect("the state update");
    assert_eq!(
        catalog_v2::product(&client, "proj_1", "prod_1")
            .await
            .expect("the product")
            .expect("the row")
            .state,
        "archived"
    );
    catalog_write::set_products_state(&client, "proj_1", &["prod_1".to_owned()], "active")
        .await
        .expect("the state restore");

    catalog_write::delete_package_products(&client, "pkge_1", &["prod_1".to_owned()])
        .await
        .expect("the detach");
    assert!(
        catalog_v2::package_products(&client, "proj_1", &["pkge_1".to_owned()])
            .await
            .expect("the empty package")
            .is_empty()
    );

    catalog_write::detach_entitlement_products(
        &client,
        "ent_1",
        &["prod_1".to_owned(), "prod_2".to_owned()],
    )
    .await
    .expect("the entitlement detach");
    assert!(
        catalog_v2::entitlement_products(&client, "proj_1", &["ent_1".to_owned()])
            .await
            .expect("the empty entitlement")
            .is_empty()
    );

    // ---- Archive and delete ---------------------------------------------------------------
    let archived = catalog_write::set_offering_state(&client, "proj_1", "ofrng_1", "archived")
        .await
        .expect("the archive")
        .expect("the row");
    assert_eq!(archived.state, "archived");
    let archived_entitlement =
        catalog_write::set_entitlement_state(&client, "proj_1", "ent_1", "archived")
            .await
            .expect("the entitlement archive")
            .expect("the row");
    assert_eq!(archived_entitlement.state, "archived");

    catalog_write::delete_package(&client, "pkge_1")
        .await
        .expect("the package delete");
    assert!(
        catalog_write::packages_of_offering(&client, "ofrng_1")
            .await
            .expect("the packages")
            .is_empty()
    );
    catalog_write::delete_entitlement(&client, "proj_1", "ent_1")
        .await
        .expect("the entitlement delete");
    assert!(
        catalog_v2::entitlement(&client, "proj_1", "ent_1")
            .await
            .expect("the entitlement")
            .is_none()
    );
    catalog_write::delete_offering(&client, "proj_1", "ofrng_1")
        .await
        .expect("the offering delete");
    assert_eq!(
        catalog_write::offering_count(&client, "proj_1")
            .await
            .expect("the count"),
        0
    );
    catalog_write::delete_product(&client, "proj_1", "prod_1")
        .await
        .expect("the product delete");
    assert!(
        catalog_v2::product(&client, "proj_1", "prod_1")
            .await
            .expect("the product")
            .is_none()
    );
}

#[tokio::test]
async fn prices_run_on_sqlite() {
    let client = database().await;
    let product = catalog_write::insert_product(
        &client,
        &NewProduct {
            id: "prod_priced",
            project_id: "proj_1",
            app_id: "app_1",
            store_identifier: "pro_monthly",
            product_type: "subscription",
            display_name: Some("Pro Monthly"),
            duration: Some("P1M"),
            created_at: now(),
        },
    )
    .await
    .expect("the product");

    // The first default: no row existed before, one is written.
    let priced =
        catalog_write::set_default_price(&client, &product, Some(("USD".to_owned(), 9_990_000)))
            .await
            .expect("the default price");
    assert_eq!(priced.test_store_price_currency.as_deref(), Some("USD"));
    assert_eq!(priced.test_store_price_micros, Some(9_990_000));
    let list = catalog_write::prices_of(&client, &priced)
        .await
        .expect("the prices");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].currency, "USD");
    assert!(list[0].id.is_some(), "the stored row's id");
    assert_eq!(
        catalog::product_prices_for(&client, &["prod_priced".to_owned()])
            .await
            .expect("the price rows")
            .len(),
        1
    );

    // A new currency: the default stays USD and EUR joins it.
    let priced = catalog_write::add_prices(&client, &priced, &[("EUR".to_owned(), 8_000_000)])
        .await
        .expect("the added price");
    assert_eq!(priced.test_store_price_currency.as_deref(), Some("USD"));
    let list = catalog_write::prices_of(&client, &priced)
        .await
        .expect("the prices");
    assert_eq!(
        list.iter()
            .map(|row| (row.currency.as_str(), row.amount_micros))
            .collect::<Vec<_>>(),
        vec![("USD", 9_990_000), ("EUR", 8_000_000)]
    );

    // `updatePrice`: the amount of an existing currency, then of the default.
    let updated = catalog_write::update_price(&client, &priced, "eur", 8_500_000)
        .await
        .expect("the price update")
        .expect("the row");
    assert_eq!(updated.currency, "EUR");
    assert_eq!(updated.amount_micros, 8_500_000);
    assert!(updated.id.is_some());
    let default = catalog_write::update_price(&client, &priced, "USD", 10_490_000)
        .await
        .expect("the default update")
        .expect("the row");
    assert_eq!(default.currency, "USD");
    let priced = catalog_v2::product(&client, "proj_1", "prod_priced")
        .await
        .expect("the product")
        .expect("the row");
    assert_eq!(priced.test_store_price_micros, Some(10_490_000));
    assert!(
        catalog_write::update_price(&client, &priced, "JPY", 1)
            .await
            .expect("the unknown currency")
            .is_none()
    );

    // Changing the default keeps the old currency's row (it becomes a normal price).
    let repriced =
        catalog_write::set_default_price(&client, &priced, Some(("EUR".to_owned(), 9_000_000)))
            .await
            .expect("the new default");
    assert_eq!(repriced.test_store_price_currency.as_deref(), Some("EUR"));
    let list = catalog_write::prices_of(&client, &repriced)
        .await
        .expect("the prices");
    assert_eq!(
        list.iter()
            .map(|row| row.currency.as_str())
            .collect::<Vec<_>>(),
        vec!["EUR", "USD"],
        "the default first, then the rest alphabetically"
    );

    // Removing the default makes USD (still there) the default.
    let gone = catalog_write::remove_price(&client, &repriced, "EUR")
        .await
        .expect("the removal")
        .expect("the row");
    assert_eq!(gone.currency, "EUR");
    assert!(gone.id.is_some());
    let after = catalog_v2::product(&client, "proj_1", "prod_priced")
        .await
        .expect("the product")
        .expect("the row");
    assert_eq!(after.test_store_price_currency.as_deref(), Some("USD"));
    assert_eq!(after.test_store_price_micros, Some(10_490_000));
    assert!(
        catalog_write::remove_price(&client, &after, "eur")
            .await
            .expect("the second removal")
            .is_none()
    );

    // Removing the last price leaves the product without one.
    catalog_write::remove_price(&client, &after, "USD")
        .await
        .expect("the last removal")
        .expect("the row");
    let empty = catalog_v2::product(&client, "proj_1", "prod_priced")
        .await
        .expect("the product")
        .expect("the row");
    assert_eq!(empty.test_store_price_currency, None);
    assert_eq!(empty.test_store_price_micros, None);
    assert!(
        catalog_write::prices_of(&client, &empty)
            .await
            .expect("the prices")
            .is_empty()
    );

    // A null default clears the rows too.
    catalog_write::set_default_price(&client, &empty, Some(("USD".to_owned(), 1_000_000)))
        .await
        .expect("the price");
    let cleared = catalog_write::set_default_price(&client, &empty, None)
        .await
        .expect("the clear");
    assert_eq!(cleared.test_store_price_currency, None);
    assert!(
        catalog_write::prices_of(&client, &cleared)
            .await
            .expect("the prices")
            .is_empty()
    );
}

#[tokio::test]
async fn virtual_currencies_run_on_sqlite() {
    let client = database().await;
    let grants = json!([{ "product_id": "prod_1", "amount": 100 }]);
    let currency = catalog_write::insert_virtual_currency(
        &client,
        &NewVirtualCurrency {
            project_id: "proj_1",
            code: "gems",
            name: "Gems",
            description: None,
            product_grants: &grants,
            created_at: now(),
        },
    )
    .await
    .expect("the currency");
    assert_eq!(currency.code, "gems");
    assert_eq!(currency.state, "active");
    assert_eq!(currency.product_grants, grants);

    let updated = catalog_write::update_virtual_currency(
        &client,
        "proj_1",
        "gems",
        &CurrencyFields {
            name: Some("Gems!"),
            description: Some(Some("Shiny")),
            product_grants: None,
        },
    )
    .await
    .expect("the update")
    .expect("the row");
    assert_eq!(updated.name, "Gems!");
    assert_eq!(updated.description.as_deref(), Some("Shiny"));
    assert_eq!(updated.product_grants, grants);
    let cleared = catalog_write::update_virtual_currency(
        &client,
        "proj_1",
        "gems",
        &CurrencyFields {
            name: None,
            description: Some(None),
            product_grants: None,
        },
    )
    .await
    .expect("the description clear")
    .expect("the row");
    assert_eq!(cleared.description, None);

    assert_eq!(
        catalog_write::virtual_currencies(&client, "proj_1")
            .await
            .expect("the currencies")
            .len(),
        1
    );
    assert_eq!(
        catalog_write::virtual_currency(&client, "proj_1", "gems")
            .await
            .expect("the currency")
            .map(|row| row.name),
        Some("Gems!".to_owned())
    );
    assert_eq!(
        catalog_write::set_virtual_currency_state(&client, "proj_1", "gems", "archived")
            .await
            .expect("the archive")
            .expect("the row")
            .state,
        "archived"
    );
    catalog_write::delete_virtual_currency(&client, "proj_1", "gems")
        .await
        .expect("the delete");
    assert!(
        catalog_write::virtual_currency(&client, "proj_1", "gems")
            .await
            .expect("the currency")
            .is_none()
    );
}

#[tokio::test]
async fn store_listing_replacement_runs_on_sqlite() {
    let client = database().await;
    let prices = json!([{ "currency": "USD", "amount_micros": 9_990_000 }]);
    let monthly = NewStoreListing {
        store_identifier: "pro_monthly",
        listing_type: "subscription",
        display_name: Some("Pro Monthly"),
        duration: Some("P1M"),
        store_state: Some("APPROVED"),
        group_id: Some("grp_1"),
        group_name: Some("Pro"),
        store_ref: Some("asc_sub_1"),
        base_territory: Some("USA"),
        base_currency: Some("USD"),
        base_price_micros: Some(9_990_000),
        prices: &prices,
        editable: true,
        note: None,
    };
    let lifetime = NewStoreListing {
        store_identifier: "lifetime",
        listing_type: "one_time",
        display_name: Some("Lifetime"),
        duration: None,
        store_state: None,
        group_id: None,
        group_name: None,
        store_ref: None,
        base_territory: Some("USA"),
        base_currency: Some("USD"),
        base_price_micros: Some(49_990_000),
        prices: &prices,
        editable: false,
        note: Some("Reviewed"),
    };

    let written = store_listings::replace_listings(
        &client,
        "app_1",
        "proj_1",
        &[monthly.clone(), lifetime],
        now(),
    )
    .await
    .expect("the listings");
    assert_eq!(written, 2);

    let listings = catalog_v2::store_listings(&client, "proj_1", &["app_1".to_owned()])
        .await
        .expect("the cached listings");
    assert_eq!(listings.len(), 2);
    assert_eq!(listings[0].store_identifier, "lifetime");
    assert_eq!(listings[0].price_count, 1);
    assert!(!listings[0].editable);
    assert_eq!(listings[1].store_identifier, "pro_monthly");
    assert_eq!(listings[1].duration.as_deref(), Some("P1M"));
    assert!(listings[1].editable);
    assert_eq!(listings[1].refreshed_at, now());

    let cached = edits::cached_listings(&client, "proj_1", Some("app_1"))
        .await
        .expect("the cached listings");
    assert_eq!(cached.len(), 2);
    assert_eq!(cached[1].prices, prices);
    assert_eq!(cached[1].listing_type, "subscription");
    assert_eq!(cached[1].refreshed_at, now());

    // A replacement drops the rows it does not mention, and a duplicate identifier is ignored.
    let written = store_listings::replace_listings(
        &client,
        "app_1",
        "proj_1",
        &[monthly.clone(), monthly],
        now(),
    )
    .await
    .expect("the second listing read");
    assert_eq!(written, 1, "one row written, the duplicate conflicts");
    assert_eq!(
        edits::cached_listings(&client, "proj_1", None)
            .await
            .expect("the cached listings")
            .len(),
        1
    );
    let syncs = edits::cached_syncs(&client, "proj_1", None)
        .await
        .expect("the sync rows");
    assert_eq!(syncs.len(), 1);
    assert_eq!(syncs[0].status, "ok");
    assert_eq!(syncs[0].item_count, 2);
    assert_eq!(syncs[0].refreshed_at, now());

    // A failed read keeps the old rows and the previous count, and records the message.
    store_listings::record_sync_failure(&client, "app_1", "proj_1", "invalid key", now())
        .await
        .expect("the failure");
    let syncs = edits::cached_syncs(&client, "proj_1", Some("app_1"))
        .await
        .expect("the sync rows");
    assert_eq!(syncs[0].status, "failing");
    assert_eq!(syncs[0].error.as_deref(), Some("invalid key"));
    assert_eq!(syncs[0].item_count, 2);
    assert_eq!(
        edits::cached_listings(&client, "proj_1", None)
            .await
            .expect("the cached listings")
            .len(),
        1
    );
}

#[tokio::test]
async fn product_edit_rows_run_on_sqlite() {
    let client = database().await;
    let errors = json!([]);
    let warnings = json!([{ "line": 2, "message": "ignored" }]);
    let summary = json!({ "changes": 2 });
    let options = json!({ "dry_run": true });
    let product = json!({ "store_identifier": "pro_monthly" });
    let lines = vec![
        NewProductEditLine {
            idx: 0,
            kind: "price",
            line: Some(2),
            store_identifier: "pro_monthly",
            territory: "USA",
            currency: "USD",
            old_micros: Some(9_990_000),
            new_micros: 10_990_000,
            product: Some(&product),
        },
        NewProductEditLine {
            idx: 1,
            kind: "price",
            line: None,
            store_identifier: "lifetime",
            territory: "USA",
            currency: "USD",
            old_micros: None,
            new_micros: 49_990_000,
            product: None,
        },
    ];
    edits::insert_product_edit(
        &client,
        &NewProductEdit {
            id: "edit_1",
            project_id: "proj_1",
            app_id: "app_1",
            store: "app_store",
            status: "ready",
            file_name: "prices.csv",
            csv: "store_identifier,currency,amount\npro_monthly,USD,10.99\n",
            errors: &errors,
            warnings: &warnings,
            summary: &summary,
            options: &options,
            created_by: Some("usr_1"),
            now: now(),
        },
        &lines,
    )
    .await
    .expect("the edit and its rows");

    let edit = edits::product_edit(&client, "proj_1", "edit_1")
        .await
        .expect("the edit")
        .expect("the row");
    assert_eq!(edit.status, "ready");
    assert_eq!(edit.store, "app_store");
    assert_eq!(
        edit.csv,
        "store_identifier,currency,amount\npro_monthly,USD,10.99\n"
    );
    assert_eq!(edit.errors, errors);
    assert_eq!(edit.warnings, warnings);
    assert_eq!(edit.summary, summary);
    assert_eq!(edit.options, options);
    assert_eq!(edit.created, json!({}));
    assert_eq!(edit.created_by.as_deref(), Some("usr_1"));
    assert_eq!(edit.locked_until, None);
    assert_eq!(edit.created_at, now());
    assert_eq!(edit.updated_at, now());
    assert!(
        edits::product_edit(&client, "proj_2", "edit_1")
            .await
            .expect("the other project's edit")
            .is_none()
    );

    let rows = edits::product_edit_rows(&client, "edit_1")
        .await
        .expect("the rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].idx, 0);
    assert_eq!(rows[0].kind, "price");
    assert_eq!(rows[0].line, Some(2));
    assert_eq!(rows[0].territory, "USA");
    assert_eq!(rows[0].old_micros, Some(9_990_000));
    assert_eq!(rows[0].new_micros, 10_990_000);
    assert_eq!(rows[0].product, Some(product.clone()));
    assert_eq!(rows[0].status, "pending");
    assert_eq!(rows[0].attempts, 0);
    assert_eq!(rows[1].line, None);
    assert_eq!(rows[1].product, None);

    assert_eq!(
        edits::product_edits(&client, "proj_1", Some("app_1"))
            .await
            .expect("the edit list")
            .len(),
        1
    );
    assert_eq!(
        edits::product_edit_status_counts(&client, &["edit_1".to_owned()])
            .await
            .expect("the status counts"),
        vec![("edit_1".to_owned(), "pending".to_owned(), 2)]
    );
    assert_eq!(
        edits::user_emails(&client, &["usr_1".to_owned()])
            .await
            .expect("the emails"),
        vec![("usr_1".to_owned(), "admin@example.com".to_owned())]
    );

    // The commit lock: one guarded update, then the two refusals.
    let lock_until = now() + Duration::seconds(120);
    let locked = edits::lock_product_edit_commit(&client, "edit_1", "app_1", lock_until, now())
        .await
        .expect("the lock")
        .expect("the claimed row");
    assert_eq!(locked.status, "committing");
    assert_eq!(locked.locked_until, Some(lock_until));
    assert_eq!(
        refused(
            edits::lock_product_edit_commit(&client, "edit_1", "app_1", lock_until, now())
                .await
                .expect("the second lock")
        ),
        CommitLockError::EditLocked
    );

    edits::insert_product_edit(
        &client,
        &NewProductEdit {
            id: "edit_2",
            project_id: "proj_1",
            app_id: "app_1",
            store: "app_store",
            status: "ready",
            file_name: "second.csv",
            csv: "",
            errors: &errors,
            warnings: &errors,
            summary: &summary,
            options: &options,
            created_by: None,
            now: now(),
        },
        &[],
    )
    .await
    .expect("the second edit");
    assert_eq!(
        refused(
            edits::lock_product_edit_commit(&client, "edit_2", "app_1", lock_until, now())
                .await
                .expect("the blocked lock")
        ),
        CommitLockError::AppLocked
    );

    // One row's outcome, the retry reset and the end of the run.
    edits::set_product_edit_line_outcome(&client, "edit_1", 0, "ok", None, 1, now())
        .await
        .expect("the outcome");
    edits::set_product_edit_line_outcome(&client, "edit_1", 1, "failed", Some("boom"), 1, now())
        .await
        .expect("the failure");
    let rows = edits::product_edit_rows(&client, "edit_1")
        .await
        .expect("the rows");
    assert_eq!(rows[0].status, "ok");
    assert_eq!(rows[0].error, None);
    assert_eq!(rows[0].attempts, 1);
    assert_eq!(rows[1].status, "failed");
    assert_eq!(rows[1].error.as_deref(), Some("boom"));
    assert_eq!(
        edits::reset_failed_rows(&client, "edit_1", now())
            .await
            .expect("the reset"),
        1
    );
    let rows = edits::product_edit_rows(&client, "edit_1")
        .await
        .expect("the rows");
    assert_eq!(rows[1].status, "pending");
    assert_eq!(rows[1].error, None);

    edits::release_product_edit_commit(&client, "edit_1", "ready", now())
        .await
        .expect("the release");
    let released = edits::product_edit(&client, "proj_1", "edit_1")
        .await
        .expect("the edit")
        .expect("the row");
    assert_eq!(released.status, "ready");
    assert_eq!(released.locked_until, None);

    // The options only change while the edit is ready and unlocked.
    let updated =
        edits::update_product_edit_options(&client, "edit_1", &json!({ "dry_run": false }), now())
            .await
            .expect("the options")
            .expect("the row");
    assert_eq!(updated.options, json!({ "dry_run": false }));

    let created = json!({ "pro_monthly": "store_product_1" });
    let committed = now() + Duration::seconds(5);
    edits::finish_product_edit_commit(
        &client,
        "edit_1",
        "committed",
        &created,
        Some(committed),
        committed,
    )
    .await
    .expect("the finish");
    let finished = edits::product_edit(&client, "proj_1", "edit_1")
        .await
        .expect("the edit")
        .expect("the row");
    assert_eq!(finished.status, "committed");
    assert_eq!(finished.created, created);
    assert_eq!(finished.committed_at, Some(committed));
    assert_eq!(finished.locked_until, None);
    assert!(
        edits::update_product_edit_options(&client, "edit_1", &json!({}), now())
            .await
            .expect("the options of a committed edit")
            .is_none(),
        "a committed edit's options cannot change"
    );

    // Only an uncommitted, unlocked file can be deleted.
    assert!(
        !edits::delete_product_edit(&client, "edit_1", now())
            .await
            .expect("the commit delete"),
        "a committed edit is kept"
    );
    assert!(
        edits::delete_product_edit(&client, "edit_2", now())
            .await
            .expect("the delete"),
    );
    assert!(
        edits::product_edit(&client, "proj_1", "edit_2")
            .await
            .expect("the edit")
            .is_none()
    );
}
