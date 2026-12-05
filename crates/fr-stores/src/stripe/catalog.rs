//! The Stripe catalog: every active product and price of an account, paged.
//!
//! Ported from `StripeClient.listAll` (`apps/server/src/stores/stripe/api.ts`), which
//! `services/store-import.ts` calls for `/v1/products` and `/v1/prices`. The request builders and
//! the error vocabulary live in [`crate::stripe::api`]; this module is only the paging loop over a
//! [`StripeTransport`], so a deployment's adapter and a test fake behave identically.

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::stripe::api::{
    HasId, StripeApiError, StripeAuth, StripeTransport, classify_error, list_request,
};

/// The page cap `store-import.ts` uses (`listAll`'s default is 50).
pub const DEFAULT_MAX_PAGES: usize = 50;

/// One page-through result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed<T> {
    pub data: Vec<T>,
    pub truncated: bool,
}

/// The catalog reads over an injected transport.
pub struct StripeCatalog<T> {
    transport: T,
}

impl<T: StripeTransport> StripeCatalog<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// `listAll`: every page of a list endpoint (`limit=100`, `starting_after`), up to `max_pages`.
    pub async fn list_all<V: DeserializeOwned + HasId>(
        &self,
        auth: StripeAuth<'_>,
        path: &str,
        params: &[(&str, &[&str])],
        max_pages: usize,
    ) -> Result<Listed<V>, StripeApiError> {
        let mut data: Vec<V> = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..max_pages {
            let mut page_params: Vec<(&str, Vec<&str>)> = params
                .iter()
                .map(|(key, values)| (*key, values.to_vec()))
                .collect();
            if let Some(after) = after.as_deref() {
                page_params.push(("starting_after", vec![after]));
            }
            let borrowed: Vec<(&str, &[&str])> = page_params
                .iter()
                .map(|(key, values)| (*key, values.as_slice()))
                .collect();
            let request = list_request(auth, path, &borrowed);
            let response = self.transport.send(request).await.map_err(|message| {
                StripeApiError::transient(if message.trim().is_empty() {
                    "Stripe could not be reached".to_owned()
                } else {
                    format!("Stripe could not be reached: {message}")
                })
            })?;
            let body: Value = if response.body.trim().is_empty() {
                Value::Object(serde_json::Map::new())
            } else {
                serde_json::from_str(&response.body)
                    .unwrap_or_else(|_| Value::Object(serde_json::Map::new()))
            };
            if !(200..300).contains(&response.status) {
                return Err(classify_error(response.status, &body));
            }
            let items: Vec<V> = body
                .get("data")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| serde_json::from_value(item.clone()).ok())
                        .collect()
                })
                .unwrap_or_default();
            let has_more = body
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let last = items.last().map(|item| item.id().to_owned());
            data.extend(items);
            match (has_more, last) {
                (true, Some(last)) => after = Some(last),
                _ => {
                    return Ok(Listed {
                        data,
                        truncated: false,
                    });
                }
            }
        }
        Ok(Listed {
            data,
            truncated: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::future::Future;

    use serde::Deserialize;
    use serde_json::json;

    use crate::stripe::api::{StripeRequest, StripeResponse};

    #[derive(Debug, Deserialize)]
    struct Item {
        id: String,
    }

    impl HasId for Item {
        fn id(&self) -> &str {
            &self.id
        }
    }

    #[derive(Default)]
    struct FakeTransport {
        answers: RefCell<Vec<Result<StripeResponse, String>>>,
        requests: RefCell<Vec<StripeRequest>>,
    }

    impl FakeTransport {
        fn new(answers: Vec<StripeResponse>) -> Self {
            Self {
                answers: RefCell::new(answers.into_iter().map(Ok).collect()),
                requests: RefCell::new(Vec::new()),
            }
        }
    }

    impl StripeTransport for FakeTransport {
        fn send(
            &self,
            request: StripeRequest,
        ) -> impl Future<Output = Result<StripeResponse, String>> {
            self.requests.borrow_mut().push(request);
            let answer = self.answers.borrow_mut().remove(0);
            async move { answer }
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("the test future should be ready at once"),
        }
    }

    #[test]
    fn list_all_follows_starting_after_until_has_more_is_false() {
        let catalog = StripeCatalog::new(FakeTransport::new(vec![
            StripeResponse::json(
                200,
                json!({"data": [{"id": "prod_1"}], "has_more": true}).to_string(),
            ),
            StripeResponse::json(
                200,
                json!({"data": [{"id": "prod_2"}], "has_more": false}).to_string(),
            ),
        ]));
        let listed = block_on(catalog.list_all::<Item>(
            StripeAuth::new("rk_test_x"),
            "/v1/products",
            &[("active", &["true"])],
            50,
        ))
        .expect("two pages");
        assert_eq!(
            listed
                .data
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["prod_1", "prod_2"]
        );
        assert!(!listed.truncated);
        let requests = catalog.transport().requests.borrow();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[0].url.contains("active=true"),
            "{}",
            requests[0].url
        );
        assert!(!requests[0].url.contains("starting_after"));
        assert!(
            requests[1].url.contains("starting_after=prod_1"),
            "{}",
            requests[1].url
        );
    }

    #[test]
    fn a_page_cap_reports_the_answer_as_truncated() {
        let catalog = StripeCatalog::new(FakeTransport::new(vec![StripeResponse::json(
            200,
            json!({"data": [{"id": "prod_1"}], "has_more": true}).to_string(),
        )]));
        let listed = block_on(catalog.list_all::<Item>(
            StripeAuth::new("rk_test_x"),
            "/v1/products",
            &[],
            1,
        ))
        .expect("one page");
        assert!(listed.truncated);
    }

    #[test]
    fn a_refused_key_is_a_credentials_error() {
        let catalog = StripeCatalog::new(FakeTransport::new(vec![StripeResponse::json(
            401,
            json!({"error": {"type": "invalid_request_error", "message": "Invalid API Key provided: rk_test_x"}})
                .to_string(),
        )]));
        let error = block_on(catalog.list_all::<Item>(
            StripeAuth::new("rk_test_x"),
            "/v1/products",
            &[],
            50,
        ))
        .expect_err("refused");
        assert_eq!(error.kind, crate::stripe::api::StripeErrorKind::Credentials);
    }
}
