//! The catalog side of `fullrevenue-cli import`, ported from `packages/importer/src/catalog.ts`.
//!
//! The TypeScript function calls RevenueCat and the target as it goes, because each created object
//! returns the id the next call needs. Here the two sides are snapshots in and a plan out: the
//! same matching rules (apps by store and bundle id, products by app and store identifier,
//! entitlements and offerings by lookup key), the same counts, and a list of [`CatalogAction`]s
//! an HTTP client can execute in order. Nothing is written and no id is invented: a created object
//! has no target id until its action runs.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::revenuecat::{
    FrEntitlement, FrOffering, RcApp, RcEntitlement, RcOffering, RcPackage, RcProduct, RcPublicKey,
};
use crate::state::{CatalogMap, MappedApp, MappedKey, MappedProduct, Problem, ProblemKind};

/// App types the importer can bring over. Others are skipped with a problem.
pub const SUPPORTED_APPS: &[&str] = &[
    "app_store",
    "mac_app_store",
    "play_store",
    "amazon",
    "stripe",
    "rc_billing",
    "roku",
    "paddle",
    "test_store",
];

/// The field of an app's store block that holds its bundle id or package name.
pub fn identifier_field(app_type: &str) -> Option<&'static str> {
    match app_type {
        "app_store" | "mac_app_store" => Some("bundle_id"),
        "play_store" | "amazon" => Some("package_name"),
        _ => None,
    }
}

/// An app's bundle id or package name, as `appIdentifier` reads it.
pub fn app_identifier(app: &RcApp) -> Option<&str> {
    match app.app_type.as_str() {
        "app_store" | "mac_app_store" => app.app_store.as_ref()?.bundle_id.as_deref(),
        "play_store" => app.play_store.as_ref()?.package_name.as_deref(),
        "amazon" => app.amazon.as_ref()?.package_name.as_deref(),
        _ => None,
    }
}

/// What to re-enter in the target for each store: store secrets cannot be read back from
/// RevenueCat.
pub fn credentials_needed(app_type: &str) -> Option<&'static str> {
    match app_type {
        "app_store" | "mac_app_store" => Some(
            "the App Store In-App Purchase key (.p8 file, key ID, issuer ID); add the app-specific shared secret too if older app versions send StoreKit 1 receipts",
        ),
        "play_store" => Some(
            "the Google Play service account JSON (with View financial data, so purchase tokens can be looked up)",
        ),
        "amazon" => Some("the Amazon Appstore shared key"),
        "stripe" => Some("the Stripe secret key"),
        "paddle" => Some("the Paddle API key"),
        "roku" => Some("the Roku Pay API key"),
        _ => None,
    }
}

/// Whether the app's store credentials are set, from the flags RevenueCat and FullRevenue both
/// return on apps.
pub fn credentials_configured(app: &RcApp) -> bool {
    match app.app_type.as_str() {
        "app_store" => app
            .app_store
            .as_ref()
            .and_then(|b| b.subscription_key_configured)
            .unwrap_or(false),
        "play_store" => app
            .play_store
            .as_ref()
            .and_then(|b| b.play_service_account_credentials_configured)
            .unwrap_or(false),
        _ => false,
    }
}

/// `created`, `matched` and `updated` for one kind of object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCounts {
    pub created: u64,
    pub matched: u64,
    pub updated: u64,
}

/// The catalog's report, as `formatReport` prints it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogReport {
    pub apps: CatalogCounts,
    pub public_keys: CatalogCounts,
    pub products: CatalogCounts,
    pub entitlements: CatalogCounts,
    pub offerings: CatalogCounts,
    pub packages: CatalogCounts,
}

/// A product attached to a package, for the target's attach call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageAttachment {
    /// The target product's id (a product created by this plan has none yet, so it is not attached).
    pub product_id: String,
    pub eligibility_criteria: String,
}

/// What the importer would do to the target's catalog, in order. Ids of objects created earlier
/// are resolved by the executor through [`CatalogPlan::map`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CatalogAction {
    CreateApp {
        rc_app_id: String,
        body: Value,
    },
    SetPublicKey {
        rc_app_id: String,
        key: RcPublicKey,
    },
    CreateProduct {
        rc_product_id: String,
        rc_app_id: String,
        body: Value,
    },
    ArchiveProduct {
        rc_product_id: String,
    },
    CreateEntitlement {
        lookup_key: String,
        display_name: String,
    },
    AttachEntitlementProducts {
        entitlement_lookup_key: String,
        /// The target products' ids to attach.
        product_ids: Vec<String>,
    },
    ArchiveEntitlement {
        lookup_key: String,
    },
    CreateOffering {
        rc_offering_id: String,
        body: Value,
    },
    UpdateOffering {
        lookup_key: String,
        body: Value,
    },
    CreatePackage {
        offering_lookup_key: String,
        rc_package_id: String,
        body: Value,
    },
    UpdatePackage {
        offering_lookup_key: String,
        package_lookup_key: String,
        body: Value,
    },
    AttachPackageProducts {
        offering_lookup_key: String,
        package_lookup_key: String,
        products: Vec<PackageAttachment>,
    },
    ArchiveOffering {
        lookup_key: String,
    },
    SetCurrentOffering {
        lookup_key: String,
    },
}

/// What the importer reads from RevenueCat, fetched before planning.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogSnapshot {
    pub apps: Vec<RcApp>,
    pub products: Vec<RcProduct>,
    pub entitlements: Vec<RcEntitlement>,
    /// RevenueCat entitlement id → its products (`GET /entitlements/{id}/products`).
    pub entitlement_products: BTreeMap<String, Vec<RcProduct>>,
    pub offerings: Vec<RcOffering>,
    /// RevenueCat offering id → its packages (`GET /offerings/{id}/packages`).
    pub packages: BTreeMap<String, Vec<RcPackage>>,
    /// RevenueCat app id → its public SDK keys.
    pub public_keys: BTreeMap<String, Vec<RcPublicKey>>,
}

impl CatalogSnapshot {
    /// The entitlement's products: the separate list when the snapshot has one, else the ids the
    /// entitlement itself names.
    fn entitlement_products(&self, entitlement: &RcEntitlement) -> Vec<RcProduct> {
        if let Some(products) = self.entitlement_products.get(&entitlement.id) {
            return products.clone();
        }
        let by_id: BTreeMap<&str, &RcProduct> =
            self.products.iter().map(|p| (p.id.as_str(), p)).collect();
        entitlement
            .product_ids
            .iter()
            .filter_map(|id| by_id.get(id.as_str()).copied().cloned())
            .collect()
    }
}

/// What the target already has.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TargetCatalog {
    pub apps: Vec<RcApp>,
    pub products: Vec<RcProduct>,
    pub entitlements: Vec<FrEntitlement>,
    pub offerings: Vec<FrOffering>,
}

/// Options of the import command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogOptions {
    /// Read everything and write nothing.
    pub dry_run: bool,
    /// Keep RevenueCat's public SDK keys, so app builds already shipped keep working.
    pub public_keys: bool,
}

impl Default for CatalogOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            public_keys: true,
        }
    }
}

/// The catalog plan: the id map, the counts, the problems, and the actions an executor runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogPlan {
    pub map: CatalogMap,
    pub report: CatalogReport,
    pub problems: Vec<Problem>,
    pub actions: Vec<CatalogAction>,
}

/// Plans the catalog: matches what exists by natural keys, and lists what to create or update.
/// Re-running on the same snapshots produces no create after the target has them.
pub fn plan_catalog(
    rc: &CatalogSnapshot,
    target: &TargetCatalog,
    options: CatalogOptions,
) -> CatalogPlan {
    let mut plan = CatalogPlan::default();
    let mut ours = target.apps.clone();

    // Apps: matched by store and bundle id / package name; apps without one by store type (and name when several).
    for app in &rc.apps {
        let identifier = app_identifier(app).map(str::to_string);
        plan.map.apps.insert(
            app.id.clone(),
            MappedApp {
                id: None,
                app_type: app.app_type.clone(),
                name: app.name.clone(),
                identifier: identifier.clone(),
            },
        );
        if !SUPPORTED_APPS.contains(&app.app_type.as_str()) {
            note(
                &mut plan.problems,
                ProblemKind::Skipped,
                format!(
                    "App \"{}\" ({}) is a store FullRevenue does not support yet; its products and purchases are skipped.",
                    app.name, app.app_type
                ),
            );
            continue;
        }
        let same_type: Vec<&RcApp> = ours.iter().filter(|x| x.app_type == app.app_type).collect();
        let hit: Option<RcApp> = match &identifier {
            Some(wanted) => same_type
                .iter()
                .find(|x| app_identifier(x) == Some(wanted.as_str()))
                .map(|x| (*x).clone()),
            None => same_type
                .iter()
                .find(|x| x.name == app.name)
                .map(|x| (*x).clone())
                .or_else(|| {
                    if same_type.len() == 1 {
                        same_type.first().map(|x| (*x).clone())
                    } else {
                        None
                    }
                }),
        };
        let created = hit.is_none();
        if hit.is_some() {
            plan.report.apps.matched += 1;
        } else {
            let body = app_body(app, identifier.as_deref());
            plan.actions.push(CatalogAction::CreateApp {
                rc_app_id: app.id.clone(),
                body,
            });
            plan.report.apps.created += 1;
            // A later app with the same store and identifier matches this one, as `ours.push(hit)` does.
            ours.push(app.clone());
        }
        let target_id = hit
            .as_ref()
            .map(|h| h.id.clone())
            .filter(|id| !id.is_empty());
        if let Some(mapped) = plan.map.apps.get_mut(&app.id) {
            mapped.id = target_id;
        }
        let need = credentials_needed(&app.app_type);
        let target_has_credentials = hit.as_ref().is_some_and(credentials_configured);
        if let Some(need) = need
            && !target_has_credentials
        {
            let revenuecat_has = if credentials_configured(app) {
                " RevenueCat has them, but store secrets cannot be exported."
            } else {
                ""
            };
            note(
                &mut plan.problems,
                ProblemKind::Credentials,
                format!(
                    "{} ({}{}): enter {need}.{revenuecat_has}",
                    app.name,
                    app.app_type,
                    identifier
                        .as_ref()
                        .map(|i| format!(", {i}"))
                        .unwrap_or_default()
                ),
            );
        }
        if app.app_type == "rc_billing" {
            note(
                &mut plan.problems,
                ProblemKind::Note,
                format!(
                    "{} uses RevenueCat Billing: current access is imported, but those subscriptions keep renewing through RevenueCat.",
                    app.name
                ),
            );
        }

        // The SDK key shipped in existing app binaries keeps working when FullRevenue uses the same string.
        if options.public_keys {
            let keys = rc.public_keys.get(&app.id).cloned().unwrap_or_default();
            let chosen = keys
                .iter()
                .find(|k| k.environment == "production")
                .or_else(|| keys.first())
                .cloned();
            if let Some(key) = chosen {
                plan.actions.push(CatalogAction::SetPublicKey {
                    rc_app_id: app.id.clone(),
                    key: key.clone(),
                });
                plan.report.public_keys.updated += 1;
                if keys.iter().any(|k| k.environment != key.environment) {
                    note(
                        &mut plan.problems,
                        ProblemKind::Note,
                        format!(
                            "{}: only the {} SDK key is kept; FullRevenue has one key per app.",
                            app.name, key.environment
                        ),
                    );
                }
            } else if options.dry_run && created {
                plan.report.public_keys.updated += 1;
            }
        }
    }

    // Products: matched by app and store identifier.
    let mut our_products = target.products.clone();
    for product in &rc.products {
        let app = plan.map.apps.get(&product.app_id).cloned();
        plan.map.products.insert(
            product.id.clone(),
            MappedProduct {
                id: None,
                store_identifier: product.store_identifier.clone(),
                app_id: app.as_ref().and_then(|a| a.id.clone()),
                rc_app_id: product.app_id.clone(),
                product_type: product.product_type.clone(),
            },
        );
        let Some(app) = app else { continue };
        if !SUPPORTED_APPS.contains(&app.app_type.as_str()) {
            continue;
        }
        let mut hit = app
            .id
            .as_ref()
            .and_then(|app_id| {
                our_products
                    .iter()
                    .find(|x| x.app_id == *app_id && x.store_identifier == product.store_identifier)
            })
            .cloned();
        if hit.is_some() {
            plan.report.products.matched += 1;
        } else {
            let mut body = json!({
                "store_identifier": product.store_identifier,
                "type": product.product_type,
                "display_name": product.display_name,
            });
            if product.product_type == "subscription"
                && let Some(duration) = product
                    .subscription
                    .as_ref()
                    .and_then(|s| s.duration.clone())
            {
                body["subscription"] = json!({ "duration": duration });
            }
            plan.actions.push(CatalogAction::CreateProduct {
                rc_product_id: product.id.clone(),
                rc_app_id: product.app_id.clone(),
                body,
            });
            plan.report.products.created += 1;
            if app.id.is_some() {
                our_products.push(RcProduct {
                    app_id: app.id.clone().unwrap_or_default(),
                    ..product.clone()
                });
            }
        }
        let target_id = hit
            .as_ref()
            .map(|h| h.id.clone())
            .filter(|id| !id.is_empty());
        if let Some(mapped) = plan.map.products.get_mut(&product.id) {
            mapped.id = target_id.clone();
        }
        if let Some(found) = hit.as_mut() {
            found.id = target_id.unwrap_or_default();
            if product.state.as_deref() == Some("inactive")
                && found.state.as_deref() != Some("inactive")
            {
                plan.actions.push(CatalogAction::ArchiveProduct {
                    rc_product_id: product.id.clone(),
                });
                plan.report.products.updated += 1;
            }
        }
    }

    // Entitlements: matched by lookup key; product attachments added (never removed).
    let our_entitlements = target.entitlements.clone();
    for entitlement in &rc.entitlements {
        let mut hit = our_entitlements
            .iter()
            .find(|x| x.lookup_key == entitlement.lookup_key)
            .cloned();
        if hit.is_some() {
            plan.report.entitlements.matched += 1;
        } else {
            plan.actions.push(CatalogAction::CreateEntitlement {
                lookup_key: entitlement.lookup_key.clone(),
                display_name: entitlement.display_name.clone(),
            });
            plan.report.entitlements.created += 1;
        }
        plan.map.entitlements.insert(
            entitlement.id.clone(),
            MappedKey {
                id: hit
                    .as_ref()
                    .map(|h| h.id.clone())
                    .filter(|id| !id.is_empty()),
                lookup_key: entitlement.lookup_key.clone(),
            },
        );
        let want: Vec<String> = rc
            .entitlement_products(entitlement)
            .iter()
            .filter_map(|p| plan.map.products.get(&p.id).and_then(|m| m.id.clone()))
            .collect();
        let have: Vec<String> = hit
            .as_ref()
            .map(|h| h.products.items.iter().map(|p| p.id.clone()).collect())
            .unwrap_or_default();
        let mut missing: Vec<String> = Vec::new();
        for id in want {
            if !have.contains(&id) && !missing.contains(&id) {
                missing.push(id);
            }
        }
        for chunk in missing.chunks(50) {
            plan.actions.push(CatalogAction::AttachEntitlementProducts {
                entitlement_lookup_key: entitlement.lookup_key.clone(),
                product_ids: chunk.to_vec(),
            });
        }
        if !missing.is_empty() {
            plan.report.entitlements.updated += 1;
        }
        if let Some(found) = hit.as_mut()
            && entitlement.state.as_deref() == Some("inactive")
            && found.state.as_deref() != Some("inactive")
        {
            plan.actions.push(CatalogAction::ArchiveEntitlement {
                lookup_key: entitlement.lookup_key.clone(),
            });
        }
    }

    // Offerings and packages: matched by lookup key; metadata, positions and product attachments follow RevenueCat.
    let our_offerings = target.offerings.clone();
    for offering in &rc.offerings {
        let mut hit = our_offerings
            .iter()
            .find(|x| x.lookup_key == offering.lookup_key)
            .cloned();
        if let Some(found) = &hit {
            plan.report.offerings.matched += 1;
            let changed =
                found.display_name != offering.display_name || found.metadata != offering.metadata;
            if changed {
                plan.actions.push(CatalogAction::UpdateOffering {
                    lookup_key: offering.lookup_key.clone(),
                    body: json!({ "display_name": offering.display_name, "metadata": offering.metadata }),
                });
                plan.report.offerings.updated += 1;
            }
        } else {
            plan.actions.push(CatalogAction::CreateOffering {
                rc_offering_id: offering.id.clone(),
                body: json!({ "lookup_key": offering.lookup_key, "display_name": offering.display_name, "metadata": offering.metadata }),
            });
            plan.report.offerings.created += 1;
        }
        plan.map.offerings.insert(
            offering.id.clone(),
            MappedKey {
                id: hit
                    .as_ref()
                    .map(|h| h.id.clone())
                    .filter(|id| !id.is_empty()),
                lookup_key: offering.lookup_key.clone(),
            },
        );
        let packages = rc
            .packages
            .get(&offering.id)
            .cloned()
            .unwrap_or_else(|| offering.packages.clone());
        for (index, package) in packages.iter().enumerate() {
            let position = package.position.unwrap_or(index as i32);
            let existing = hit
                .as_ref()
                .and_then(|h| {
                    h.packages
                        .items
                        .iter()
                        .find(|p| p.lookup_key == package.lookup_key)
                })
                .cloned();
            let mut found = existing;
            if let Some(found) = &mut found {
                plan.report.packages.matched += 1;
                if found.display_name != package.display_name || found.position != Some(position) {
                    plan.actions.push(CatalogAction::UpdatePackage {
                        offering_lookup_key: offering.lookup_key.clone(),
                        package_lookup_key: package.lookup_key.clone(),
                        body: json!({ "display_name": package.display_name, "position": position }),
                    });
                    plan.report.packages.updated += 1;
                }
            } else {
                plan.actions.push(CatalogAction::CreatePackage {
                    offering_lookup_key: offering.lookup_key.clone(),
                    rc_package_id: package.id.clone(),
                    body: json!({ "lookup_key": package.lookup_key, "display_name": package.display_name, "position": position }),
                });
                plan.report.packages.created += 1;
            }
            plan.map.packages.insert(
                package.id.clone(),
                MappedKey {
                    id: found
                        .as_ref()
                        .map(|p| p.id.clone())
                        .filter(|id| !id.is_empty()),
                    lookup_key: package.lookup_key.clone(),
                },
            );
            let rc_products = package
                .products
                .as_ref()
                .map(|l| l.items.clone())
                .unwrap_or_default();
            let have: BTreeMap<String, String> = found
                .as_ref()
                .map(|p| {
                    p.products
                        .as_ref()
                        .map(|l| {
                            l.items
                                .iter()
                                .map(|x| (x.product.id.clone(), x.eligibility_criteria.clone()))
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let attach: Vec<PackageAttachment> = rc_products
                .iter()
                .filter_map(|x| {
                    let id = plan
                        .map
                        .products
                        .get(&x.product.id)
                        .and_then(|p| p.id.clone())?;
                    (have.get(&id) != Some(&x.eligibility_criteria)).then(|| PackageAttachment {
                        product_id: id,
                        eligibility_criteria: x.eligibility_criteria.clone(),
                    })
                })
                .collect();
            if !attach.is_empty() && found.is_some() {
                plan.actions.push(CatalogAction::AttachPackageProducts {
                    offering_lookup_key: offering.lookup_key.clone(),
                    package_lookup_key: package.lookup_key.clone(),
                    products: attach,
                });
            }
        }
        if let Some(found) = hit.as_mut()
            && offering.state.as_deref() == Some("inactive")
            && !offering.is_current
            && found.state.as_deref() != Some("inactive")
        {
            plan.actions.push(CatalogAction::ArchiveOffering {
                lookup_key: offering.lookup_key.clone(),
            });
        }
    }
    if let Some(current) = rc.offerings.iter().find(|o| o.is_current)
        && let Some(current_id) = plan
            .map
            .offerings
            .get(&current.id)
            .and_then(|o| o.id.clone())
        && !our_offerings
            .iter()
            .any(|o| o.id == current_id && o.is_current)
    {
        plan.actions.push(CatalogAction::SetCurrentOffering {
            lookup_key: current.lookup_key.clone(),
        });
        plan.report.offerings.updated += 1;
    }
    plan
}

/// The body of `POST /apps` for one RevenueCat app: name, type, and the store block with its
/// bundle id or package name. Roku's channel and Paddle's sandbox flag are not secret, so they
/// come over too.
fn app_body(app: &RcApp, identifier: Option<&str>) -> Value {
    let mut body = json!({ "name": app.name, "type": app.app_type });
    if let (Some(field), Some(identifier)) = (identifier_field(&app.app_type), identifier) {
        body[app.app_type.as_str()] = Value::Object(
            [(field.to_string(), Value::String(identifier.to_string()))]
                .into_iter()
                .collect(),
        );
    }
    if app.app_type == "roku"
        && let Some(roku) = &app.roku
    {
        let mut block = serde_json::Map::new();
        if let Some(id) = roku.roku_channel_id.clone().filter(|s| !s.is_empty()) {
            block.insert("roku_channel_id".into(), Value::String(id));
        }
        if let Some(name) = roku.roku_channel_name.clone().filter(|s| !s.is_empty()) {
            block.insert("roku_channel_name".into(), Value::String(name));
        }
        body["roku"] = Value::Object(block);
    }
    if app.app_type == "paddle"
        && app.paddle.as_ref().and_then(|p| p.paddle_is_sandbox) == Some(true)
    {
        body["paddle"] = json!({ "paddle_is_sandbox": true });
    }
    body
}

fn note(list: &mut Vec<Problem>, kind: ProblemKind, message: impl Into<String>) {
    let problem = Problem {
        kind,
        message: message.into(),
    };
    crate::state::add_problem(list, problem);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::revenuecat::{RcList, RcPackageProduct, RcSubscriptionInfo};

    fn app(id: &str, name: &str, app_type: &str) -> RcApp {
        RcApp {
            id: id.into(),
            name: name.into(),
            app_type: app_type.into(),
            app_store: (app_type == "app_store").then(|| crate::revenuecat::AppStoreBlock {
                bundle_id: Some(format!("com.example.{id}")),
                subscription_key_configured: Some(true),
                ..crate::revenuecat::AppStoreBlock::default()
            }),
            ..RcApp::default()
        }
    }

    fn product(id: &str, app_id: &str, store: &str, state: &str) -> RcProduct {
        RcProduct {
            id: id.into(),
            store_identifier: store.into(),
            product_type: "subscription".into(),
            state: Some(state.into()),
            display_name: Some(store.into()),
            app_id: app_id.into(),
            subscription: Some(RcSubscriptionInfo {
                duration: Some("P1M".into()),
            }),
            ..RcProduct::default()
        }
    }

    #[test]
    fn app_helpers_read_the_store_blocks() {
        let ios = app("a1", "Scanner iOS", "app_store");
        assert_eq!(app_identifier(&ios), Some("com.example.a1"));
        assert!(credentials_configured(&ios));
        assert!(
            credentials_needed("play_store")
                .unwrap()
                .contains("service account")
        );
        assert_eq!(credentials_needed("test_store"), None);
        let roku = RcApp {
            app_type: "roku".into(),
            roku: Some(crate::revenuecat::RokuAppBlock {
                roku_channel_id: Some("chan_1".into()),
                roku_channel_name: Some("Scanner TV".into()),
            }),
            ..RcApp::default()
        };
        let body = app_body(&roku, None);
        assert_eq!(body["roku"]["roku_channel_id"], "chan_1");
    }

    #[test]
    fn a_fresh_target_gets_the_whole_catalog() {
        let products = vec![
            product("p1", "a1", "pro_monthly", "active"),
            product("p2", "a2", "pro:monthly", "active"),
            product("p3", "a1", "old_monthly", "inactive"),
        ];
        let offerings = vec![RcOffering {
            id: "o1".into(),
            lookup_key: "default".into(),
            display_name: "Default".into(),
            is_current: true,
            packages: vec![crate::revenuecat::RcPackage {
                id: "k1".into(),
                lookup_key: "$rc_monthly".into(),
                display_name: "Monthly".into(),
                position: Some(0),
                products: Some(RcList::new(vec![RcPackageProduct {
                    product: products[0].clone(),
                    eligibility_criteria: "all".into(),
                }])),
            }],
            ..RcOffering::default()
        }];
        let mut snapshot = CatalogSnapshot {
            apps: vec![
                app("a1", "Scanner iOS", "app_store"),
                app("a2", "Scanner Android", "play_store"),
                app("a3", "Scanner Web", "stripe"),
            ],
            products,
            entitlements: vec![RcEntitlement {
                id: "e1".into(),
                lookup_key: "pro".into(),
                display_name: "Pro".into(),
                product_ids: vec!["p1".into(), "p2".into()],
                ..RcEntitlement::default()
            }],
            offerings,
            ..CatalogSnapshot::default()
        };
        snapshot
            .packages
            .insert("o1".into(), snapshot.offerings[0].packages.clone());
        let plan = plan_catalog(
            &snapshot,
            &TargetCatalog::default(),
            CatalogOptions::default(),
        );
        assert_eq!(plan.report.apps.created, 3);
        assert_eq!(plan.report.products.created, 3);
        assert_eq!(plan.report.entitlements.created, 1);
        assert_eq!(plan.report.offerings.created, 1);
        assert_eq!(plan.report.packages.created, 1);
        assert!(plan.problems.iter().any(|p| {
            p.kind == ProblemKind::Credentials
                && p.message
                    .starts_with("Scanner iOS (app_store, com.example.a1)")
        }));
        assert!(
            plan.problems
                .iter()
                .any(|p| p.kind == ProblemKind::Credentials
                    && p.message.starts_with("Scanner Web (stripe"))
        );
        assert!(
            plan.actions.iter().any(
                |a| matches!(a, CatalogAction::CreateApp { rc_app_id, .. } if rc_app_id == "a1")
            )
        );
        assert!(plan.actions.iter().any(|a| matches!(a, CatalogAction::CreatePackage { rc_package_id, .. } if rc_package_id == "k1")));
        // A created product or offering has no target id yet, so nothing is attached or made current here.
        assert!(
            !plan
                .actions
                .iter()
                .any(|a| matches!(a, CatalogAction::AttachPackageProducts { .. }))
        );
        assert!(
            !plan
                .actions
                .iter()
                .any(|a| matches!(a, CatalogAction::SetCurrentOffering { .. }))
        );
        // Nothing is created twice in the map: a created object has no target id yet.
        assert_eq!(plan.map.apps["a1"].id, None);
        assert_eq!(plan.map.products["p1"].store_identifier, "pro_monthly");
    }

    #[test]
    fn matching_by_natural_keys_creates_nothing_and_updates_what_changed() {
        let target_products = vec![
            RcProduct {
                id: "tp1".into(),
                app_id: "a1".into(),
                store_identifier: "pro_monthly".into(),
                product_type: "subscription".into(),
                state: Some("active".into()),
                ..RcProduct::default()
            },
            RcProduct {
                id: "tp2".into(),
                app_id: "a1".into(),
                store_identifier: "pro_annual".into(),
                product_type: "subscription".into(),
                state: Some("active".into()),
                ..RcProduct::default()
            },
        ];
        let target = TargetCatalog {
            apps: vec![app("a1", "Scanner iOS", "app_store")],
            products: target_products.clone(),
            entitlements: vec![FrEntitlement {
                id: "te1".into(),
                lookup_key: "pro".into(),
                display_name: "Pro".into(),
                products: RcList::new(vec![target_products[0].clone()]),
                ..FrEntitlement::default()
            }],
            offerings: vec![FrOffering {
                id: "to1".into(),
                lookup_key: "default".into(),
                display_name: "Old name".into(),
                is_current: true,
                metadata: Some(json!({"a": 1})),
                packages: RcList::new(vec![crate::revenuecat::RcPackage {
                    id: "tk1".into(),
                    lookup_key: "$rc_monthly".into(),
                    display_name: "Monthly".into(),
                    position: Some(0),
                    ..crate::revenuecat::RcPackage::default()
                }]),
                ..FrOffering::default()
            }],
        };
        let products = vec![
            product("p1", "a1", "pro_monthly", "inactive"),
            product("p2", "a1", "pro_annual", "active"),
        ];
        let offerings = vec![RcOffering {
            id: "o1".into(),
            lookup_key: "default".into(),
            display_name: "New name".into(),
            is_current: true,
            metadata: Some(json!({"a": 2})),
            packages: vec![crate::revenuecat::RcPackage {
                id: "k1".into(),
                lookup_key: "$rc_monthly".into(),
                display_name: "Monthly".into(),
                position: Some(0),
                products: Some(RcList::new(vec![RcPackageProduct {
                    product: products[0].clone(),
                    eligibility_criteria: "all".into(),
                }])),
            }],
            ..RcOffering::default()
        }];
        let mut snapshot = CatalogSnapshot {
            apps: vec![app("a1", "Scanner iOS", "app_store")],
            products,
            entitlements: vec![RcEntitlement {
                id: "e1".into(),
                lookup_key: "pro".into(),
                display_name: "Pro".into(),
                product_ids: vec!["p1".into(), "p2".into()],
                ..RcEntitlement::default()
            }],
            offerings,
            ..CatalogSnapshot::default()
        };
        snapshot
            .packages
            .insert("o1".into(), snapshot.offerings[0].packages.clone());
        let plan = plan_catalog(&snapshot, &target, CatalogOptions::default());
        assert_eq!(plan.report.apps.matched, 1);
        assert_eq!(plan.report.apps.created, 0);
        assert_eq!(plan.report.products.matched, 2);
        assert_eq!(plan.report.products.created, 0);
        assert_eq!(plan.report.products.updated, 1);
        assert_eq!(plan.report.entitlements.matched, 1);
        assert_eq!(plan.report.entitlements.updated, 1);
        assert_eq!(plan.report.offerings.matched, 1);
        assert_eq!(plan.report.offerings.updated, 1);
        assert_eq!(plan.report.packages.matched, 1);
        assert!(plan.actions.iter().any(|a| matches!(a, CatalogAction::ArchiveProduct { rc_product_id } if rc_product_id == "p1")));
        assert!(plan.actions.iter().any(|a| matches!(a, CatalogAction::UpdateOffering { lookup_key, .. } if lookup_key == "default")));
        assert!(plan.actions.iter().any(|a| matches!(a, CatalogAction::AttachEntitlementProducts { product_ids, .. } if product_ids == &vec!["tp2".to_string()])));
        assert!(plan.actions.iter().any(|a| matches!(a, CatalogAction::AttachPackageProducts { products, .. } if products.iter().any(|p| p.product_id == "tp1"))));
        assert_eq!(plan.map.apps["a1"].id.as_deref(), Some("a1"));
        assert_eq!(plan.map.products["p1"].id.as_deref(), Some("tp1"));
    }

    #[test]
    fn an_unsupported_store_is_skipped_with_a_note_and_its_products_are_not_created() {
        let snapshot = CatalogSnapshot {
            apps: vec![
                app("a9", "Scanner TV", "roku_legacy"),
                app("a1", "Scanner iOS", "app_store"),
            ],
            products: vec![product("p1", "a9", "tv_monthly", "active")],
            ..CatalogSnapshot::default()
        };
        let plan = plan_catalog(
            &snapshot,
            &TargetCatalog::default(),
            CatalogOptions::default(),
        );
        assert_eq!(plan.report.apps.created, 1);
        assert_eq!(plan.report.products.created, 0);
        assert!(
            plan.problems
                .iter()
                .any(|p| p.message.contains("does not support yet"))
        );
        assert_eq!(plan.map.products["p1"].id, None);
    }
}
