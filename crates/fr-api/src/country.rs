//! Country and currency codes used by receipt verification.
//!
//! Sources, ported verbatim:
//! - `alpha2` in `apps/server/src/stores/apple/map.ts`: an App Store storefront (ISO 3166-1 alpha-3)
//!   or an SDK `store_country` becomes alpha-2; an unknown three-letter code is `None`.
//! - `currencyOfCountry` in `packages/core/src/test-store-prices.ts`: the ISO 4217 currency of each
//!   country, for the Test Store price fallback.

/// `alpha2`: an alpha-2 code as sent (upper-cased), or an alpha-3 storefront mapped; else `None`.
/// The table lives in `fr_db::country` because the audience conditions read it too.
pub(crate) use fr_db::country::alpha2;

/// Currency of each country, grouped by currency (the `BY_CURRENCY` table).
const BY_CURRENCY: &[(&str, &str)] = &[
    ("USD", "US AS BQ EC FM GU IO MH MP PR PW SV TC TL UM VG VI"),
    (
        "EUR",
        "AD AT AX BE BG BL CY DE EE ES FI FR GF GP GR HR IE IT LT LU LV MC ME MF MQ MT NL PM PT RE SI SK SM TF VA XK YT",
    ),
    ("GBP", "GB GG IM JE GS"),
    ("AUD", "AU CC CX HM KI NF NR TV"),
    ("NZD", "NZ CK NU PN TK"),
    ("CHF", "CH LI"),
    ("NOK", "NO SJ BV"),
    ("DKK", "DK FO GL"),
    ("XOF", "BF BJ CI GW ML NE SN TG"),
    ("XAF", "CF CG CM GA GQ TD"),
    ("XCD", "AG AI DM GD KN LC MS VC"),
    ("XPF", "NC PF WF"),
    ("XCG", "CW SX"),
    ("MAD", "MA EH"),
    ("ZAR", "ZA"),
    ("INR", "IN"),
    ("ILS", "IL PS"),
    ("AED", "AE"),
    ("AFN", "AF"),
    ("ALL", "AL"),
    ("AMD", "AM"),
    ("AOA", "AO"),
    ("ARS", "AR"),
    ("AWG", "AW"),
    ("AZN", "AZ"),
    ("BAM", "BA"),
    ("BBD", "BB"),
    ("BDT", "BD"),
    ("BHD", "BH"),
    ("BIF", "BI"),
    ("BMD", "BM"),
    ("BND", "BN"),
    ("BOB", "BO"),
    ("BRL", "BR"),
    ("BSD", "BS"),
    ("BTN", "BT"),
    ("BWP", "BW"),
    ("BYN", "BY"),
    ("BZD", "BZ"),
    ("CAD", "CA"),
    ("CDF", "CD"),
    ("CLP", "CL"),
    ("CNY", "CN"),
    ("COP", "CO"),
    ("CRC", "CR"),
    ("CUP", "CU"),
    ("CVE", "CV"),
    ("CZK", "CZ"),
    ("DJF", "DJ"),
    ("DOP", "DO"),
    ("DZD", "DZ"),
    ("EGP", "EG"),
    ("ERN", "ER"),
    ("ETB", "ET"),
    ("FJD", "FJ"),
    ("FKP", "FK"),
    ("GEL", "GE"),
    ("GHS", "GH"),
    ("GIP", "GI"),
    ("GMD", "GM"),
    ("GNF", "GN"),
    ("GTQ", "GT"),
    ("GYD", "GY"),
    ("HKD", "HK"),
    ("HNL", "HN"),
    ("HTG", "HT"),
    ("HUF", "HU"),
    ("IDR", "ID"),
    ("IQD", "IQ"),
    ("IRR", "IR"),
    ("ISK", "IS"),
    ("JMD", "JM"),
    ("JOD", "JO"),
    ("JPY", "JP"),
    ("KES", "KE"),
    ("KGS", "KG"),
    ("KHR", "KH"),
    ("KMF", "KM"),
    ("KPW", "KP"),
    ("KRW", "KR"),
    ("KWD", "KW"),
    ("KYD", "KY"),
    ("KZT", "KZ"),
    ("LAK", "LA"),
    ("LBP", "LB"),
    ("LKR", "LK"),
    ("LRD", "LR"),
    ("LSL", "LS"),
    ("LYD", "LY"),
    ("MDL", "MD"),
    ("MGA", "MG"),
    ("MKD", "MK"),
    ("MMK", "MM"),
    ("MNT", "MN"),
    ("MOP", "MO"),
    ("MRU", "MR"),
    ("MUR", "MU"),
    ("MVR", "MV"),
    ("MWK", "MW"),
    ("MXN", "MX"),
    ("MYR", "MY"),
    ("MZN", "MZ"),
    ("NAD", "NA"),
    ("NGN", "NG"),
    ("NIO", "NI"),
    ("NPR", "NP"),
    ("OMR", "OM"),
    ("PAB", "PA"),
    ("PEN", "PE"),
    ("PGK", "PG"),
    ("PHP", "PH"),
    ("PKR", "PK"),
    ("PLN", "PL"),
    ("PYG", "PY"),
    ("QAR", "QA"),
    ("RON", "RO"),
    ("RSD", "RS"),
    ("RUB", "RU"),
    ("RWF", "RW"),
    ("SAR", "SA"),
    ("SBD", "SB"),
    ("SCR", "SC"),
    ("SDG", "SD"),
    ("SEK", "SE"),
    ("SGD", "SG"),
    ("SHP", "SH"),
    ("SLE", "SL"),
    ("SOS", "SO"),
    ("SRD", "SR"),
    ("SSP", "SS"),
    ("STN", "ST"),
    ("SYP", "SY"),
    ("SZL", "SZ"),
    ("THB", "TH"),
    ("TJS", "TJ"),
    ("TMT", "TM"),
    ("TND", "TN"),
    ("TOP", "TO"),
    ("TRY", "TR"),
    ("TTD", "TT"),
    ("TWD", "TW"),
    ("TZS", "TZ"),
    ("UAH", "UA"),
    ("UGX", "UG"),
    ("UYU", "UY"),
    ("UZS", "UZ"),
    ("VES", "VE"),
    ("VND", "VN"),
    ("VUV", "VU"),
    ("WST", "WS"),
    ("YER", "YE"),
    ("ZMW", "ZM"),
    ("ZWG", "ZW"),
];

/// `currencyOfCountry`: the ISO 4217 code of an alpha-2 country, case-insensitive.
pub(crate) fn currency_of_country(country: Option<&str>) -> Option<&'static str> {
    let country = country.filter(|value| !value.is_empty())?.to_uppercase();
    BY_CURRENCY.iter().find_map(|(currency, countries)| {
        countries
            .split(' ')
            .any(|candidate| candidate == country)
            .then_some(*currency)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antarctica_is_the_only_storefront_country_without_a_currency() {
        // The two tables come from different sources. Every storefront the SDK can report resolves
        // to a currency except Antarctica, which the TypeScript table leaves out too (a purchase
        // without a price there has none, like the TypeScript). The alpha table's own coverage is
        // tested in `fr_db::country`.
        assert_eq!(currency_of_country(Some("AQ")), None);
        assert_eq!(currency_of_country(Some("PR")), Some("USD"));
    }

    #[test]
    fn currency_of_country_is_case_insensitive_and_covers_the_shared_currencies() {
        assert_eq!(currency_of_country(Some("de")), Some("EUR"));
        assert_eq!(currency_of_country(Some("US")), Some("USD"));
        assert_eq!(currency_of_country(Some("GB")), Some("GBP"));
        assert_eq!(currency_of_country(Some("XK")), Some("EUR"));
        assert_eq!(currency_of_country(Some("ZZ")), None);
    }
}
