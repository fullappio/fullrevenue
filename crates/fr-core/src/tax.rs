//! Tax inside a transaction's price, for "Revenue (net of taxes)" and proceeds (`tax.ts`).
//!
//! A ledger row keeps the tax the store reported (`tax_amount`, in the row's currency). Rows without
//! it (App Store, Amazon, Galaxy, Roku and Google receipts, which report no tax, and rows recorded
//! before tax amounts were stored) are estimated when read:
//! - the price is tax-inclusive (App Store, Mac App Store, Google Play, Amazon, Galaxy, Roku, Paddle)
//!   and tax is `price × rate ÷ (1 + rate)` with the customer's country's standard VAT/GST rate;
//! - prices in the US, Canada and Puerto Rico exclude sales tax: no tax;
//! - Stripe and other web purchases without a reported tax: no tax; an unknown country: no tax.
//!
//! Store commission is then taken from the price net of tax, so proceeds = (price − tax) × (1 − commission).

use crate::wire_str::wire_str_enum;

/// Standard VAT/GST rates (percent) by ISO country code, sorted by code.
///
/// Source: PwC Worldwide Tax Summaries, "Value-added tax (VAT) rates",
/// <https://taxsummaries.pwc.com/quick-charts/value-added-tax-vat-rates>, read 2026-10-03. Where PwC
/// gives a range, the rate for electronically supplied services is used. Countries PwC lists as
/// having no VAT and Brazil are left out, which means no tax.
pub static VAT_RATES: &[(&str, f64)] = &[
    ("AE", 5.0),
    ("AL", 20.0),
    ("AM", 20.0),
    ("AO", 14.0),
    ("AR", 21.0),
    ("AT", 20.0),
    ("AU", 10.0),
    ("AZ", 18.0),
    ("BA", 17.0),
    ("BB", 17.5),
    ("BD", 15.0),
    ("BE", 21.0),
    ("BG", 20.0),
    ("BH", 10.0),
    ("BO", 13.0),
    ("BS", 10.0),
    ("BW", 14.0),
    ("CD", 16.0),
    ("CG", 18.9),
    ("CH", 8.1),
    ("CI", 18.0),
    ("CL", 19.0),
    ("CM", 19.25),
    ("CN", 6.0),
    ("CO", 19.0),
    ("CR", 13.0),
    ("CV", 15.0),
    ("CY", 19.0),
    ("CZ", 21.0),
    ("DE", 19.0),
    ("DK", 25.0),
    ("DO", 18.0),
    ("EC", 15.0),
    ("EE", 24.0),
    ("EG", 14.0),
    ("ES", 21.0),
    ("ET", 15.0),
    ("FI", 25.5),
    ("FR", 20.0),
    ("GA", 18.0),
    ("GB", 20.0),
    ("GE", 18.0),
    ("GH", 15.0),
    ("GQ", 15.0),
    ("GR", 24.0),
    ("GT", 12.0),
    ("GY", 14.0),
    ("HN", 15.0),
    ("HR", 25.0),
    ("HU", 27.0),
    ("ID", 12.0),
    ("IE", 23.0),
    ("IL", 18.0),
    ("IM", 20.0),
    ("IN", 18.0),
    ("IS", 24.0),
    ("IT", 22.0),
    ("JE", 5.0),
    ("JM", 15.0),
    ("JO", 16.0),
    ("JP", 10.0),
    ("KE", 16.0),
    ("KH", 10.0),
    ("KR", 10.0),
    ("KZ", 16.0),
    ("LA", 10.0),
    ("LB", 11.0),
    ("LC", 12.5),
    ("LI", 8.1),
    ("LT", 21.0),
    ("LU", 17.0),
    ("LV", 21.0),
    ("MA", 20.0),
    ("MD", 20.0),
    ("ME", 21.0),
    ("MG", 20.0),
    ("MK", 18.0),
    ("MM", 5.0),
    ("MN", 10.0),
    ("MR", 16.0),
    ("MT", 18.0),
    ("MU", 15.0),
    ("MX", 16.0),
    ("MY", 8.0),
    ("MZ", 16.0),
    ("NA", 15.0),
    ("NC", 11.0),
    ("NG", 7.5),
    ("NI", 15.0),
    ("NL", 21.0),
    ("NO", 25.0),
    ("NZ", 15.0),
    ("OM", 5.0),
    ("PA", 7.0),
    ("PE", 18.0),
    ("PG", 10.0),
    ("PH", 12.0),
    ("PK", 15.0),
    ("PL", 23.0),
    ("PS", 16.0),
    ("PT", 23.0),
    ("PY", 10.0),
    ("RO", 21.0),
    ("RS", 20.0),
    ("RW", 18.0),
    ("SA", 15.0),
    ("SE", 25.0),
    ("SG", 9.0),
    ("SI", 22.0),
    ("SK", 23.0),
    ("SN", 18.0),
    ("SV", 13.0),
    ("SZ", 15.0),
    ("TD", 18.0),
    ("TH", 7.0),
    ("TN", 19.0),
    ("TR", 20.0),
    ("TT", 12.5),
    ("TW", 5.0),
    ("TZ", 18.0),
    ("UA", 20.0),
    ("UG", 18.0),
    ("UY", 22.0),
    ("UZ", 12.0),
    ("VE", 16.0),
    ("VN", 10.0),
    ("XK", 18.0),
    ("ZA", 15.0),
    ("ZM", 16.0),
];

/// Storefronts whose prices exclude sales tax: the store adds it at checkout.
pub const TAX_EXCLUSIVE_COUNTRIES: [&str; 3] = ["US", "CA", "PR"];

/// Stores whose prices include the tax they collect as merchant of record.
const TAX_INCLUSIVE_STORES: [&str; 7] = [
    "app_store",
    "mac_app_store",
    "play_store",
    "amazon",
    "galaxy",
    "roku",
    "paddle",
];

/// The VAT/GST rate for an ISO country code, if the country has one in the table.
pub fn vat_rate(country: &str) -> Option<f64> {
    VAT_RATES
        .binary_search_by(|(code, _)| (*code).cmp(country))
        .ok()
        .map(|index| VAT_RATES[index].1)
}

wire_str_enum! {
    /// Where a row's tax comes from: the store, or the estimate.
    pub enum TaxSource {
        Store => "store",
        Estimated => "estimated",
    }
}

wire_str_enum! {
    /// The three revenue measures RevenueCat offers.
    pub enum RevenueType {
        Revenue => "revenue",
        RevenueNetOfTaxes => "revenue_net_of_taxes",
        Proceeds => "proceeds",
    }
}

/// The three revenue measures, in the TypeScript array's order.
pub const REVENUE_TYPES: &[RevenueType] = RevenueType::ALL;

/// The estimated share of a tax-inclusive price that is tax (0 … 1).
pub fn estimated_tax_share(store: &str, country: Option<&str>) -> f64 {
    if !TAX_INCLUSIVE_STORES.contains(&store) {
        return 0.0;
    }
    let country = country.unwrap_or("").to_uppercase();
    if country.is_empty() || TAX_EXCLUSIVE_COUNTRIES.contains(&country.as_str()) {
        return 0.0;
    }
    let code = if country == "UK" {
        "GB"
    } else {
        country.as_str()
    };
    match vat_rate(code) {
        Some(rate) if rate != 0.0 => rate / (100.0 + rate),
        _ => 0.0,
    }
}

/// One ledger row, as tax functions read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaxedRow {
    pub store: String,
    pub country: Option<String>,
    /// Tax the store reported, inside `price_amount` (same currency).
    pub tax_amount: Option<f64>,
    pub price_amount: Option<f64>,
}

/// Where a row's tax comes from: the store, or the estimate.
pub fn tax_source_of(row: &TaxedRow) -> TaxSource {
    if row.tax_amount.is_none() {
        TaxSource::Estimated
    } else {
        TaxSource::Store
    }
}

/// The share of a row's gross price that is tax (0 … 1): the store's figure when it gave one, else the
/// estimate.
pub fn tax_share(row: &TaxedRow) -> f64 {
    if tax_source_of(row) == TaxSource::Store {
        let price = row.price_amount.unwrap_or(0.0).abs();
        if price.is_nan() || price <= 0.0 {
            return 0.0;
        }
        let share = row.tax_amount.unwrap_or(0.0).abs() / price;
        return clamp_js(share, 1.0);
    }
    estimated_tax_share(&row.store, row.country.as_deref())
}

/// `Math.min(max, Math.max(0, value))`, including NaN propagation.
fn clamp_js(value: f64, max: f64) -> f64 {
    if value.is_nan() {
        return f64::NAN;
    }
    if value < 0.0 {
        0.0
    } else if value > max {
        max
    } else {
        value
    }
}

/// What share of a row's gross revenue counts for a revenue type.
pub fn revenue_factor(revenue_type: Option<&str>, tax_share_of: f64, commission_rate: f64) -> f64 {
    match revenue_type {
        Some("revenue_net_of_taxes") => 1.0 - tax_share_of,
        Some("proceeds") => (1.0 - tax_share_of) * (1.0 - commission_rate),
        _ => 1.0,
    }
}

/// A gross amount split the way `MonetaryAmount` and webhook percentages split it: tax out of the
/// gross, commission out of what is left, proceeds the rest. Percentages are shares of the gross.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrossSplit {
    pub tax: f64,
    pub commission: f64,
    pub proceeds: f64,
    pub tax_percentage: f64,
    pub commission_percentage: f64,
}

/// `splitGross(gross, taxShare, commissionRate)`.
pub fn split_gross(gross: f64, tax_share_of: f64, commission_rate: f64) -> GrossSplit {
    let tax = gross * tax_share_of;
    let commission = (gross - tax) * commission_rate;
    GrossSplit {
        tax,
        commission,
        proceeds: gross - tax - commission,
        tax_percentage: tax_share_of,
        commission_percentage: (1.0 - tax_share_of) * commission_rate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(store: &str, country: Option<&str>, tax: Option<f64>, price: Option<f64>) -> TaxedRow {
        TaxedRow {
            store: store.into(),
            country: country.map(Into::into),
            tax_amount: tax,
            price_amount: price,
        }
    }

    fn close(actual: f64, expected: f64) -> bool {
        // vitest's toBeCloseTo default precision: 2 decimal digits.
        (actual - expected).abs() < 0.005
    }

    #[test]
    fn uses_the_tax_the_store_reported() {
        assert_eq!(
            tax_source_of(&row("stripe", None, Some(2.0), None)),
            TaxSource::Store
        );
        assert!(close(
            tax_share(&row("stripe", Some("DE"), Some(2.0), Some(12.0))),
            2.0 / 12.0
        ));
        assert_eq!(
            tax_share(&row("stripe", Some("DE"), Some(0.0), Some(12.0))),
            0.0
        );
        assert_eq!(
            tax_share(&row("paddle", Some("DE"), Some(50.0), Some(12.0))),
            1.0
        );
    }

    #[test]
    fn estimates_vat_and_gst_inside_store_prices_from_the_country() {
        assert_eq!(
            tax_source_of(&row("app_store", None, None, None)),
            TaxSource::Estimated
        );
        assert!(close(
            tax_share(&row("app_store", Some("DE"), None, None)),
            19.0 / 119.0
        ));
        assert!(close(
            tax_share(&row("play_store", Some("gb"), None, None)),
            20.0 / 120.0
        ));
        assert!(close(
            estimated_tax_share("app_store", Some("UK")),
            20.0 / 120.0
        ));
        assert!(close(
            estimated_tax_share("app_store", Some("JP")),
            10.0 / 110.0
        ));
    }

    #[test]
    fn adds_no_tax_where_prices_exclude_it_or_no_tax_was_reported() {
        for country in ["US", "CA", "PR"] {
            assert_eq!(estimated_tax_share("app_store", Some(country)), 0.0);
        }
        assert_eq!(estimated_tax_share("stripe", Some("DE")), 0.0);
        assert_eq!(estimated_tax_share("app_store", None), 0.0);
        assert_eq!(estimated_tax_share("app_store", Some("HK")), 0.0);
        assert_eq!(estimated_tax_share("app_store", Some("")), 0.0);
    }

    #[test]
    fn covers_the_eu_and_the_large_app_markets() {
        for country in [
            "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE",
            "IT", "LV", "LT", "LU", "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE", "GB",
            "NO", "CH", "AU", "NZ", "JP", "KR", "IN", "MX", "TR", "SA", "AE", "ZA",
        ] {
            assert!(
                vat_rate(country).is_some_and(|rate| rate > 0.0),
                "{country}"
            );
        }
        assert!(VAT_RATES.len() > 110);
        // The table is sorted and free of duplicates, as `binary_search_by` requires.
        for pair in VAT_RATES.windows(2) {
            assert!(pair[0].0 < pair[1].0, "{} {}", pair[0].0, pair[1].0);
        }
    }

    #[test]
    fn splits_gross_into_tax_commission_and_proceeds() {
        assert_eq!(revenue_factor(Some("revenue"), 0.2, 0.3), 1.0);
        assert!(close(
            revenue_factor(Some("revenue_net_of_taxes"), 0.2, 0.3),
            0.8
        ));
        assert!(close(revenue_factor(Some("proceeds"), 0.2, 0.3), 0.56));
        let split = split_gross(12.0, 1.0 / 6.0, 0.3);
        assert!(close(split.tax, 2.0));
        assert!(close(split.commission, 3.0));
        assert!(close(split.proceeds, 7.0));
        assert!(close(
            split.tax_percentage + split.commission_percentage + split.proceeds / 12.0,
            1.0
        ));
    }

    #[test]
    fn tax_share_is_clamped_and_handles_bad_prices() {
        let r = row("stripe", None, Some(-2.0), Some(10.0));
        assert_eq!(tax_share(&r), 0.2);
        let r = row("stripe", None, Some(2.0), Some(0.0));
        assert_eq!(tax_share(&r), 0.0);
        let r = row("stripe", None, Some(2.0), Some(-10.0));
        assert_eq!(tax_share(&r), 0.2);
    }
}
