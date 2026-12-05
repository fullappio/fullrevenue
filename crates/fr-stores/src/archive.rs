//! S3-compatible archive storage (`services/archive/store.ts`'s `s3Store`): any bucket that speaks
//! the S3 API (AWS S3, Cloudflare R2's S3 endpoint, MinIO). Native only: the Worker uses its R2
//! binding directly (`fr-api-worker::archive`).
//!
//! Requests are SigV4-signed here and the network is a [`S3Transport`] seam, so tests drive the
//! whole store — upload, download, range, listing and deletion, pre-signed URLs — against a fake
//! without a bucket. [`ReqwestS3Transport`] is the self-hosted client: a 15-second timeout, no
//! redirect following, and errors that name the status, never the credentials.
//!
//! A pre-signed URL (`signed_url`) is a query-string SigV4 `GET`: `X-Amz-Expires` bounds it (1
//! second to 7 days, `S3_MAX_EXPIRY_SECONDS`), so a link handed to a browser stops working.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// One outbound bucket call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The bucket's answer, bodies kept as bytes (a listing is XML, a download is archive bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A failed call before any answer (DNS, connection, timeout).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Error {
    pub message: String,
}

pub type S3Future<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<S3Response, S3Error>> + Send + 'a>>;

/// The network seam: `reqwest` self-hosted, a fake in tests.
pub trait S3Transport: Send + Sync {
    fn send<'a>(&'a self, request: S3Request) -> S3Future<'a>;
}

/// The longest a pre-signed URL may live, the S3 limit (7 days).
pub const S3_MAX_EXPIRY_SECONDS: u64 = 604_800;
/// The shortest, so a clock-skewed reader still has a moment.
pub const S3_MIN_EXPIRY_SECONDS: u64 = 1;

/// A bucket and how to reach it (`FULLREVENUE_ARCHIVE_S3_*` on self-host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3Config {
    pub bucket: String,
    /// `auto` for R2, `us-east-1` when unset and no endpoint names R2, like `s3Store`.
    pub region: Option<String>,
    /// Path-style when set (`http://minio:9000`, an R2 endpoint).
    pub endpoint: Option<String>,
    pub access_key_id: String,
    pub secret_access_key: String,
    /// A key prefix inside the bucket (`FULLREVENUE_ARCHIVE_S3_PREFIX`).
    pub prefix: Option<String>,
}

impl S3Config {
    fn region(&self) -> String {
        self.region.clone().unwrap_or_else(|| {
            if self
                .endpoint
                .as_deref()
                .is_some_and(|endpoint| endpoint.contains("r2.cloudflarestorage.com"))
            {
                "auto".to_owned()
            } else {
                "us-east-1".to_owned()
            }
        })
    }
}

/// The bucket, the signing key and the clock.
pub struct S3Store {
    config: S3Config,
    transport: Arc<dyn S3Transport>,
    now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl S3Store {
    pub fn new(config: S3Config, transport: Arc<dyn S3Transport>) -> Self {
        Self {
            config,
            transport,
            now: Box::new(Utc::now),
        }
    }

    /// Fixes the clock (tests sign and verify the same timestamp).
    pub fn with_clock(mut self, now: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.now = Box::new(now);
        self
    }

    /// `exports/<project>/<export>/tables/…`, with the configured prefix in front.
    fn full_key(&self, key: &str) -> String {
        match self.config.prefix.as_deref() {
            Some(prefix) if !prefix.trim_matches('/').is_empty() => {
                format!("{}/{}", prefix.trim_matches('/'), key)
            }
            _ => key.to_owned(),
        }
    }

    fn authority(&self) -> String {
        match self.config.endpoint.as_deref() {
            Some(endpoint) => {
                let without_scheme = endpoint
                    .split_once("://")
                    .map(|(_, rest)| rest)
                    .unwrap_or(endpoint);
                // Only the host (and a non-default port): a path prefix stays in the base URL, not
                // in the `Host` header.
                without_scheme
                    .split('/')
                    .next()
                    .unwrap_or(without_scheme)
                    .to_owned()
            }
            None => format!(
                "{}.s3.{}.amazonaws.com",
                self.config.bucket,
                self.config.region_or_default()
            ),
        }
    }

    fn base_url(&self) -> String {
        match self.config.endpoint.as_deref() {
            Some(endpoint) => format!("{}/{}", endpoint.trim_end_matches('/'), self.config.bucket),
            None => format!("https://{}", self.authority()),
        }
    }

    /// The URL of one full key (the prefix already applied).
    fn url_for(&self, full_key: &str) -> String {
        format!("{}/{}", self.base_url(), encode_path(full_key))
    }

    fn signed_headers(
        &self,
        method: &str,
        url: &str,
        payload_hash: &str,
        now: DateTime<Utc>,
    ) -> Vec<(String, String)> {
        let date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let day = now.format("%Y%m%d").to_string();
        let (path, query) = split_url(url);
        let canonical = canonical_request(
            method,
            &path,
            &query,
            &self.authority(),
            payload_hash,
            &date,
        );
        let signature = signature(
            &self.config.secret_access_key,
            &self.config.region_or_default(),
            "s3",
            &day,
            &date,
            &canonical,
        );
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}/{}/s3/aws4_request, \
             SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={signature}",
            self.config.access_key_id,
            day,
            self.config.region_or_default()
        );
        vec![
            ("host".to_owned(), self.authority()),
            ("x-amz-content-sha256".to_owned(), payload_hash.to_owned()),
            ("x-amz-date".to_owned(), date),
            ("authorization".to_owned(), authorization),
        ]
    }

    async fn send(&self, method: &str, url: String, body: Vec<u8>) -> Result<S3Response, String> {
        let hash = sha256_hex(&body);
        let headers = self.signed_headers(method, &url, &hash, (self.now)());
        let response = self
            .transport
            .send(S3Request {
                method: method.to_owned(),
                url,
                headers,
                body,
            })
            .await
            .map_err(|error| error.message)?;
        Ok(response)
    }

    /// Uploads one archive file (`put`); an S3 error is a server error, as in the TypeScript.
    pub async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), String> {
        let response = self
            .send("PUT", self.url_for(&self.full_key(key)), bytes.to_vec())
            .await?;
        if !(200..300).contains(&response.status) {
            return Err(format!(
                "archive bucket answered HTTP {} to an upload",
                response.status
            ));
        }
        Ok(())
    }

    /// One archive file, or `None` when the key does not exist (`get`).
    pub async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        let response = self
            .send("GET", self.url_for(&self.full_key(key)), Vec::new())
            .await?;
        match response.status {
            404 => Ok(None),
            status if (200..300).contains(&status) => Ok(Some(response.body)),
            status => Err(format!(
                "archive bucket answered HTTP {status} to a download"
            )),
        }
    }

    /// Bytes `start..end` (exclusive) of one file, one `Range` request (`get_range`).
    pub async fn get_range(
        &self,
        key: &str,
        start: u64,
        end: u64,
    ) -> Result<Option<Vec<u8>>, String> {
        let url = self.url_for(&self.full_key(key));
        let hash = sha256_hex(b"");
        let mut headers = self.signed_headers("GET", &url, &hash, (self.now)());
        if end > start {
            headers.push(("range".to_owned(), format!("bytes={start}-{}", end - 1)));
        }
        let response = self
            .transport
            .send(S3Request {
                method: "GET".to_owned(),
                url,
                headers,
                body: Vec::new(),
            })
            .await
            .map_err(|error| error.message)?;
        match response.status {
            404 => Ok(None),
            status if (200..300).contains(&status) => Ok(Some(response.body)),
            status => Err(format!(
                "archive bucket answered HTTP {status} to a range download"
            )),
        }
    }

    /// ListObjectsV2 then one DELETE per object; returns how many were removed (`delete_prefix`).
    /// No batch delete: it needs `Content-MD5`, which Web Crypto cannot compute.
    pub async fn delete_prefix(&self, prefix: &str) -> Result<u64, String> {
        let full = self.full_key(prefix);
        let mut token: Option<String> = None;
        let mut deleted = 0;
        loop {
            let mut query = format!("list-type=2&prefix={}", percent_encode(&full, true));
            if let Some(token) = &token {
                query.push_str(&format!(
                    "&continuation-token={}",
                    percent_encode(token, true)
                ));
            }
            // The canonical query is sorted; the URL query is sent in that same order.
            let url = format!("{}/?{}", self.base_url(), sorted_query(&query));
            let response = self.send("GET", url, Vec::new()).await?;
            if !(200..300).contains(&response.status) {
                // `s3Store` treats a failed listing as done; the tick retries next hour.
                return Ok(deleted);
            }
            let xml = String::from_utf8_lossy(&response.body).into_owned();
            for key in xml_values(&xml, "Key") {
                let key = xml_unescape(&key);
                let response = self.send("DELETE", self.url_for(&key), Vec::new()).await?;
                if (200..300).contains(&response.status) || response.status == 404 {
                    deleted += 1;
                }
            }
            token = if xml.contains("<IsTruncated>true</IsTruncated>") {
                xml_values(&xml, "NextContinuationToken")
                    .into_iter()
                    .next()
                    .map(|value| xml_unescape(&value))
            } else {
                None
            };
            if token.is_none() {
                break;
            }
        }
        Ok(deleted)
    }

    /// A pre-signed `GET` URL for one file, valid for `expires_seconds` (clamped to S3's limits).
    pub fn signed_url(&self, key: &str, expires_seconds: u64) -> String {
        self.signed_url_at(key, expires_seconds, (self.now)())
    }

    /// [`signed_url`](Self::signed_url) at an explicit time, so a test can check expiry exactly.
    pub fn signed_url_at(&self, key: &str, expires_seconds: u64, now: DateTime<Utc>) -> String {
        let expires = expires_seconds.clamp(S3_MIN_EXPIRY_SECONDS, S3_MAX_EXPIRY_SECONDS);
        let date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let day = now.format("%Y%m%d").to_string();
        let credential = format!(
            "{}/{}/{}/s3/aws4_request",
            self.config.access_key_id,
            day,
            self.config.region_or_default()
        );
        let query = sorted_query(&format!(
            "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={}&X-Amz-Date={date}\
             &X-Amz-Expires={expires}&X-Amz-SignedHeaders=host",
            percent_encode(&credential, true)
        ));
        let path = path_of(&self.url_for(&self.full_key(key)));
        let canonical = canonical_request(
            "GET",
            &path,
            &query,
            &self.authority(),
            "UNSIGNED-PAYLOAD",
            &date,
        );
        let signature = signature(
            &self.config.secret_access_key,
            &self.config.region_or_default(),
            "s3",
            &day,
            &date,
            &canonical,
        );
        format!(
            "{}/{}?{}&X-Amz-Signature={}",
            self.base_url(),
            encode_path(&self.full_key(key)),
            query,
            signature
        )
    }
}

impl S3Config {
    fn region_or_default(&self) -> String {
        self.region()
    }
}

/// `s3ConfigFromEnv` (`FULLREVENUE_ARCHIVE_S3_BUCKET …`), or `None` without a bucket.
pub fn s3_config_from_env(read: &dyn Fn(&str) -> Option<String>) -> Option<S3Config> {
    let bucket = read("FULLREVENUE_ARCHIVE_S3_BUCKET")?.trim().to_owned();
    if bucket.is_empty() {
        return None;
    }
    Some(S3Config {
        bucket,
        region: read("FULLREVENUE_ARCHIVE_S3_REGION")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        endpoint: read("FULLREVENUE_ARCHIVE_S3_ENDPOINT")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        access_key_id: read("FULLREVENUE_ARCHIVE_S3_ACCESS_KEY_ID")
            .map(|value| value.trim().to_owned())
            .unwrap_or_default(),
        secret_access_key: read("FULLREVENUE_ARCHIVE_S3_SECRET_ACCESS_KEY")
            .map(|value| value.trim().to_owned())
            .unwrap_or_default(),
        prefix: read("FULLREVENUE_ARCHIVE_S3_PREFIX")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
    })
}

/* ---- SigV4 ---------------------------------------------------------------------------------- */

/// `sha256Hex` of the export code: lowercase hex, never a secret.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn signature(
    secret: &str,
    region: &str,
    service: &str,
    day: &str,
    date: &str,
    canonical_request: &str,
) -> String {
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{day}/{region}/{service}/aws4_request\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let key = hmac(format!("AWS4{secret}").as_bytes(), day.as_bytes());
    let key = hmac(&key, region.as_bytes());
    let key = hmac(&key, service.as_bytes());
    let key = hmac(&key, b"aws4_request");
    let digest = hmac(&key, string_to_sign.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The canonical request of the SigV4 spec, with `host`, `x-amz-content-sha256` and `x-amz-date`.
fn canonical_request(
    method: &str,
    path: &str,
    query: &str,
    host: &str,
    payload_hash: &str,
    date: &str,
) -> String {
    let headers = format!("host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{date}\n");
    format!(
        "{method}\n{path}\n{query}\n{headers}\nhost;x-amz-content-sha256;x-amz-date\n{payload_hash}"
    )
}

/// Splits an absolute URL into its canonical path and query (no scheme, no authority).
fn split_url(url: &str) -> (String, String) {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let (authority_and_path, query) = without_scheme
        .split_once('?')
        .map(|(head, query)| (head, query.to_owned()))
        .unwrap_or((without_scheme, String::new()));
    let path = authority_and_path
        .find('/')
        .map(|slash| &authority_and_path[slash..])
        .unwrap_or("/");
    (path.to_owned(), sorted_query(&query))
}

fn path_of(url: &str) -> String {
    split_url(url).0
}

/// Sorts `key=value` pairs by key, as the canonical query string requires.
fn sorted_query(query: &str) -> String {
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key.to_owned(), value.to_owned())
        })
        .collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// RFC 3986 percent-encoding (`encodePath` in the TypeScript): unreserved bytes stay as they are.
fn percent_encode(value: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if unreserved || (!encode_slash && byte == b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// One key's path, each segment encoded, `/` kept (`encodePath`).
fn encode_path(key: &str) -> String {
    key.split('/')
        .map(|segment| percent_encode(segment, true))
        .collect::<Vec<_>>()
        .join("/")
}

/// Every `<tag>…</tag>` value in a listing, in document order.
fn xml_values(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        out.push(after[..end].to_owned());
        rest = &after[end + close.len()..];
    }
    out
}

/// The five XML entities an S3 listing uses.
fn xml_unescape(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/* ---- The native client ---------------------------------------------------------------------- */

/// The self-hosted bucket client: `reqwest` with rustls, a 15-second timeout and no redirects (a
/// signed request to a new host would not carry the signature anyway).
#[cfg(not(target_arch = "wasm32"))]
pub struct ReqwestS3Transport {
    client: reqwest::Client,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReqwestS3Transport {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("fullrevenue-stores/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| format!("cannot build the archive bucket client: {error}"))?;
        Ok(Self { client })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl S3Transport for ReqwestS3Transport {
    fn send<'a>(&'a self, request: S3Request) -> S3Future<'a> {
        Box::pin(async move {
            let method =
                reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|_| S3Error {
                    message: format!("the {} method is not valid", request.method),
                })?;
            let mut builder = self.client.request(method, &request.url);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            let response = builder
                .body(request.body)
                .send()
                .await
                .map_err(|error| S3Error {
                    message: if error.is_timeout() {
                        "the archive bucket timed out after 15 s".to_owned()
                    } else {
                        error.to_string()
                    },
                })?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_owned()))
                })
                .collect();
            let body = response.bytes().await.map_err(|error| S3Error {
                message: format!("the archive bucket answer could not be read: {error}"),
            })?;
            Ok(S3Response {
                status,
                headers,
                body: body.to_vec(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// A fake bucket: an in-memory object map, plus the requests it received.
    #[derive(Default)]
    struct FakeBucket {
        objects: Mutex<BTreeMap<String, Vec<u8>>>,
        requests: Mutex<Vec<S3Request>>,
    }

    impl FakeBucket {
        fn object_count(&self) -> usize {
            self.objects.lock().unwrap().len()
        }
    }

    impl S3Transport for FakeBucket {
        fn send<'a>(&'a self, request: S3Request) -> S3Future<'a> {
            Box::pin(async move {
                self.requests.lock().unwrap().push(request.clone());
                let path = path_of(&request.url);
                // Path-style: the first segment is the bucket.
                let key = percent_decode(path.trim_start_matches('/'));
                let key = key
                    .strip_prefix("exports/")
                    .map(str::to_owned)
                    .unwrap_or(key);
                match request.method.as_str() {
                    "PUT" => {
                        self.objects
                            .lock()
                            .unwrap()
                            .insert(key, request.body.clone());
                        Ok(S3Response {
                            status: 200,
                            headers: Vec::new(),
                            body: Vec::new(),
                        })
                    }
                    "GET" if request.url.contains("list-type=2") => {
                        let prefix = request
                            .url
                            .split("prefix=")
                            .nth(1)
                            .and_then(|rest| rest.split('&').next())
                            .map(percent_decode)
                            .unwrap_or_default();
                        // Pages of at most 1000 keys like S3 (`max-keys` defaults to 1000); the
                        // continuation token names the last key returned, XML-escaped.
                        let after = request
                            .url
                            .split("continuation-token=")
                            .nth(1)
                            .and_then(|rest| rest.split('&').next())
                            .map(percent_decode)
                            .map(|token| token.trim_start_matches("after:").to_owned());
                        let objects = self.objects.lock().unwrap();
                        let matching: Vec<&String> = objects
                            .keys()
                            .filter(|key| key.starts_with(&prefix))
                            .filter(|key| after.as_ref().is_none_or(|after| *key > after))
                            .collect();
                        let page = &matching[..matching.len().min(1000)];
                        let mut body = String::from("<ListBucketResult>");
                        for key in page {
                            body.push_str(&format!(
                                "<Contents><Key>{}</Key></Contents>",
                                key.replace('&', "&amp;")
                            ));
                        }
                        if matching.len() > page.len() {
                            body.push_str(&format!(
                                "<IsTruncated>true</IsTruncated><NextContinuationToken>after:{}</NextContinuationToken>",
                                page[page.len() - 1].replace('&', "&amp;")
                            ));
                        } else {
                            body.push_str("<IsTruncated>false</IsTruncated>");
                        }
                        body.push_str("</ListBucketResult>");
                        Ok(S3Response {
                            status: 200,
                            headers: Vec::new(),
                            body: body.into_bytes(),
                        })
                    }
                    "GET" => {
                        let objects = self.objects.lock().unwrap();
                        match objects.get(&key) {
                            Some(bytes) => {
                                let mut body = bytes.clone();
                                if let Some(range) = request
                                    .headers
                                    .iter()
                                    .find(|(name, _)| name == "range")
                                    .map(|(_, value)| value.clone())
                                {
                                    let (start, end) = range
                                        .trim_start_matches("bytes=")
                                        .split_once('-')
                                        .map(|(start, end)| {
                                            (
                                                start.parse::<usize>().unwrap_or(0),
                                                end.parse::<usize>().unwrap_or(usize::MAX),
                                            )
                                        })
                                        .unwrap_or((0, usize::MAX));
                                    body = bytes[start..=end.min(bytes.len() - 1)].to_vec();
                                }
                                Ok(S3Response {
                                    status: 200,
                                    headers: Vec::new(),
                                    body,
                                })
                            }
                            None => Ok(S3Response {
                                status: 404,
                                headers: Vec::new(),
                                body: Vec::new(),
                            }),
                        }
                    }
                    "DELETE" => {
                        self.objects.lock().unwrap().remove(&key);
                        Ok(S3Response {
                            status: 204,
                            headers: Vec::new(),
                            body: Vec::new(),
                        })
                    }
                    other => panic!("unexpected method {other}"),
                }
            })
        }
    }

    fn percent_decode(value: &str) -> String {
        let bytes = value.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' && index + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                index += 3;
            } else {
                out.push(bytes[index]);
                index += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    fn store() -> (S3Store, Arc<FakeBucket>) {
        let fake = Arc::new(FakeBucket::default());
        let config = S3Config {
            bucket: "exports".to_owned(),
            region: Some("auto".to_owned()),
            endpoint: Some("http://127.0.0.1:9000".to_owned()),
            access_key_id: "AKIAIOSFODNN7EXAMPLE".to_owned(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned(),
            prefix: Some("archive".to_owned()),
        };
        let store = S3Store::new(config, fake.clone()).with_clock(|| {
            DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc)
        });
        (store, fake)
    }

    #[tokio::test]
    async fn round_trip_put_get_range_and_delete() {
        let (store, fake) = store();
        store
            .put("exports/p1/e1/manifest.json", b"{\"v\":1}")
            .await
            .unwrap();
        assert_eq!(
            store.get("exports/p1/e1/manifest.json").await.unwrap(),
            Some(b"{\"v\":1}".to_vec())
        );
        assert_eq!(store.get("exports/p1/e1/missing.json").await.unwrap(), None);
        assert_eq!(
            store
                .get_range("exports/p1/e1/manifest.json", 1, 4)
                .await
                .unwrap(),
            Some(b"\"v\"".to_vec())
        );
        // The prefix is applied to every key: the fake stored `archive/exports/…`.
        assert!(
            fake.objects
                .lock()
                .unwrap()
                .contains_key("archive/exports/p1/e1/manifest.json")
        );
        assert_eq!(store.delete_prefix("exports/p1").await.unwrap(), 1);
        assert_eq!(fake.object_count(), 0);
        // Every request carried the SigV4 header, never a plain secret.
        let requests = fake.requests.lock().unwrap();
        assert!(requests.iter().all(|request| {
            request
                .headers
                .iter()
                .any(|(name, _)| name == "authorization")
        }));
        assert!(!format!("{requests:?}").contains("wJalrXUtnFEMI"));
    }

    /// More than one listing page (S3 answers at most 1000 keys): every page is followed with its
    /// continuation token, every key is deleted, and keys outside the prefix stay.
    #[tokio::test]
    async fn deleting_more_than_a_thousand_keys_follows_every_listing_page() {
        let (store, fake) = store();
        for index in 0..2_345 {
            store
                .put(&format!("exports/p2/e1/part-{index:05}&x.json"), b"{}")
                .await
                .unwrap();
        }
        store
            .put("exports/p3/e1/manifest.json", b"{}")
            .await
            .unwrap();
        store
            .put("exports/p2x/e1/manifest.json", b"{}")
            .await
            .unwrap();
        fake.requests.lock().unwrap().clear();

        assert_eq!(store.delete_prefix("exports/p2/").await.unwrap(), 2_345);
        let requests = fake.requests.lock().unwrap();
        let listings: Vec<&S3Request> = requests
            .iter()
            .filter(|request| request.url.contains("list-type=2"))
            .collect();
        // Three pages of 1000, 1000 and 345 keys, then nothing is left to list.
        assert_eq!(listings.len(), 3);
        assert!(!listings[0].url.contains("continuation-token"));
        assert!(listings[1].url.contains("continuation-token=after%3A"));
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.method == "DELETE")
                .count(),
            2_345
        );
        drop(requests);
        let left: Vec<String> = fake.objects.lock().unwrap().keys().cloned().collect();
        assert_eq!(
            left,
            vec![
                "archive/exports/p2x/e1/manifest.json".to_owned(),
                "archive/exports/p3/e1/manifest.json".to_owned(),
            ]
        );
    }

    #[test]
    fn signed_url_carries_the_expiry_and_clamps_it() {
        let (store, _) = store();
        let url = store.signed_url("exports/p1/e1/manifest.json", 3_600);
        assert!(
            url.starts_with("http://127.0.0.1:9000/exports/archive/exports/p1/e1/manifest.json?")
        );
        assert!(url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert!(url.contains("X-Amz-Expires=3600"));
        assert!(url.contains("X-Amz-SignedHeaders=host"));
        assert!(url.contains("X-Amz-Signature="));
        assert!(!url.contains("wJalrXUtnFEMI"));
        // Above seven days and below one second are clamped, as S3 does.
        assert!(
            store
                .signed_url("k", 99_999_999)
                .contains("X-Amz-Expires=604800")
        );
        assert!(store.signed_url("k", 0).contains("X-Amz-Expires=1"));
        // The same clock and key sign the same URL; a different second does not.
        let now = store.now.as_ref()();
        assert_eq!(
            store.signed_url_at("k", 60, now),
            store.signed_url_at("k", 60, now)
        );
        assert_ne!(
            store.signed_url_at("k", 60, now),
            store.signed_url_at("k", 60, now + chrono::Duration::seconds(1))
        );
    }

    /// The AWS SigV4 test suite's `get-vanilla` vector: the HMAC chain and the canonical hash.
    #[test]
    fn the_signing_chain_matches_the_aws_test_vector() {
        let canonical = "GET\n/\n\nhost:example.amazonaws.com\nx-amz-date:20150830T123600Z\n\n\
                         host;x-amz-date\n\
                         e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(
            signature(
                "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
                "us-east-1",
                "service",
                "20150830",
                "20150830T123600Z",
                canonical,
            ),
            "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    #[test]
    fn config_from_env_needs_a_bucket() {
        let vars: BTreeMap<&str, &str> = BTreeMap::from([
            ("FULLREVENUE_ARCHIVE_S3_BUCKET", "exports"),
            ("FULLREVENUE_ARCHIVE_S3_REGION", "auto"),
            (
                "FULLREVENUE_ARCHIVE_S3_ENDPOINT",
                "https://acct.r2.cloudflarestorage.com",
            ),
            ("FULLREVENUE_ARCHIVE_S3_ACCESS_KEY_ID", "id"),
            ("FULLREVENUE_ARCHIVE_S3_SECRET_ACCESS_KEY", "secret"),
            ("FULLREVENUE_ARCHIVE_S3_PREFIX", "pre"),
        ]);
        let config = s3_config_from_env(&|name| vars.get(name).map(|value| (*value).to_owned()))
            .expect("a bucket is set");
        assert_eq!(config.bucket, "exports");
        assert_eq!(config.prefix.as_deref(), Some("pre"));
        assert!(s3_config_from_env(&|_| None).is_none());
        assert!(
            s3_config_from_env(&|name| {
                (name == "FULLREVENUE_ARCHIVE_S3_BUCKET").then(|| "  ".to_owned())
            })
            .is_none()
        );
    }
}
