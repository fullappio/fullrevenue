//! The reports the importer prints, ported from `formatReport` in
//! `packages/importer/src/run.ts` and `formatVerify`/`readIds` in `cli.ts`.
//!
//! `readIds` is what makes `import --ids` take `import verify --json`'s output: only the
//! mismatches a re-import can fix, never `onlyInFullRevenue` (an import adds purchases, it never
//! removes them).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::catalog::CatalogReport;
use crate::state::{CustomerState, Problem, ProblemKind, StateTarget};

/// A finished (or dry) import, as `--json` prints it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub dry_run: bool,
    pub source: String,
    pub target: StateTarget,
    pub catalog: CatalogReport,
    pub customers: CustomerState,
    pub google_without_token: u64,
    pub problems: Vec<Problem>,
    pub state_path: Option<String>,
    /// How many ids `--ids` asked for (`None` for a normal pass).
    pub requested_ids: Option<u64>,
}

/// The text `fullrevenue-cli import` prints when `--json` is not given.
pub fn format_report(report: &ImportReport) -> String {
    let mut out = Vec::new();
    let verb = if report.dry_run {
        "would be created"
    } else {
        "created"
    };
    out.push(if report.dry_run {
        "Dry run: nothing was written to FullRevenue.".to_string()
    } else {
        format!(
            "Import finished: RevenueCat project {} -> {} (project {}).",
            report.source, report.target.url, report.target.project
        )
    });
    out.push(String::new());
    out.push("Catalog".into());
    let line = |name: &str, x: &crate::catalog::CatalogCounts| {
        format!(
            "  {:<14} {} {verb}, {} already there{}",
            name,
            x.created,
            x.matched,
            if x.updated > 0 {
                format!(", {} updated", x.updated)
            } else {
                String::new()
            }
        )
    };
    let c = &report.catalog;
    out.push(line("Apps", &c.apps));
    out.push(line("Products", &c.products));
    out.push(line("Entitlements", &c.entitlements));
    out.push(line("Offerings", &c.offerings));
    out.push(line("Packages", &c.packages));
    out.push(format!(
        "  {:<14} {} kept (existing app builds keep working with FullRevenue)",
        "SDK keys", c.public_keys.updated
    ));
    out.push(String::new());
    let customers = &report.customers;
    out.push(match report.requested_ids {
        Some(n) => format!("Customers (by id: {n} requested)"),
        None => format!(
            "Customers (pass {}{})",
            customers.pass,
            if customers.complete {
                ", complete"
            } else {
                ", incomplete: run again to continue"
            }
        ),
    });
    // Every imported customer is new or joins one FullRevenue already had (from live traffic, or from an earlier pass).
    let existing = customers.imported.saturating_sub(customers.created);
    let merged = if customers.merged > 0 {
        format!(
            ", {} of them merged from several FullRevenue customers",
            customers.merged
        )
    } else {
        String::new()
    };
    out.push(if report.dry_run {
        format!("  {} customers read", customers.imported)
    } else {
        format!(
            "  {} customers imported ({} new, {} already in FullRevenue{merged})",
            customers.imported, customers.created, existing
        )
    });
    out.push(format!(
        "  {} subscriptions, {} one-time purchases",
        customers.subscriptions, customers.purchases
    ));
    if customers.caught_up.unwrap_or(0) > 0 {
        out.push(format!(
            "  {} of them imported at the end: RevenueCat's list order moved them past the walk while they were active",
            customers.caught_up.unwrap_or(0)
        ));
    }
    if report.dry_run && report.google_without_token > 0 {
        out.push(format!(
            "  {} Google Play subscriptions have no purchase token in the export; FullRevenue looks them up with the app's service account, or marks them needs_token_refresh",
            report.google_without_token
        ));
    }
    if !report.dry_run && customers.needs_token_refresh > 0 {
        out.push(format!(
            "  {} Google Play subscriptions need a purchase token (add the service account and run again; see \"fullrevenue-cli import plan\")",
            customers.needs_token_refresh
        ));
    }
    let by = |kind: ProblemKind| -> Vec<&Problem> {
        report.problems.iter().filter(|p| p.kind == kind).collect()
    };
    let mut section = |title: &str, list: Vec<&Problem>| {
        if !list.is_empty() {
            out.push(String::new());
            out.push(title.to_string());
            for p in list.iter().take(50) {
                out.push(format!("  - {}", p.message));
            }
            if list.len() > 50 {
                out.push(format!(
                    "  ... and {} more in {}",
                    list.len() - 50,
                    report.state_path.as_deref().unwrap_or("the state file")
                ));
            }
        }
    };
    section(
        "Store credentials to re-enter in FullRevenue (they cannot be exported)",
        by(ProblemKind::Credentials),
    );
    section("Skipped", by(ProblemKind::Skipped));
    section("Errors", by(ProblemKind::Error));
    section("Notes", by(ProblemKind::Note));
    out.push(String::new());
    out.push("Next: fullrevenue-cli import verify (same flags), then fullrevenue-cli import plan for the cutover steps.".into());
    if let Some(path) = &report.state_path {
        out.push(format!("State: {path}"));
    }
    out.join("\n")
}

/// What differs between RevenueCat and FullRevenue for one customer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MismatchKind {
    MissingCustomer,
    EntitlementOnlyInRevenuecat,
    EntitlementOnlyInFullrevenue,
    EntitlementExpiry,
    ActiveSubscriptions,
}

impl MismatchKind {
    /// Mismatch kinds a fresh import from RevenueCat can fix.
    /// `entitlement_only_in_fullrevenue` is left out: an import adds purchases, it never removes them.
    pub fn is_reimportable(self) -> bool {
        !matches!(self, Self::EntitlementOnlyInFullrevenue)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingCustomer => "missing_customer",
            Self::EntitlementOnlyInRevenuecat => "entitlement_only_in_revenuecat",
            Self::EntitlementOnlyInFullrevenue => "entitlement_only_in_fullrevenue",
            Self::EntitlementExpiry => "entitlement_expiry",
            Self::ActiveSubscriptions => "active_subscriptions",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mismatch {
    pub customer: String,
    pub kind: MismatchKind,
    pub detail: String,
}

/// Customer totals of a verification.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyCustomers {
    /// Unique customer ids RevenueCat lists, and FullRevenue's (live traffic can add some since the import).
    pub revenuecat: u64,
    pub fullrevenue: u64,
    pub checked: u64,
    /// RevenueCat customers FullRevenue does not know, by id or alias.
    pub missing_in_full_revenue: u64,
    /// FullRevenue customers RevenueCat does not know by id (merged or deleted there, or new from live traffic since).
    pub only_in_full_revenue: u64,
    /// RevenueCat customers its list left out, found by id from FullRevenue's side.
    pub not_listed_by_revenue_cat: u64,
}

/// Totals of active access, both sides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyTotals {
    pub revenuecat: u64,
    pub fullrevenue: u64,
}

/// `fullrevenue-cli import verify --json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReport {
    pub customers: VerifyCustomers,
    /// Ids behind `customers.only_in_full_revenue` (the RevenueCat side is in `mismatches` as
    /// missing_customer). Empty with `--limit`.
    pub only_in_full_revenue: Vec<String>,
    pub active_subscriptions: VerifyTotals,
    pub active_entitlements: VerifyTotals,
    pub mismatches: Vec<Mismatch>,
    pub mismatched_customers: u64,
}

/// The text `fullrevenue-cli import verify` prints when `--json` is not given.
pub fn format_verify(report: &VerifyReport) -> String {
    let mut out = vec![
        if report.mismatches.is_empty() {
            format!(
                "No differences: {} customers match.",
                report.customers.checked
            )
        } else {
            format!(
                "Differences found for {} of {} customers.",
                report.mismatched_customers, report.customers.checked
            )
        },
        String::new(),
        format!(
            "  Customers             RevenueCat {}, FullRevenue {} (unique ids)",
            report.customers.revenuecat, report.customers.fullrevenue
        ),
        format!(
            "  Missing in FullRevenue {} RevenueCat customers{}",
            report.customers.missing_in_full_revenue,
            if report.customers.missing_in_full_revenue > 0 {
                " (run the import again: its last step imports them)"
            } else {
                ""
            }
        ),
        format!(
            "  Only in FullRevenue    {} customers RevenueCat does not know (merged or deleted there since the import, or new from live traffic)",
            report.customers.only_in_full_revenue
        ),
    ];
    if report.customers.not_listed_by_revenue_cat > 0 {
        out.push(format!(
            "  Not listed by RevenueCat {} RevenueCat customers its customer list leaves out, found by id and checked",
            report.customers.not_listed_by_revenue_cat
        ));
    }
    out.push(format!(
        "  Active subscriptions  RevenueCat {}, FullRevenue {}",
        report.active_subscriptions.revenuecat, report.active_subscriptions.fullrevenue
    ));
    out.push(format!(
        "  Active entitlements   RevenueCat {}, FullRevenue {}",
        report.active_entitlements.revenuecat, report.active_entitlements.fullrevenue
    ));
    if !report.mismatches.is_empty() {
        out.push(String::new());
        out.push("Differences".into());
        for m in report.mismatches.iter().take(200) {
            out.push(format!("  - {}: {}", m.customer, m.detail));
        }
        if report.mismatches.len() > 200 {
            out.push(format!(
                "  ... and {} more (use --json for all)",
                report.mismatches.len() - 200
            ));
        }
        out.push(String::new());
        out.push("Re-run the import to pick up purchases made since it ran, then verify again. Differences that stay point to data the import could not bring over.".into());
    }
    out.join("\n")
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ReadIdsError {
    #[error("--ids: the file is not valid JSON ({0})")]
    InvalidJson(String),
    #[error(
        "--ids: a JSON object must be the report from `fullrevenue-cli import verify --json` (no mismatches array found)"
    )]
    NoMismatches,
}

/// Customer ids from a file: the report `import verify --json` writes (its re-importable
/// mismatches), a JSON array of ids or of objects with `customer` or `id`, or one id per line. A
/// file that looks like JSON but does not parse is an error, never a list of ids.
pub fn read_ids(text: &str) -> Result<Vec<String>, ReadIdsError> {
    let trimmed = text.trim();
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        let data: serde_json::Value =
            serde_json::from_str(trimmed).map_err(|e| ReadIdsError::InvalidJson(e.to_string()))?;
        if let Some(items) = data.as_array() {
            return Ok(unique(items.iter().filter_map(id_of)));
        }
        let Some(mismatches) = data.get("mismatches").and_then(|m| m.as_array()) else {
            return Err(ReadIdsError::NoMismatches);
        };
        let ids = mismatches
            .iter()
            .filter(|m| {
                m.get("kind")
                    .and_then(|k| k.as_str())
                    .and_then(mismatch_kind)
                    .is_some_and(MismatchKind::is_reimportable)
            })
            .filter_map(id_of);
        return Ok(unique(ids));
    }
    Ok(unique(
        trimmed
            .split('\n')
            .map(|l| l.trim().trim_end_matches('\r').trim())
            .filter(|l| !l.is_empty())
            .map(str::to_string),
    ))
}

fn mismatch_kind(kind: &str) -> Option<MismatchKind> {
    [
        MismatchKind::MissingCustomer,
        MismatchKind::EntitlementOnlyInRevenuecat,
        MismatchKind::EntitlementOnlyInFullrevenue,
        MismatchKind::EntitlementExpiry,
        MismatchKind::ActiveSubscriptions,
    ]
    .into_iter()
    .find(|k| k.as_str() == kind)
}

fn id_of(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Object(map) => map
            .get("customer")
            .and_then(|v| v.as_str())
            .or_else(|| map.get("id").and_then(|v| v.as_str()))
            .map(str::to_string),
        _ => None,
    }
}

fn unique(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogCounts;

    fn report() -> ImportReport {
        ImportReport {
            dry_run: false,
            source: "projRC1234".into(),
            target: StateTarget {
                url: "https://fr.example.com".into(),
                project: "proj_1".into(),
            },
            catalog: CatalogReport {
                apps: CatalogCounts {
                    created: 2,
                    matched: 3,
                    updated: 0,
                },
                public_keys: CatalogCounts {
                    created: 0,
                    matched: 0,
                    updated: 3,
                },
                products: CatalogCounts {
                    created: 5,
                    matched: 4,
                    updated: 0,
                },
                entitlements: CatalogCounts {
                    created: 1,
                    matched: 1,
                    updated: 0,
                },
                offerings: CatalogCounts {
                    created: 1,
                    matched: 1,
                    updated: 0,
                },
                packages: CatalogCounts {
                    created: 2,
                    matched: 2,
                    updated: 0,
                },
            },
            customers: CustomerState {
                pass: 1,
                complete: true,
                imported: 14,
                created: 13,
                subscriptions: 9,
                purchases: 2,
                needs_token_refresh: 1,
                pages: 4,
                ..CustomerState::new(1)
            },
            google_without_token: 1,
            problems: vec![
                Problem {
                    kind: ProblemKind::Credentials,
                    message:
                        "Scanner iOS (app_store, com.example.scanner): enter the App Store key."
                            .into(),
                },
                Problem {
                    kind: ProblemKind::Note,
                    message: "a note".into(),
                },
            ],
            state_path: Some("fullrevenue-import-projRC1234.json".into()),
            requested_ids: None,
        }
    }

    #[test]
    fn the_report_reads_like_the_cli() {
        let text = format_report(&report());
        assert!(text.starts_with("Import finished: RevenueCat project projRC1234 -> https://fr.example.com (project proj_1)."));
        assert!(text.contains("  Apps           2 created, 3 already there"));
        assert!(text.contains(
            "  SDK keys       3 kept (existing app builds keep working with FullRevenue)"
        ));
        assert!(text.contains("14 customers imported (13 new, 1 already in FullRevenue)"));
        assert!(text.contains("9 subscriptions, 2 one-time purchases"));
        assert!(text.contains("1 Google Play subscriptions need a purchase token"));
        assert!(
            text.contains("Store credentials to re-enter in FullRevenue (they cannot be exported)")
        );
        assert!(text.ends_with("State: fullrevenue-import-projRC1234.json"));
        let mut dry = report();
        dry.dry_run = true;
        let text = format_report(&dry);
        assert!(text.starts_with("Dry run: nothing was written to FullRevenue."));
        assert!(text.contains("14 customers read"));
        assert!(text.contains("1 Google Play subscriptions have no purchase token"));
    }

    #[test]
    fn verify_reads_like_the_cli_and_lists_differences() {
        let mut r = VerifyReport {
            customers: VerifyCustomers {
                revenuecat: 14,
                fullrevenue: 14,
                checked: 14,
                ..VerifyCustomers::default()
            },
            active_subscriptions: VerifyTotals {
                revenuecat: 8,
                fullrevenue: 8,
            },
            active_entitlements: VerifyTotals {
                revenuecat: 9,
                fullrevenue: 9,
            },
            ..VerifyReport::default()
        };
        assert_eq!(
            format_verify(&r),
            "No differences: 14 customers match.\n\n  Customers             RevenueCat 14, FullRevenue 14 (unique ids)\n  Missing in FullRevenue 0 RevenueCat customers\n  Only in FullRevenue    0 customers RevenueCat does not know (merged or deleted there since the import, or new from live traffic)\n  Active subscriptions  RevenueCat 8, FullRevenue 8\n  Active entitlements   RevenueCat 9, FullRevenue 9"
        );
        r.mismatches.push(Mismatch {
            customer: "u1".into(),
            kind: MismatchKind::EntitlementExpiry,
            detail: "pro expires later".into(),
        });
        r.mismatched_customers = 1;
        let text = format_verify(&r);
        assert!(text.starts_with("Differences found for 1 of 14 customers."));
        assert!(text.contains("  - u1: pro expires later"));
        assert!(text.contains("Re-run the import to pick up purchases made since it ran"));
    }

    #[test]
    fn read_ids_takes_json_arrays_objects_and_lines() {
        assert_eq!(read_ids("[\"a\",\"b\"]").unwrap(), vec!["a", "b"]);
        assert_eq!(
            read_ids("[{\"customer\":\"a\",\"kind\":\"missing_customer\"},{\"id\":\"b\"}]")
                .unwrap(),
            vec!["a", "b"]
        );
        assert_eq!(read_ids("a\n\n b \r\nc\n").unwrap(), vec!["a", "b", "c"]);
        assert_eq!(read_ids("\n").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn read_ids_takes_the_verify_report_and_skips_what_a_reimport_cannot_fix() {
        let text = include_str!("../tests/fixtures/verify-report.json");
        assert_eq!(
            read_ids(text).unwrap(),
            vec![
                "13QLxxxxxxxxxxxxxxxxxxxxxx32",
                "328BE39F-0000-4E84-9D99-000000000000",
                "$RCAnonymousID:00000000000000000000000000000001",
                "late-renewal",
                "renewed-further",
            ]
        );
        let cleaned = text.replace("\"mismatches\": [", "\"mismatches\": [], \"ignored\": [");
        assert!(read_ids(&cleaned).unwrap().is_empty());
    }

    #[test]
    fn read_ids_refuses_broken_json_instead_of_treating_lines_as_ids() {
        assert!(matches!(
            read_ids("{\n  \"customers\": {\n"),
            Err(ReadIdsError::InvalidJson(_))
        ));
        assert!(matches!(
            read_ids("[\n  \"a\",\n"),
            Err(ReadIdsError::InvalidJson(_))
        ));
        assert!(matches!(
            read_ids("{\"customers\": {}}"),
            Err(ReadIdsError::NoMismatches)
        ));
    }

    #[test]
    fn the_verify_report_deserializes_the_cli_shape() {
        let text = include_str!("../tests/fixtures/verify-report.json");
        let report: VerifyReport = serde_json::from_str(text).unwrap();
        assert_eq!(report.customers.not_listed_by_revenue_cat, 65);
        assert_eq!(report.active_entitlements.revenuecat, 115);
        assert_eq!(report.mismatches[3].kind, MismatchKind::ActiveSubscriptions);
        assert!(report.mismatches[6].kind == MismatchKind::EntitlementOnlyInFullrevenue);
        assert_eq!(
            serde_json::to_value(&report.mismatches[0]).unwrap()["kind"],
            "missing_customer"
        );
    }
}
