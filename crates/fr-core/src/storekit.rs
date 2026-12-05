//! StoreKit configuration files (`.storekit`, the JSON Xcode writes for local StoreKit testing) read
//! into a plain product list, so the assistant can show what a file holds and import its products
//! into the catalog (`storekit.ts`, `prd/ai-assistant/PRD.md` §4).
//!
//! Pure: the text is a parameter. Handles format versions 1 to 4: `products` (consumable,
//! non-consumable), `subscriptionGroups[].subscriptions` (auto-renewing, with introductory offers)
//! and `nonRenewingSubscriptions`.
//!
//! The reader mirrors the TypeScript helpers exactly: strings are trimmed and truncated to 300
//! UTF-16 units, numbers accept JSON numbers and numeric strings, unknown `type`/`paymentMode`
//! names are never looked up on a prototype (a `match` cannot read `Object.prototype`), and every
//! entry that cannot be read becomes a warning instead of a failure.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::js::truncate_utf16;
use crate::wire_str::wire_str_enum;

wire_str_enum! {
    /// The catalog kind a `.storekit` product maps to.
    pub enum StoreKitProductType {
        Consumable => "consumable",
        NonConsumable => "non_consumable",
        Subscription => "subscription",
        NonRenewingSubscription => "non_renewing_subscription",
    }
}

wire_str_enum! {
    /// The payment mode of an introductory offer.
    pub enum StoreKitOfferMode {
        FreeTrial => "free_trial",
        PayAsYouGo => "pay_as_you_go",
        PayUpFront => "pay_up_front",
    }
}

/// One introductory offer declared on an auto-renewing subscription.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreKitIntroOffer {
    pub mode: StoreKitOfferMode,
    /// ISO 8601 period of one offer period, e.g. `P1W`.
    pub period: Option<String>,
    pub periods: f64,
    pub price: Option<f64>,
}

/// One product read from the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreKitProduct {
    /// The App Store product id (`productID`), the catalog's store identifier.
    pub product_id: String,
    pub reference_name: String,
    #[serde(rename = "type")]
    pub product_type: StoreKitProductType,
    /// Price as written in the file, in the file's storefront currency.
    pub price: Option<f64>,
    /// ISO 8601 period for auto-renewing subscriptions, else `None`.
    pub duration: Option<String>,
    pub group: Option<String>,
    /// 1 is the highest level of service in the group.
    pub group_level: Option<f64>,
    pub family_shareable: bool,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub locales: Vec<String>,
    pub intro_offer: Option<StoreKitIntroOffer>,
    /// Number of promotional (ad hoc) and offer code offers declared.
    pub promotional_offers: usize,
    pub offer_codes: usize,
}

/// One subscription group and the ids of the products read from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreKitGroup {
    pub id: Option<String>,
    pub name: String,
    pub products: Vec<String>,
}

/// A parsed `.storekit` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreKitConfig {
    /// `version.major` (1 to 4 at the time of writing), or `None` when the file has no version.
    pub format_version: Option<f64>,
    pub storefront: Option<String>,
    pub locale: Option<String>,
    pub products: Vec<StoreKitProduct>,
    pub groups: Vec<StoreKitGroup>,
    pub warnings: Vec<String>,
}

/// `StoreKitParseError`: the text is not a StoreKit configuration file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct StoreKitParseError(pub String);

/// Limits for files from anywhere: products kept, warnings listed, characters per string.
pub const STOREKIT_MAX_PRODUCTS: usize = 500;
const MAX_WARNINGS: usize = 50;
const MAX_STR: usize = 300;

/// `isObj`: a non-null JSON object (never an array).
fn as_obj(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// `arr`: the array itself, or an empty slice for anything else.
fn arr(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// `str`: a trimmed non-blank string, cut to [`MAX_STR`] UTF-16 units.
fn str_value(value: Option<&Value>) -> Option<String> {
    let Value::String(text) = value? else {
        return None;
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_utf16(trimmed, MAX_STR))
    }
}

/// `num`: a finite JSON number, or a finite number written as a decimal string.
///
/// `Number()` also accepts hexadecimal/octal/binary literals; store prices never use them and
/// [`crate::js::parse_js_number`] deliberately does not either.
fn num(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64().filter(|number| number.is_finite()),
        Value::String(text) => crate::js::parse_js_number(text),
        _ => None,
    }
}

/// `PERIOD`: `P` + ASCII digits + one of `D`, `W`, `M`, `Y`. JS `\d` is ASCII-only.
fn is_period(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0] == b'P'
        && matches!(bytes[bytes.len() - 1], b'D' | b'W' | b'M' | b'Y')
        && bytes[1..bytes.len() - 1].iter().all(u8::is_ascii_digit)
}

/// `lookup(TYPES, rawType)`.
fn product_type(raw: Option<&str>) -> Option<StoreKitProductType> {
    match raw? {
        "Consumable" => Some(StoreKitProductType::Consumable),
        "NonConsumable" => Some(StoreKitProductType::NonConsumable),
        "RecurringSubscription" => Some(StoreKitProductType::Subscription),
        "NonRenewingSubscription" => Some(StoreKitProductType::NonRenewingSubscription),
        _ => None,
    }
}

/// `lookup(MODES, str(intro.paymentMode))`.
fn offer_mode(raw: Option<&str>) -> Option<StoreKitOfferMode> {
    match raw? {
        "free" => Some(StoreKitOfferMode::FreeTrial),
        "payAsYouGo" => Some(StoreKitOfferMode::PayAsYouGo),
        "payUpFront" => Some(StoreKitOfferMode::PayUpFront),
        _ => None,
    }
}

/// The capped warning list: 50 messages, then a count of the ones left out.
struct Warnings {
    listed: Vec<String>,
    unlisted: usize,
}

impl Warnings {
    fn new() -> Self {
        Self {
            listed: Vec::new(),
            unlisted: 0,
        }
    }

    fn warn(&mut self, message: String) {
        if self.listed.len() < MAX_WARNINGS {
            self.listed.push(message);
        } else {
            self.unlisted += 1;
        }
    }
}

/// State shared by every product read: the file settings, dedupe, limits and warnings.
struct Reader<'a> {
    settings: Option<&'a Map<String, Value>>,
    seen: BTreeSet<String>,
    warnings: Warnings,
    accepted: usize,
    over_limit: usize,
}

impl Reader<'_> {
    /// `read`: one product, or a warning and `None`.
    fn read(
        &mut self,
        product: Option<&Value>,
        location: &str,
        group: Option<&str>,
    ) -> Option<StoreKitProduct> {
        let Some(product) = as_obj(product) else {
            self.warnings.warn(format!(
                "{location}: skipped an entry that is not an object."
            ));
            return None;
        };
        let product_id = str_value(product.get("productID"));
        let Some(product_id) = product_id else {
            self.warnings
                .warn(format!("{location}: skipped a product with no productID."));
            return None;
        };
        if self.seen.contains(&product_id) {
            self.warnings.warn(format!(
                "{product_id} appears twice; the second one is skipped."
            ));
            return None;
        }
        if self.accepted >= STOREKIT_MAX_PRODUCTS {
            self.over_limit += 1;
            return None;
        }
        let raw_type = str_value(product.get("type"));
        let product_type = product_type(raw_type.as_deref())
            .or_else(|| group.map(|_| StoreKitProductType::Subscription));
        let Some(product_type) = product_type else {
            self.warnings.warn(format!(
                "{product_id}: unknown type \"{}\", skipped.",
                raw_type.unwrap_or_default()
            ));
            return None;
        };
        self.seen.insert(product_id.clone());

        let localizations: Vec<&Map<String, Value>> = arr(product.get("localizations"))
            .iter()
            .filter_map(Value::as_object)
            .collect();
        let wanted_locale = self
            .settings
            .and_then(|settings| str_value(settings.get("_locale")));
        let first = localizations
            .iter()
            .find(|localization| str_value(localization.get("locale")) == wanted_locale)
            .copied()
            .or_else(|| localizations.first().copied());

        let duration = if product_type == StoreKitProductType::Subscription {
            str_value(product.get("recurringSubscriptionPeriod"))
        } else {
            None
        };
        let valid_duration = duration
            .as_deref()
            .filter(|duration| is_period(duration))
            .map(str::to_owned);
        if product_type == StoreKitProductType::Subscription && valid_duration.is_none() {
            self.warnings.warn(format!(
                "{product_id}: no valid recurringSubscriptionPeriod."
            ));
        }

        let intro = as_obj(product.get("introductoryOffer"));
        let mode =
            intro.and_then(|intro| offer_mode(str_value(intro.get("paymentMode")).as_deref()));
        let intro_offer = match (intro, mode) {
            (Some(intro), Some(mode)) => Some(StoreKitIntroOffer {
                mode,
                period: str_value(intro.get("subscriptionPeriod"))
                    .filter(|period| is_period(period)),
                periods: num(intro.get("numberOfPeriods")).unwrap_or(1.0),
                price: if mode == StoreKitOfferMode::FreeTrial {
                    Some(0.0)
                } else {
                    num(intro.get("displayPrice"))
                },
            }),
            _ => None,
        };

        self.accepted += 1;
        Some(StoreKitProduct {
            reference_name: str_value(product.get("referenceName"))
                .unwrap_or_else(|| product_id.clone()),
            product_id,
            product_type,
            price: num(product.get("displayPrice")),
            duration: valid_duration,
            group: group.map(str::to_owned),
            group_level: if group.is_some() {
                num(product.get("groupNumber"))
            } else {
                None
            },
            family_shareable: product.get("familyShareable") == Some(&Value::Bool(true)),
            display_name: first.and_then(|localization| str_value(localization.get("displayName"))),
            description: first.and_then(|localization| str_value(localization.get("description"))),
            locales: localizations
                .iter()
                .filter_map(|localization| str_value(localization.get("locale")))
                .take(100)
                .collect(),
            intro_offer,
            promotional_offers: product
                .get("adHocOffers")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
            offer_codes: product
                .get("codeOffers")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        })
    }
}

/// Parses the text of a `.storekit` file, or says it is not one.
pub fn parse_store_kit_config(text: &str) -> Result<StoreKitConfig, StoreKitParseError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root: Value = serde_json::from_str(text).map_err(|_| {
        StoreKitParseError("This is not a StoreKit configuration file: it is not JSON.".to_owned())
    })?;
    let Some(root) = root.as_object() else {
        return Err(not_storekit());
    };
    if !root.contains_key("products")
        && !root.contains_key("subscriptionGroups")
        && !root.contains_key("nonRenewingSubscriptions")
    {
        return Err(not_storekit());
    }

    let settings = as_obj(root.get("settings"));
    let mut reader = Reader {
        settings,
        seen: BTreeSet::new(),
        warnings: Warnings::new(),
        accepted: 0,
        over_limit: 0,
    };
    let mut products = Vec::new();

    for (index, product) in arr(root.get("products")).iter().enumerate() {
        if let Some(product) = reader.read(Some(product), &format!("products[{index}]"), None) {
            products.push(product);
        }
    }

    let mut groups = Vec::new();
    for (index, group) in arr(root.get("subscriptionGroups"))
        .iter()
        .take(STOREKIT_MAX_PRODUCTS)
        .enumerate()
    {
        let Some(group) = group.as_object() else {
            continue;
        };
        let id = str_value(group.get("id"));
        let name = str_value(group.get("name")).unwrap_or_else(|| format!("Group {}", index + 1));
        let mut ids = Vec::new();
        for (subscription_index, subscription) in arr(group.get("subscriptions")).iter().enumerate()
        {
            let location =
                format!("subscriptionGroups[{index}].subscriptions[{subscription_index}]");
            if let Some(product) = reader.read(Some(subscription), &location, Some(&name)) {
                ids.push(product.product_id.clone());
                products.push(product);
            }
        }
        groups.push(StoreKitGroup {
            id,
            name,
            products: ids,
        });
    }

    for (index, product) in arr(root.get("nonRenewingSubscriptions")).iter().enumerate() {
        if let Some(mut product) = reader.read(
            Some(product),
            &format!("nonRenewingSubscriptions[{index}]"),
            None,
        ) {
            product.product_type = StoreKitProductType::NonRenewingSubscription;
            products.push(product);
        }
    }

    let format_version = as_obj(root.get("version")).and_then(|version| num(version.get("major")));
    let Warnings {
        listed: mut warnings,
        unlisted,
    } = reader.warnings;
    if unlisted > 0 {
        warnings.push(format!("{unlisted} more warnings are not listed."));
    }
    if reader.over_limit > 0 {
        warnings.push(format!(
            "Only the first {STOREKIT_MAX_PRODUCTS} products are read; {} more are left out.",
            reader.over_limit
        ));
    }
    Ok(StoreKitConfig {
        format_version,
        storefront: settings.and_then(|settings| str_value(settings.get("_storefront"))),
        locale: settings.and_then(|settings| str_value(settings.get("_locale"))),
        products,
        groups,
        warnings,
    })
}

/// The error for a JSON document that is not shaped like a StoreKit configuration.
fn not_storekit() -> StoreKitParseError {
    StoreKitParseError(
        "This is not a StoreKit configuration file: it has no products, subscriptionGroups or \
         nonRenewingSubscriptions."
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SCANNER: &str = include_str!("../tests/fixtures/storekit/Scanner.storekit");
    const LEGACY: &str = include_str!("../tests/fixtures/storekit/Legacy-v1.storekit");

    fn parse(text: &str) -> StoreKitConfig {
        parse_store_kit_config(text).unwrap()
    }

    fn product<'a>(config: &'a StoreKitConfig, id: &str) -> &'a StoreKitProduct {
        config
            .products
            .iter()
            .find(|product| product.product_id == id)
            .unwrap_or_else(|| panic!("{id} not read"))
    }

    #[test]
    fn reads_every_product_type_of_an_xcode_16_format_4_file() {
        let config = parse(SCANNER);
        assert_eq!(config.format_version, Some(4.0));
        assert_eq!(config.storefront.as_deref(), Some("USA"));
        assert_eq!(config.locale.as_deref(), Some("en_US"));
        assert_eq!(config.warnings, Vec::<String>::new());
        assert_eq!(
            config
                .products
                .iter()
                .map(|product| (product.product_id.as_str(), product.product_type))
                .collect::<Vec<_>>(),
            [
                (
                    "com.example.scanner.credits100",
                    StoreKitProductType::Consumable
                ),
                (
                    "com.example.scanner.lifetime",
                    StoreKitProductType::NonConsumable
                ),
                (
                    "com.example.scanner.pro.monthly",
                    StoreKitProductType::Subscription
                ),
                (
                    "com.example.scanner.pro.yearly",
                    StoreKitProductType::Subscription
                ),
                (
                    "com.example.scanner.season",
                    StoreKitProductType::NonRenewingSubscription
                ),
            ]
        );

        let monthly = product(&config, "com.example.scanner.pro.monthly");
        assert_eq!(monthly.price, Some(9.99));
        assert_eq!(monthly.duration.as_deref(), Some("P1M"));
        assert_eq!(monthly.group.as_deref(), Some("Pro"));
        assert_eq!(monthly.group_level, Some(2.0));
        assert_eq!(monthly.display_name.as_deref(), Some("Pro Monthly"));
        assert_eq!(monthly.promotional_offers, 1);
        assert_eq!(monthly.offer_codes, 0);
        assert_eq!(
            monthly.intro_offer,
            Some(StoreKitIntroOffer {
                mode: StoreKitOfferMode::FreeTrial,
                period: Some("P1W".into()),
                periods: 1.0,
                price: Some(0.0),
            })
        );

        let yearly = product(&config, "com.example.scanner.pro.yearly");
        assert_eq!(
            yearly.intro_offer,
            Some(StoreKitIntroOffer {
                mode: StoreKitOfferMode::PayAsYouGo,
                period: Some("P1M".into()),
                periods: 2.0,
                price: Some(1.99),
            })
        );
        assert_eq!(yearly.offer_codes, 1);

        let credits = product(&config, "com.example.scanner.credits100");
        assert_eq!(credits.price, Some(0.99));
        assert_eq!(credits.duration, None);
        assert_eq!(credits.group, None);
        assert_eq!(credits.locales, ["en_US", "fr"]);
        assert_eq!(credits.display_name.as_deref(), Some("100 Credits"));

        assert!(product(&config, "com.example.scanner.lifetime").family_shareable);
        assert_eq!(
            config.groups,
            [StoreKitGroup {
                id: Some("21582731".into()),
                name: "Pro".into(),
                products: vec![
                    "com.example.scanner.pro.monthly".into(),
                    "com.example.scanner.pro.yearly".into(),
                ],
            }]
        );
    }

    #[test]
    fn reads_a_format_1_file_skips_duplicates_and_says_so() {
        let config = parse(LEGACY);
        assert_eq!(config.format_version, Some(1.0));
        assert_eq!(config.storefront, None);
        assert_eq!(
            config
                .products
                .iter()
                .map(|product| product.product_id.as_str())
                .collect::<Vec<_>>(),
            ["com.example.noads", "com.example.premium.weekly"]
        );
        let weekly = &config.products[1];
        assert_eq!(weekly.duration.as_deref(), Some("P1W"));
        assert_eq!(weekly.intro_offer, None);
        assert_eq!(weekly.price, Some(4.99));
        assert_eq!(
            config.warnings,
            ["com.example.premium.weekly appears twice; the second one is skipped."]
        );
    }

    #[test]
    fn accepts_a_byte_order_mark() {
        let text = format!("\u{feff}{LEGACY}");
        assert_eq!(parse(&text).products.len(), 2);
    }

    #[test]
    fn refuses_files_that_are_not_storekit_configurations() {
        let error = parse_store_kit_config("not json").unwrap_err();
        assert_eq!(
            error.to_string(),
            "This is not a StoreKit configuration file: it is not JSON."
        );
        let error = parse_store_kit_config(
            &serde_json::to_string(&json!({ "name": "package.json" })).unwrap(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("no products"), "{error}");
    }

    #[test]
    fn warns_about_entries_it_cannot_read_instead_of_failing() {
        let config = parse(
            &serde_json::to_string(&json!({
                "products": [{ "type": "Consumable" }, { "productID": "x", "type": "Mystery" }, 3],
                "subscriptionGroups": [{
                    "name": "G",
                    "subscriptions": [{
                        "productID": "s",
                        "type": "RecurringSubscription",
                        "recurringSubscriptionPeriod": "monthly",
                    }],
                }],
            }))
            .unwrap(),
        );
        assert_eq!(
            config
                .products
                .iter()
                .map(|product| product.product_id.as_str())
                .collect::<Vec<_>>(),
            ["s"]
        );
        assert_eq!(config.products[0].duration, None);
        assert_eq!(
            config.warnings,
            [
                "products[0]: skipped a product with no productID.",
                "x: unknown type \"Mystery\", skipped.",
                "products[2]: skipped an entry that is not an object.",
                "s: no valid recurringSubscriptionPeriod.",
            ]
        );
    }

    #[test]
    fn never_reads_prototype_properties_for_a_type_or_offer_mode_named_in_the_file() {
        let config = parse(
            &serde_json::to_string(&json!({
                "products": [
                    { "productID": "a", "type": "constructor" },
                    {
                        "productID": "b",
                        "type": "Consumable",
                        "introductoryOffer": { "paymentMode": "__proto__" },
                    },
                ],
            }))
            .unwrap(),
        );
        assert_eq!(
            config
                .products
                .iter()
                .map(|product| (
                    product.product_id.as_str(),
                    product.product_type,
                    product.intro_offer.is_some(),
                ))
                .collect::<Vec<_>>(),
            [("b", StoreKitProductType::Consumable, false)]
        );
        assert_eq!(
            config.warnings,
            ["a: unknown type \"constructor\", skipped."]
        );
    }

    #[test]
    fn keeps_at_most_500_products_and_50_warnings_and_says_what_it_left_out() {
        let mut entries: Vec<Value> = (0..700)
            .map(|index| {
                json!({
                    "productID": format!("p{index}"),
                    "type": "Consumable",
                    "referenceName": "x".repeat(5000),
                })
            })
            .collect();
        entries.extend((0..80).map(|_| json!(1)));
        let config = parse(&serde_json::to_string(&json!({ "products": entries })).unwrap());
        assert_eq!(config.products.len(), STOREKIT_MAX_PRODUCTS);
        assert_eq!(config.products[0].reference_name.len(), 300);
        assert_eq!(config.warnings.len(), 52);
        assert_eq!(
            config.warnings[config.warnings.len() - 2..].to_vec(),
            [
                "30 more warnings are not listed.".to_owned(),
                format!(
                    "Only the first {STOREKIT_MAX_PRODUCTS} products are read; 200 more are left out."
                ),
            ]
        );
    }

    #[test]
    fn serializes_with_the_typescript_property_names() {
        let value = serde_json::to_value(parse(SCANNER)).unwrap();
        assert_eq!(value["formatVersion"].as_f64(), Some(4.0));
        assert_eq!(value["storefront"], "USA");
        let monthly = value["products"]
            .as_array()
            .unwrap()
            .iter()
            .find(|product| product["productId"] == "com.example.scanner.pro.monthly")
            .unwrap();
        assert_eq!(monthly["type"], "subscription");
        assert_eq!(monthly["referenceName"], "Pro Monthly");
        assert_eq!(monthly["groupLevel"].as_f64(), Some(2.0));
        assert_eq!(monthly["familyShareable"], false);
        assert_eq!(monthly["promotionalOffers"], 1);
        assert_eq!(monthly["offerCodes"], 0);
        assert_eq!(monthly["introOffer"]["mode"], "free_trial");
        assert_eq!(monthly["introOffer"]["price"].as_f64(), Some(0.0));
        assert_eq!(
            value["groups"][0]["products"][0],
            "com.example.scanner.pro.monthly"
        );
    }
}
