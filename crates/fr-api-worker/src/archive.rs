//! The Worker's archive store: the `EXPORTS` R2 binding, as `archiveStoreFor(env)` picks it.
//!
//! `worker::Bucket` is a JS handle and therefore `!Send`; a Workers isolate is single-threaded, so
//! the bucket lives in [`SendWrapper`] and every call is wrapped in [`SendFuture`], the same
//! construct the outbound gateways use. A Worker has no `create_signed_url`, so
//! [`signed_url`](fr_db::archive::ArchiveBlobs::signed_url) keeps the default `None` and downloads
//! stream through the Worker.

use fr_db::archive::{ArchiveBlobs, BlobFuture};
use fr_db::models::QueryError;
use worker::Env;
use worker::send::{SendFuture, SendWrapper};

/// The binding name `wrangler.toml` declares (`bucket_name = "fullrevenue-exports"`).
pub const EXPORTS_BINDING: &str = "EXPORTS";

pub struct WorkerR2Store {
    bucket: SendWrapper<worker::Bucket>,
}

impl WorkerR2Store {
    pub fn new(env: &Env) -> Result<Self, String> {
        let bucket = env.bucket(EXPORTS_BINDING).map_err(|error| {
            format!("the {EXPORTS_BINDING} R2 binding is not configured: {error}")
        })?;
        Ok(Self {
            bucket: SendWrapper::new(bucket),
        })
    }
}

fn store_error(what: &str, error: impl std::fmt::Display) -> QueryError {
    QueryError::Store {
        message: format!("{what}: {error}"),
    }
}

impl ArchiveBlobs for WorkerR2Store {
    fn kind(&self) -> &'static str {
        "r2"
    }

    fn put<'a>(&'a self, key: &'a str, bytes: &'a [u8]) -> BlobFuture<'a, ()> {
        Box::pin(SendFuture::new(async move {
            self.bucket
                .put(key, bytes.to_vec())
                .execute()
                .await
                .map_err(|error| store_error("the archive upload failed", error))?;
            Ok(())
        }))
    }

    fn get<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Option<Vec<u8>>> {
        Box::pin(SendFuture::new(async move {
            let Some(object) = self
                .bucket
                .get(key)
                .execute()
                .await
                .map_err(|error| store_error("the archive download failed", error))?
            else {
                return Ok(None);
            };
            let body = object.body().ok_or_else(|| QueryError::Store {
                message: "the archive download answered no body".to_owned(),
            })?;
            body.bytes()
                .await
                .map(Some)
                .map_err(|error| store_error("the archive download could not be read", error))
        }))
    }

    fn get_range<'a>(
        &'a self,
        key: &'a str,
        start: u64,
        end: u64,
    ) -> BlobFuture<'a, Option<Vec<u8>>> {
        Box::pin(SendFuture::new(async move {
            if end <= start {
                return self.get(key).await.map(|bytes| bytes.map(|_| Vec::new()));
            }
            let Some(object) = self
                .bucket
                .get(key)
                .range(worker::Range::OffsetWithLength {
                    offset: start,
                    length: end - start,
                })
                .execute()
                .await
                .map_err(|error| store_error("the archive range download failed", error))?
            else {
                return Ok(None);
            };
            let body = object.body().ok_or_else(|| QueryError::Store {
                message: "the archive range download answered no body".to_owned(),
            })?;
            body.bytes()
                .await
                .map(Some)
                .map_err(|error| store_error("the archive range download could not be read", error))
        }))
    }

    fn delete_prefix<'a>(&'a self, prefix: &'a str) -> BlobFuture<'a, u64> {
        Box::pin(SendFuture::new(async move {
            let mut deleted = 0u64;
            let mut cursor: Option<String> = None;
            loop {
                let mut list = self.bucket.list().prefix(prefix).limit(1_000);
                if let Some(cursor) = &cursor {
                    list = list.cursor(cursor.clone());
                }
                let page = list
                    .execute()
                    .await
                    .map_err(|error| store_error("the archive listing failed", error))?;
                let keys: Vec<String> = page
                    .objects()
                    .into_iter()
                    .map(|object| object.key())
                    .collect();
                if !keys.is_empty() {
                    deleted += keys.len() as u64;
                    self.bucket
                        .delete_multiple(keys)
                        .await
                        .map_err(|error| store_error("the archive delete failed", error))?;
                }
                if !page.truncated() {
                    return Ok(deleted);
                }
                cursor = page.cursor();
                if cursor.is_none() {
                    return Ok(deleted);
                }
            }
        }))
    }
}
