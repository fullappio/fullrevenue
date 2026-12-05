//! The API v2 web domain writes: `PUT …/web_domain` (slug and custom domain) and
//! `POST …/web_domain/actions/verify` (DNS over HTTPS), plus nothing else: `GET …/web_domain` is
//! served by [`crate::web`].
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/web.ts` (`domainShape`, the `DomainIn` schema and the three handlers);
//! - `apps/server/src/services/web/domains.ts` (`DOMAIN`, `slugTaken`, `verifyDomain`, `doh`).
//!
//! Wire rules kept exactly:
//! - `DomainIn` is strict; a slug is trimmed, lower-cased, 3–40 characters of `[a-z0-9-]` that start
//!   and end alphanumeric and are not reserved; a custom domain is trimmed, lower-cased and must
//!   look like a hostname;
//! - a slug another project holds is a 409 naming `slug`; another project's verified domain (or a
//!   Verified Metrics page's) is a 409 naming `custom_domain`, and a domain the server itself serves
//!   (the pay base, the dashboard, the API or anything under `vocostar.com`) is a 400;
//! - a domain change resets the check (`status: pending|none`, `verified_at`, `checked_at`, `error`)
//!   and mints a new verification token;
//! - `verify` needs a custom domain (400), is rate limited to six checks a minute (429,
//!   retryable), and answers the domain document plus `found: {cname, txt}`; a domain another
//!   project verified in the meantime is a failed check, never a second verified row.
//!
//! Cloudflare for SaaS (`deps.cloudflareSaas`): when the deployment injects a
//! [`crate::cloudflare::CloudflareGateway`], setting a custom domain adds its custom hostname (so
//! Cloudflare issues the DV certificate the moment the CNAME resolves), Verify re-reads the SSL
//! status, and clearing or replacing the domain removes the hostname. A deployment without the
//! zone token keeps the manual certificate step `docs/cloud.md` documents: the `cloud_note` of
//! [`crate::web`]'s domain document says so. A Cloudflare failure never fails the dashboard write:
//! the DNS check is the source of truth, and a certificate that cannot be requested is logged and
//! retried on the next Verify.
//!
//! The custom hostname id and the certificate stage are internal columns of `web_domains`
//! (`domain_hostname_id`, `domain_ssl_status`): a create stores both, Verify refreshes the stage,
//! and a failed check, a cleared domain or a replaced one clears them. They never appear in the
//! `domain_shape` document the dashboard reads.
//!
//! Known gaps versus the TypeScript (recorded in the block report): the per-host cache
//! (`projectForHost`/`forgetHost`) is not ported, so there is nothing to invalidate here; the DNS
//! check reuses the single sign-on transport (the only outbound HTTP seam on [`AppState`]).

use std::sync::LazyLock;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{post, put};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::{Value, json};

use crate::AppState;
use crate::v2::{self, V2Error, authorize, database, request_now, zod_issue};
use crate::web::{
    check_unknown, cname_target, domain_of, domain_shape, pay_base_of, string_member, txt_name,
    txt_value,
};

/// The routes this module owns (merged by [`crate::catalog::routes`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/web_domain", put(domain_update))
        .route(
            "/v2/projects/{project_id}/web_domain/actions/verify",
            post(domain_verify),
        )
}

const APPS_READ_WRITE: &str = "project_configuration:apps:read_write";

/// `DOMAIN`: `^(?=.{4,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$`.
static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$").expect("domain pattern")
});

/// `DOMAIN`'s lookahead: 4 to 253 characters.
fn domain_length_ok(domain: &str) -> bool {
    let len = v2::utf16_len(domain);
    (4..=253).contains(&len)
}

/// `new URL(url).hostname`, `None` when JavaScript would throw.
fn hostname_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// `verifiedElsewhere`: another project's verified web domain, or a Verified Metrics page (any
/// project's) that holds the domain.
async fn verified_elsewhere(
    client: &fr_db::Client,
    domain: &str,
    project_id: &str,
) -> Result<bool, V2Error> {
    Ok(fr_db::settings::verified_domain_taken(client, domain, project_id).await?)
}

/// The parsed `DomainIn` body.
struct DomainIn {
    slug: Option<String>,
    custom_domain: Option<Option<String>>,
}

fn parse_domain(value: &Value) -> Result<DomainIn, V2Error> {
    let Value::Object(object) = value else {
        return Err(zod_issue(
            "",
            format!("Expected object, received {}", v2::zod_type(value)),
        ));
    };
    let slug = match string_member(object, "slug", "")? {
        None => None,
        Some(text) => Some(crate::web::parse_slug_value(&text, "slug")?),
    };
    let custom_domain = match object.get("custom_domain") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(text)) => {
            let text = text.trim().to_lowercase();
            if !domain_length_ok(&text) || !DOMAIN.is_match(&text) {
                return Err(zod_issue(
                    "custom_domain",
                    "must be a domain such as pay.yourapp.com",
                ));
            }
            Some(Some(text))
        }
        Some(other) => {
            return Err(zod_issue(
                "custom_domain",
                format!("Expected string, received {}", v2::zod_type(other)),
            ));
        }
    };
    check_unknown(object, &["slug", "custom_domain"], "")?;
    Ok(DomainIn {
        slug,
        custom_domain,
    })
}

async fn domain_update(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match domain_update_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn domain_update_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, APPS_READ_WRITE).await?;
    let parsed = parse_domain(&v2::read_json(body)?)?;
    let domain = domain_of(&client, project_id, request_now(state)).await?;
    let origin = crate::offerings::request_origin(headers, uri);
    let pay_base = pay_base_of(state.pay_url(), &origin);
    let mut slug = None;
    if let Some(found) = parsed.slug
        && found != domain.slug
    {
        if fr_db::catalog_write::web_slug_taken(&client, &found, project_id).await? {
            return Err(V2Error {
                status: StatusCode::CONFLICT,
                kind: "resource_already_exists",
                message: "This address is taken. Pick another.".to_owned(),
                param: Some("slug".to_owned()),
                retryable: false,
            });
        }
        slug = Some(found);
    }
    let mut custom_domain = None;
    let mut status = None;
    let mut token = None;
    if let Some(found) = &parsed.custom_domain
        && *found != domain.custom_domain
    {
        if let Some(found) = found {
            let known: Vec<String> = [Some(pay_base.as_str()), state.public_url(), state.api_url()]
                .into_iter()
                .flatten()
                .filter_map(hostname_of)
                .collect();
            if known.iter().any(|host| host == found)
                || found == "vocostar.com"
                || found.ends_with(".vocostar.com")
            {
                return Err(V2Error::param(
                    "Use a domain you own, such as pay.yourapp.com.",
                    "custom_domain",
                ));
            }
            // Only a verified claim blocks: anyone can type a domain, only its owner can add the TXT
            // record.
            if verified_elsewhere(&client, found, project_id).await? {
                return Err(V2Error {
                    status: StatusCode::CONFLICT,
                    kind: "resource_already_exists",
                    message: "This domain is used by another project.".to_owned(),
                    param: Some("custom_domain".to_owned()),
                    retryable: false,
                });
            }
        }
        custom_domain = Some(found.clone());
        status = Some(if found.is_some() { "pending" } else { "none" });
        token = Some(crate::web::random_suffix(24)?);
    }
    let row = fr_db::catalog_write::update_web_domain(
        &client,
        project_id,
        &fr_db::catalog_write::DomainFields {
            slug: slug.as_deref(),
            custom_domain: custom_domain.as_ref().map(|domain| domain.as_deref()),
            status,
            verification_token: token.as_deref(),
        },
    )
    .await?
    .ok_or_else(|| v2::not_found("Web domain"))?;
    // Cloudflare for SaaS: the certificate follows the domain. Removing or replacing a domain drops
    // its hostname first, so its traffic stops reaching this server; a new domain is added now, so
    // the certificate is ready when the CNAME resolves. The id and the certificate stage are kept
    // on the row for Verify; a write that changed the domain already cleared them.
    if let Some(found) = &custom_domain
        && let Some(gateway) = state.cloudflare_gateway()
    {
        if let Some(old) = domain.custom_domain.as_deref()
            && Some(old) != found.as_deref()
        {
            remove_hostname(gateway.as_ref(), old).await;
            remember_hostname(&client, project_id, None).await?;
        }
        if let Some(new) = found.as_deref()
            && let Some(custom) = sync_hostname(gateway.as_ref(), new).await
        {
            remember_hostname(&client, project_id, Some(&custom)).await?;
        }
    }
    drop(client);
    Ok(domain_shape(state, &pay_base, &row))
}

/// Add (or find) a custom hostname so Cloudflare can issue its certificate. Failure is logged, never
/// returned: the DNS check stays the source of truth and the next Verify retries.
async fn sync_hostname(
    gateway: &dyn crate::cloudflare::CloudflareGateway,
    hostname: &str,
) -> Option<crate::cloudflare::CustomHostname> {
    match gateway.create_custom_hostname(hostname).await {
        Ok(custom) => {
            eprintln!(
                "web_domain: Cloudflare custom hostname {} for {hostname} is {} (certificate {})",
                custom.id,
                custom.status,
                custom.certificate_status()
            );
            Some(custom)
        }
        Err(error) => {
            eprintln!(
                "web_domain: the Cloudflare custom hostname for {hostname} could not be \
                 requested: {error}"
            );
            None
        }
    }
}

/// Verify's certificate read (`project-settings.ts`): the stored hostname by its id (one call), or,
/// without a stored id or when Cloudflare no longer has it (404), `ensureCustomHostname` (find by
/// name, add when missing).
async fn refresh_hostname(
    gateway: &dyn crate::cloudflare::CloudflareGateway,
    stored_id: Option<&str>,
    hostname: &str,
) -> Result<crate::cloudflare::CustomHostname, crate::cloudflare::CloudflareError> {
    if let Some(id) = stored_id.filter(|id| !id.is_empty()) {
        match gateway.get_custom_hostname_by_id(id).await {
            Err(error) if error.status == 404 => {}
            other => return other,
        }
    }
    gateway.create_custom_hostname(hostname).await
}

/// Stores what Cloudflare answered about the domain's certificate (`None` clears both columns). The
/// document the dashboard reads never shows these fields; they exist so Verify can re-read the
/// certificate by id and show its stage.
async fn remember_hostname(
    client: &fr_db::Client,
    project_id: &str,
    custom: Option<&crate::cloudflare::CustomHostname>,
) -> Result<(), V2Error> {
    let (id, status) = match custom {
        Some(custom) => (Some(custom.id.as_str()), Some(custom.certificate_status())),
        None => (None, None),
    };
    fr_db::catalog_write::set_web_domain_hostname(client, project_id, id, status).await?;
    Ok(())
}

/// Remove a custom hostname (and its certificate). A failure is logged: the next Verify of the new
/// domain is not blocked by it, which matters when Cloudflare is briefly unreachable.
async fn remove_hostname(gateway: &dyn crate::cloudflare::CloudflareGateway, hostname: &str) {
    if let Err(error) = gateway.delete_custom_hostname(hostname).await {
        eprintln!(
            "web_domain: the Cloudflare custom hostname for {hostname} could not be removed: {error}"
        );
    }
}

/// One DNS answer set (`doh` in `services/web/domains.ts`).
async fn dns_records(state: &AppState, name: &str, kind: &str) -> Result<Vec<String>, String> {
    let transport = state
        .sso_transport()
        .ok_or_else(|| "no DNS transport configured".to_owned())?;
    let request = crate::SsoHttpRequest::get(format!(
        "https://cloudflare-dns.com/dns-query?name={}&type={}",
        v2::encode_uri_component(name),
        kind
    ))
    .with_header("accept", "application/dns-json");
    let response = transport.send(request).await?;
    if response.status != 200 {
        return Err(format!("The DNS resolver answered {}.", response.status));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| "The DNS resolver answered an unreadable document.".to_owned())?;
    let code = if kind == "CNAME" { 5 } else { 16 };
    Ok(value
        .get("Answer")
        .and_then(Value::as_array)
        .map(|answers| {
            answers
                .iter()
                .filter(|answer| answer.get("type").and_then(Value::as_u64) == Some(code))
                .filter_map(|answer| answer.get("data").and_then(Value::as_str))
                .map(|data| data.replace('"', "").trim().to_owned())
                .collect()
        })
        .unwrap_or_default())
}

struct Verification {
    ok: bool,
    error: Option<String>,
    cname: Vec<String>,
    txt: Vec<String>,
}

/// `verifyDomain`: the TXT record proves ownership, the CNAME carries traffic.
async fn verify_domain(
    state: &AppState,
    domain: &fr_db::web::WebDomainRow,
    target: &str,
) -> Verification {
    let Some(custom) = domain.custom_domain.as_deref() else {
        return Verification {
            ok: false,
            error: Some("No custom domain is set.".to_owned()),
            cname: Vec::new(),
            txt: Vec::new(),
        };
    };
    let (cname, txt) = match (
        dns_records(state, custom, "CNAME").await,
        dns_records(state, &txt_name(custom), "TXT").await,
    ) {
        (Ok(cname), Ok(txt)) => (cname, txt),
        (Err(error), _) | (_, Err(error)) => {
            return Verification {
                ok: false,
                error: Some(format!(
                    "DNS could not be checked: {error} Try again in a minute."
                )),
                cname: Vec::new(),
                txt: Vec::new(),
            };
        }
    };
    let want = txt_value(&domain.verification_token);
    if !txt.contains(&want) {
        return Verification {
            ok: false,
            error: Some(format!(
                "The TXT record {} must be \"{want}\"{}.",
                txt_name(custom),
                if txt.is_empty() {
                    " and was not found".to_owned()
                } else {
                    format!(
                        "; it is {}",
                        txt.iter()
                            .map(|value| format!("\"{value}\""))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            )),
            cname,
            txt,
        };
    }
    let hosts: Vec<String> = cname
        .iter()
        .map(|host| host.to_lowercase().trim_end_matches('.').to_owned())
        .collect();
    if !hosts.iter().any(|host| host == target) {
        return Verification {
            ok: false,
            error: Some(format!(
                "{custom} must be a CNAME to {target}{}. Use a subdomain such as pay.yourapp.com.",
                if hosts.is_empty() {
                    " and no CNAME was found".to_owned()
                } else {
                    format!("; it points to {}", hosts.join(", "))
                }
            )),
            cname,
            txt,
        };
    }
    Verification {
        ok: true,
        error: None,
        cname,
        txt,
    }
}

async fn domain_verify(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match domain_verify_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn domain_verify_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, APPS_READ_WRITE).await?;
    let domain = domain_of(&client, project_id, request_now(state)).await?;
    if domain.custom_domain.is_none() {
        return Err(V2Error::param(
            "Set a custom domain first.",
            "custom_domain",
        ));
    }
    let now = request_now(state);
    if !fr_db::rate_limit::hit(
        &client,
        &format!("web-domain-verify:{project_id}"),
        6,
        60_000,
        now,
    )
    .await?
    {
        return Err(V2Error {
            status: StatusCode::TOO_MANY_REQUESTS,
            kind: "rate_limit_error",
            message: "Wait a minute before checking again.".to_owned(),
            param: None,
            retryable: true,
        });
    }
    let origin = crate::offerings::request_origin(headers, uri);
    let pay_base = pay_base_of(state.pay_url(), &origin);
    let target = cname_target(state.custom_domain_target(), &pay_base);
    let verification = verify_domain(state, &domain, &target).await;
    let custom = domain.custom_domain.clone().unwrap_or_default();
    let taken = verification.ok && verified_elsewhere(&client, &custom, project_id).await?;
    let ok = verification.ok && !taken;
    let error = if taken {
        Some("This domain is verified by another project.".to_owned())
    } else {
        verification.error.clone()
    };
    let status = if ok { "verified" } else { "failed" };
    let verified_at = if ok {
        Some(domain.verified_at.unwrap_or(now))
    } else {
        None
    };
    let row = match fr_db::catalog_write::set_web_domain_check(
        &client,
        project_id,
        status,
        verified_at,
        now,
        error.as_deref(),
    )
    .await
    {
        Ok(row) => row,
        Err(error) => {
            // Another project verified the same domain at the same moment (the unique index on
            // verified domains).
            if !ok || !is_unique_violation(&error) {
                return Err(error.into());
            }
            fr_db::catalog_write::set_web_domain_check(
                &client,
                project_id,
                "failed",
                None,
                now,
                Some("This domain is verified by another project."),
            )
            .await?
        }
    };
    let row = row.ok_or_else(|| v2::not_found("Web domain"))?;
    // The certificate: a verified domain gets its custom hostname (idempotent), and one that no
    // longer proves itself loses it, so Cloudflare stops serving traffic for it. Both are
    // best-effort: the DNS answer above is what the route reports. The row keeps the id and the
    // stage Verify just read, so the dashboard's next read does not need Cloudflare.
    if let Some(gateway) = state.cloudflare_gateway() {
        if ok {
            match refresh_hostname(
                gateway.as_ref(),
                domain.domain_hostname_id.as_deref(),
                &custom,
            )
            .await
            {
                Ok(found) => {
                    eprintln!(
                        "web_domain: Cloudflare custom hostname {} for {custom}: {} (certificate {}){}",
                        found.id,
                        found.status,
                        found.certificate_status(),
                        found
                            .error
                            .as_deref()
                            .map(|error| format!("; {error}"))
                            .unwrap_or_default()
                    );
                    remember_hostname(&client, project_id, Some(&found)).await?;
                }
                Err(error) => {
                    eprintln!(
                        "web_domain: the Cloudflare custom hostname for {custom} could not be read: {error}"
                    );
                }
            }
        } else if domain.custom_domain.is_some() {
            remove_hostname(gateway.as_ref(), &custom).await;
            remember_hostname(&client, project_id, None).await?;
        }
    }
    drop(client);
    let mut body = domain_shape(state, &pay_base, &row);
    body["found"] = json!({
        "cname": verification.cname,
        "txt": verification.txt,
    });
    Ok(body)
}

fn is_unique_violation(error: &fr_db::models::QueryError) -> bool {
    fr_db::models::is_unique_violation(error)
}

/// The check time in milliseconds, as the TypeScript's `Date`.
#[allow(dead_code)]
fn millis(value: Option<DateTime<Utc>>) -> Value {
    match value {
        Some(value) => json!(value.timestamp_millis()),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use crate::cloudflare::{
        CloudflareError, CloudflareFailureKind, CloudflareFuture, CloudflareGateway, CustomHostname,
    };

    /// A gateway with canned answers that records every call.
    struct FakeGateway {
        calls: Mutex<Vec<String>>,
        hostname: CustomHostname,
        failure: Option<CloudflareError>,
    }

    impl FakeGateway {
        fn new(ssl: &str) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                hostname: CustomHostname {
                    id: "cf_123".to_owned(),
                    hostname: "pay.example.com".to_owned(),
                    status: "active".to_owned(),
                    ssl_status: Some(ssl.to_owned()),
                    error: None,
                },
                failure: None,
            }
        }

        fn failing(error: CloudflareError) -> Self {
            let mut gateway = Self::new("active");
            gateway.failure = Some(error);
            gateway
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn answer(&self) -> Result<CustomHostname, CloudflareError> {
            match &self.failure {
                Some(error) => Err(error.clone()),
                None => Ok(self.hostname.clone()),
            }
        }
    }

    impl CloudflareGateway for FakeGateway {
        fn create_custom_hostname<'a>(
            &'a self,
            hostname: &'a str,
        ) -> CloudflareFuture<'a, CustomHostname> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("create:{hostname}"));
            Box::pin(async move { self.answer() })
        }

        fn get_custom_hostname<'a>(
            &'a self,
            hostname: &'a str,
        ) -> CloudflareFuture<'a, CustomHostname> {
            self.calls.lock().unwrap().push(format!("get:{hostname}"));
            Box::pin(async move { self.answer() })
        }

        fn get_custom_hostname_by_id<'a>(
            &'a self,
            id: &'a str,
        ) -> CloudflareFuture<'a, CustomHostname> {
            self.calls.lock().unwrap().push(format!("get_id:{id}"));
            Box::pin(async move {
                if id == "cf_gone" {
                    return Err(CloudflareError::classify(404, "not found"));
                }
                self.answer()
            })
        }

        fn delete_custom_hostname<'a>(&'a self, hostname: &'a str) -> CloudflareFuture<'a, ()> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("delete:{hostname}"));
            Box::pin(async move { self.answer().map(|_| ()) })
        }

        fn verify<'a>(&'a self) -> CloudflareFuture<'a, ()> {
            self.calls.lock().unwrap().push("verify".to_owned());
            Box::pin(async move { self.answer().map(|_| ()) })
        }
    }

    #[tokio::test]
    async fn a_domain_adds_its_custom_hostname_and_keeps_the_id() {
        let gateway = FakeGateway::new("pending_validation");
        let created = sync_hostname(&gateway, "pay.example.com")
            .await
            .expect("the fake answers");
        assert_eq!(created.id, "cf_123");
        assert_eq!(created.certificate_status(), "pending");
        assert_eq!(gateway.calls(), ["create:pay.example.com"]);
    }

    #[tokio::test]
    async fn verify_reads_the_ssl_status_and_maps_it() {
        let gateway = FakeGateway::new("active");
        let found = gateway
            .get_custom_hostname("pay.example.com")
            .await
            .expect("the fake answers");
        assert_eq!(found.certificate_status(), "active");
        assert_eq!(gateway.calls(), ["get:pay.example.com"]);
    }

    #[tokio::test]
    async fn verify_reads_a_stored_hostname_by_id_and_re_adds_a_removed_one() {
        let gateway = FakeGateway::new("active");
        let found = refresh_hostname(&gateway, Some("cf_123"), "pay.example.com")
            .await
            .expect("the fake answers");
        assert_eq!(found.id, "cf_123");
        assert_eq!(gateway.calls(), ["get_id:cf_123"], "one call, by id");

        let gateway = FakeGateway::new("active");
        refresh_hostname(&gateway, Some("cf_gone"), "pay.example.com")
            .await
            .expect("re-added");
        assert_eq!(
            gateway.calls(),
            ["get_id:cf_gone", "create:pay.example.com"],
            "removed in Cloudflare since: added again"
        );

        let gateway = FakeGateway::new("active");
        refresh_hostname(&gateway, None, "pay.example.com")
            .await
            .expect("added");
        assert_eq!(gateway.calls(), ["create:pay.example.com"]);

        let gateway = FakeGateway::failing(CloudflareError::classify(429, "slow down"));
        assert!(
            refresh_hostname(&gateway, Some("cf_123"), "pay.example.com")
                .await
                .is_err()
        );
        assert_eq!(gateway.calls(), ["get_id:cf_123"], "a 429 is not a removal");
    }

    #[tokio::test]
    async fn a_cleared_domain_removes_its_hostname() {
        let gateway = FakeGateway::new("active");
        remove_hostname(&gateway, "pay.example.com").await;
        assert_eq!(gateway.calls(), ["delete:pay.example.com"]);
    }

    #[tokio::test]
    async fn cloudflare_failures_never_fail_the_write() {
        for (status, kind) in [
            (409, CloudflareFailureKind::InUse),
            (401, CloudflareFailureKind::Credentials),
            (429, CloudflareFailureKind::Transient),
        ] {
            let gateway = FakeGateway::failing(CloudflareError::classify(status, "nope"));
            assert_eq!(gateway.failure.as_ref().map(|error| error.kind), Some(kind));
            // Both helpers swallow the error: the DNS check is what the dashboard write reports.
            assert!(sync_hostname(&gateway, "pay.example.com").await.is_none());
            remove_hostname(&gateway, "pay.example.com").await;
            assert_eq!(gateway.calls().len(), 2);
        }
    }

    #[tokio::test]
    async fn no_gateway_means_the_manual_certificate_step() {
        // The route only calls a gateway when the deployment injected one; this pins the seam's
        // absence to the documented DNS-only behaviour (the `cloud_note` of `domain_shape`).
        let state = AppState::with_clock("sqlite://example.db", Utc::now());
        assert!(state.cloudflare_gateway().is_none());
    }

    #[test]
    fn domain_body_matches_zod() {
        let error = |value: Value| parse_domain(&value).err().map(|error| error.message);
        assert_eq!(
            error(json!([])),
            Some("Expected object, received array".to_owned())
        );
        assert_eq!(
            error(json!({"slug": "Pa"})),
            Some(
                "slug: must be 3-40 lower-case letters, digits or -, starting and ending with a \
                 letter or digit"
                    .to_owned()
            )
        );
        assert_eq!(
            error(json!({"slug": "pay"})),
            Some("slug: is reserved".to_owned())
        );
        assert_eq!(
            error(json!({"custom_domain": "not a domain"})),
            Some("custom_domain: must be a domain such as pay.yourapp.com".to_owned())
        );
        assert_eq!(
            error(json!({"extra": true})),
            Some("Unrecognized key(s) in object: 'extra'".to_owned())
        );
        let parsed = parse_domain(&json!({"slug": " Shop ", "custom_domain": " Pay.Example.com "}))
            .expect("valid");
        assert_eq!(parsed.slug.as_deref(), Some("shop"));
        assert_eq!(
            parsed.custom_domain.flatten().as_deref(),
            Some("pay.example.com")
        );
        assert_eq!(
            parse_domain(&json!({"custom_domain": null}))
                .unwrap()
                .custom_domain,
            Some(None)
        );
    }

    /// The certificate facts persist across requests: create stores the hostname id and the stage,
    /// Verify refreshes the stage from Cloudflare, and clearing or failing the domain drops both.
    #[cfg(not(target_arch = "wasm32"))]
    mod persistence {
        use super::*;
        use chrono::TimeZone;
        use fr_db::Executor;

        async fn database() -> fr_db::Client {
            let client = fr_db::open_sqlite_memory().expect("open an in-memory database");
            fr_db::migrations_sqlite::apply(&client, false)
                .await
                .expect("apply the SQLite schema");
            client
                .execute(
                    "insert into projects (id, name) values ('proj_web', 'Shop')",
                    &[],
                )
                .await
                .expect("insert the project");
            client
                .execute(
                    "insert into web_domains (project_id, slug, verification_token, status, \
                     created_at) values ('proj_web', 'shop', 'tok', 'pending', \
                     '2026-09-01T00:00:00Z')",
                    &[],
                )
                .await
                .expect("insert the web domain");
            client
        }

        async fn row(client: &fr_db::Client) -> fr_db::web::WebDomainRow {
            fr_db::web::web_domain(client, "proj_web")
                .await
                .expect("read the row")
                .expect("the row exists")
        }

        #[tokio::test]
        async fn a_hostname_is_stored_on_create_refreshed_on_verify_and_cleared_on_delete() {
            let client = database().await;
            let now = Utc.with_ymd_and_hms(2026, 9, 1, 3, 0, 0).unwrap();

            // Create: the route asks Cloudflare for the hostname, then keeps its id and stage.
            let gateway = FakeGateway::new("pending_validation");
            let created = sync_hostname(&gateway, "pay.example.com")
                .await
                .expect("Cloudflare answers");
            remember_hostname(&client, "proj_web", Some(&created))
                .await
                .expect("stored");
            let stored = row(&client).await;
            assert_eq!(stored.domain_hostname_id.as_deref(), Some("cf_123"));
            assert_eq!(stored.domain_ssl_status.as_deref(), Some("pending"));

            // Verify: the certificate is now active and the same id is kept.
            let gateway = FakeGateway::new("active");
            let found = gateway
                .get_custom_hostname("pay.example.com")
                .await
                .expect("Cloudflare answers");
            remember_hostname(&client, "proj_web", Some(&found))
                .await
                .expect("updated");
            let verified = row(&client).await;
            assert_eq!(verified.domain_hostname_id.as_deref(), Some("cf_123"));
            assert_eq!(verified.domain_ssl_status.as_deref(), Some("active"));

            // A failed check drops the certificate facts (the hostname is removed next).
            fr_db::catalog_write::set_web_domain_check(
                &client,
                "proj_web",
                "failed",
                None,
                now,
                Some("The TXT record was not found."),
            )
            .await
            .expect("record the failed check");
            let failed = row(&client).await;
            assert_eq!(failed.status, "failed");
            assert_eq!(failed.domain_hostname_id, None);
            assert_eq!(failed.domain_ssl_status, None);

            // Clear (the delete path): the domain disappears and so do its certificate facts.
            remember_hostname(&client, "proj_web", Some(&created))
                .await
                .expect("stored again");
            let cleared = fr_db::catalog_write::update_web_domain(
                &client,
                "proj_web",
                &fr_db::catalog_write::DomainFields {
                    slug: None,
                    custom_domain: Some(None),
                    status: Some("none"),
                    verification_token: Some("tok2"),
                },
            )
            .await
            .expect("clear the domain")
            .expect("the row exists");
            assert_eq!(cleared.custom_domain, None);
            assert_eq!(cleared.domain_hostname_id, None);
            assert_eq!(cleared.domain_ssl_status, None);
            let cleared = row(&client).await;
            assert_eq!(cleared.domain_hostname_id, None);
            assert_eq!(cleared.domain_ssl_status, None);
        }

        #[tokio::test]
        async fn replacing_the_domain_forgets_the_old_hostname() {
            let client = database().await;
            let gateway = FakeGateway::new("active");
            let created = sync_hostname(&gateway, "pay.example.com")
                .await
                .expect("Cloudflare answers");
            remember_hostname(&client, "proj_web", Some(&created))
                .await
                .expect("stored");

            // A new custom domain clears the old check and its certificate columns atomically.
            let replaced = fr_db::catalog_write::update_web_domain(
                &client,
                "proj_web",
                &fr_db::catalog_write::DomainFields {
                    slug: None,
                    custom_domain: Some(Some("shop.example.com")),
                    status: Some("pending"),
                    verification_token: Some("tok2"),
                },
            )
            .await
            .expect("replace the domain")
            .expect("the row exists");
            assert_eq!(replaced.custom_domain.as_deref(), Some("shop.example.com"));
            assert_eq!(replaced.domain_hostname_id, None);
            assert_eq!(replaced.domain_ssl_status, None);
        }
    }

    #[test]
    fn domain_hostnames_are_read_like_a_url() {
        assert_eq!(
            hostname_of("https://pay.example.com/x?y=1").as_deref(),
            Some("pay.example.com")
        );
        assert_eq!(hostname_of("not a url"), None);
    }
}
