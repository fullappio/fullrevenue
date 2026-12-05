//! DNS over HTTPS checks for SSO email domains and custom web domains: exact record names and
//! values, TXT chunk joining, CNAME comparison and every error message the API returns.
//! No network: [`support::FakeTransport`] answers the resolver.

mod support;

use fr_ee::sso::domains::{
    CUSTOM_TXT_PREFIX, DOH_URL, DnsRecordType, DomainError, SsoDomainCheck, SsoDomainRow,
    TXT_PREFIX, apply_verification, check_sso_domain, claim_state, custom_txt_name,
    custom_txt_value, domain_shape, domain_token, lookup, norm_domain, prepare_domain, txt_name,
    txt_value, valid_domain, verify_custom_domain, verify_response,
};
use fr_ee::sso::http::HttpResponse;
use serde_json::{Value, json};
use support::{FakeTransport, block_on};

fn doh_url(name: &str, record_type: &str) -> String {
    let mut url = url::Url::parse(DOH_URL).unwrap();
    url.query_pairs_mut()
        .append_pair("name", name)
        .append_pair("type", record_type);
    url.to_string()
}

fn answer(records: &[(u16, &str)]) -> HttpResponse {
    let answers: Vec<Value> = records
        .iter()
        .map(|(record_type, data)| {
            json!({
                "name": "acme.test",
                "type": record_type,
                "TTL": 60,
                "data": data,
            })
        })
        .collect();
    HttpResponse::json(200, &json!({ "Status": 0, "Answer": answers }))
}

#[test]
fn lookup_queries_doh_and_keeps_only_the_requested_type() {
    let http = FakeTransport::default();
    let name = txt_name("acme.test");
    let url = doh_url(&name, "TXT");
    http.route(
        "GET",
        &url,
        answer(&[
            (16, "\"fullrevenue-sso-verification=abc\""),
            (16, "\"part1\" \"part2\""),
            (16, "\"part1\"\"part2\""),
            (5, "ignored.example"),
            (1, "192.0.2.1"),
        ]),
    );
    let found = block_on(lookup(&http, &name, DnsRecordType::Txt)).expect("lookup");
    assert_eq!(
        found,
        vec![
            "fullrevenue-sso-verification=abc".to_owned(),
            "part1part2".to_owned(),
            "part1part2".to_owned(),
        ]
    );
    let call = &http.calls()[0];
    assert_eq!(call.url, url);
    assert_eq!(call.header("accept"), Some("application/dns-json"));
}

#[test]
fn check_sso_domain_accepts_the_published_record() {
    let http = FakeTransport::default();
    let domain = "acme.test";
    let token = domain_token("org_1", domain);
    let name = txt_name(domain);
    let want = txt_value(&token);
    http.route(
        "GET",
        &doh_url(&name, "TXT"),
        answer(&[(16, &format!("\"{want}\""))]),
    );
    let check = block_on(check_sso_domain(&http, domain, &token));
    assert_eq!(
        check,
        SsoDomainCheck {
            found: vec![want],
            error: None,
        }
    );
}

#[test]
fn check_sso_domain_reports_the_exact_record_and_what_was_found() {
    let http = FakeTransport::default();
    let domain = "acme.test";
    let name = txt_name(domain);
    let url = doh_url(&name, "TXT");

    http.route(
        "GET",
        &url,
        answer(&[(16, "\"fullrevenue-sso-verification=wrong\"")]),
    );
    let check = block_on(check_sso_domain(&http, domain, "abc123"));
    assert_eq!(
        check.error.as_deref(),
        Some(
            "The TXT record _fullrevenue-sso.acme.test must be \"fullrevenue-sso-verification=abc123\"; it is \"fullrevenue-sso-verification=wrong\". DNS changes can take a few minutes."
        )
    );

    http.route(
        "GET",
        &url,
        HttpResponse::json(200, &json!({ "Status": 3 })),
    );
    let check = block_on(check_sso_domain(&http, domain, "abc123"));
    assert_eq!(
        check.error.as_deref(),
        Some(
            "The TXT record _fullrevenue-sso.acme.test must be \"fullrevenue-sso-verification=abc123\" and was not found. DNS changes can take a few minutes."
        )
    );
    assert!(check.found.is_empty());

    http.route("GET", &url, HttpResponse::new(500, b"down".to_vec()));
    let check = block_on(check_sso_domain(&http, domain, "abc123"));
    assert_eq!(
        check.error.as_deref(),
        Some("DNS could not be checked: The DNS resolver answered 500. Try again in a minute.")
    );

    http.clear();
    let check = block_on(check_sso_domain(&http, domain, "abc123"));
    assert!(
        check
            .error
            .as_deref()
            .unwrap()
            .starts_with("DNS could not be checked: The DNS resolver could not be reached: unexpected request: GET "),
        "{:?}",
        check.error
    );
}

#[test]
fn verification_updates_the_row_without_unverifying_it() {
    let row = SsoDomainRow {
        domain: "acme.test".to_owned(),
        org_id: "org_1".to_owned(),
        token: "abc123".to_owned(),
        verified_at: None,
        last_checked_at: None,
        last_error: None,
        created_at: 1_700_000_000_000,
    };
    let success = SsoDomainCheck {
        found: vec![txt_value("abc123")],
        error: None,
    };
    let verification = apply_verification(&row, 1_800_000_000_000, success);
    assert!(verification.newly_verified);
    assert_eq!(verification.verified_at, Some(1_800_000_000_000));
    let response = verify_response(&row, &verification);
    assert!(response.domain.verified);
    assert_eq!(response.found.txt, vec![txt_value("abc123")]);
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["object"], "sso_domain");
    assert_eq!(json["txt_record"]["name"], "_fullrevenue-sso.acme.test");
    assert_eq!(
        json["txt_record"]["value"],
        "fullrevenue-sso-verification=abc123"
    );

    let verified = SsoDomainRow {
        verified_at: Some(1_700_000_500_000),
        ..row
    };
    let failure = SsoDomainCheck {
        found: Vec::new(),
        error: Some("DNS could not be checked. Try again in a minute.".to_owned()),
    };
    let verification = apply_verification(&verified, 1_800_000_000_000, failure);
    assert!(!verification.newly_verified);
    assert_eq!(verification.verified_at, Some(1_700_000_500_000));
    assert_eq!(verification.last_checked_at, 1_800_000_000_000);
    assert!(verification.last_error.is_some());
}

#[test]
fn domain_input_rules_and_record_names() {
    assert_eq!(norm_domain("  ACME.Test. "), "acme.test");
    assert!(valid_domain("acme.test"));
    assert!(!valid_domain("ac me.test"));
    assert!(!valid_domain("gmail.com "));
    assert_eq!(
        prepare_domain("org_1", "gmail.com"),
        Err(DomainError::PublicEmailProvider("gmail.com".to_owned()))
    );
    assert_eq!(
        prepare_domain("org_1", "nope"),
        Err(DomainError::InvalidDomain)
    );
    let new = prepare_domain("org_1", "ACME.test.").expect("domain");
    assert_eq!(new.domain, "acme.test");
    assert_eq!(new.token, domain_token("org_1", "acme.test"));
    assert_eq!(txt_name("acme.test"), "_fullrevenue-sso.acme.test");
    assert_eq!(txt_value("t"), format!("{TXT_PREFIX}t"));
    assert_eq!(
        custom_txt_name("pay.acme.test"),
        "_fullrevenue.pay.acme.test"
    );
    assert_eq!(custom_txt_value("t"), format!("{CUSTOM_TXT_PREFIX}t"));
}

#[test]
fn claims_only_block_when_verified() {
    assert_eq!(
        claim_state(Some("org_2"), true, "org_1"),
        fr_ee::sso::domains::DomainClaim::OtherVerified
    );
    assert_eq!(
        claim_state(Some("org_2"), false, "org_1"),
        fr_ee::sso::domains::DomainClaim::OtherUnverified
    );
}

#[test]
fn custom_domain_needs_the_txt_record_and_the_cname() {
    let http = FakeTransport::default();
    let domain = "pay.acme.test";
    let token = "t0k";
    let target = "domains.vocostar.com";
    let txt_url = doh_url(&custom_txt_name(domain), "TXT");
    let cname_url = doh_url(domain, "CNAME");
    http.route(
        "GET",
        &txt_url,
        answer(&[(16, "\"fullrevenue-verify=t0k\"")]),
    );
    http.route("GET", &cname_url, answer(&[(5, "Domains.Vocostar.Com.")]));
    let check = block_on(verify_custom_domain(&http, Some(domain), token, target));
    assert_eq!(
        check,
        fr_ee::sso::domains::CustomDomainCheck {
            ok: true,
            error: None,
            cname: vec!["Domains.Vocostar.Com.".to_owned()],
            txt: vec!["fullrevenue-verify=t0k".to_owned()],
        }
    );
}

#[test]
fn custom_domain_errors_name_the_missing_record() {
    let http = FakeTransport::default();
    let domain = "pay.acme.test";
    let target = "domains.vocostar.com";
    let txt_url = doh_url(&custom_txt_name(domain), "TXT");
    let cname_url = doh_url(domain, "CNAME");

    http.route(
        "GET",
        &txt_url,
        answer(&[(16, "\"fullrevenue-verify=wrong\"")]),
    );
    http.route("GET", &cname_url, answer(&[(5, "domains.vocostar.com")]));
    let check = block_on(verify_custom_domain(&http, Some(domain), "t0k", target));
    assert!(!check.ok);
    assert_eq!(
        check.error.as_deref(),
        Some(
            "The TXT record _fullrevenue.pay.acme.test must be \"fullrevenue-verify=t0k\"; it is \"fullrevenue-verify=wrong\". DNS changes can take a few minutes."
        )
    );
    assert_eq!(check.cname, vec!["domains.vocostar.com".to_owned()]);

    http.route(
        "GET",
        &txt_url,
        answer(&[(16, "\"fullrevenue-verify=t0k\"")]),
    );
    http.route("GET", &cname_url, answer(&[(5, "other.example")]));
    let check = block_on(verify_custom_domain(&http, Some(domain), "t0k", target));
    assert_eq!(
        check.error.as_deref(),
        Some(
            "pay.acme.test must be a CNAME to domains.vocostar.com; it points to other.example. Use a subdomain such as pay.yourapp.com."
        )
    );

    http.route("GET", &cname_url, answer(&[]));
    let check = block_on(verify_custom_domain(&http, Some(domain), "t0k", target));
    assert_eq!(
        check.error.as_deref(),
        Some(
            "pay.acme.test must be a CNAME to domains.vocostar.com and no CNAME was found. Use a subdomain such as pay.yourapp.com."
        )
    );

    let check = block_on(verify_custom_domain(&http, None, "t0k", target));
    assert_eq!(
        check,
        fr_ee::sso::domains::CustomDomainCheck {
            ok: false,
            error: Some("No custom domain is set.".to_owned()),
            cname: Vec::new(),
            txt: Vec::new(),
        }
    );

    http.route("GET", &txt_url, HttpResponse::new(500, Vec::new()));
    let check = block_on(verify_custom_domain(&http, Some(domain), "t0k", target));
    assert!(!check.ok);
    assert!(
        check
            .error
            .as_deref()
            .unwrap()
            .starts_with("DNS could not be checked: The DNS resolver answered 500."),
        "{:?}",
        check.error
    );
    assert!(check.cname.is_empty() && check.txt.is_empty());
}

#[test]
fn shape_marks_a_domain_verified_only_with_a_timestamp() {
    let unverified = SsoDomainRow {
        domain: "acme.test".to_owned(),
        org_id: "org_1".to_owned(),
        token: "t".to_owned(),
        verified_at: None,
        last_checked_at: Some(1),
        last_error: Some("no record".to_owned()),
        created_at: 2,
    };
    let shape = domain_shape(&unverified);
    assert!(!shape.verified);
    assert_eq!(shape.last_checked_at, Some(1));
    assert_eq!(shape.last_error.as_deref(), Some("no record"));
}
