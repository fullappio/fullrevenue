//! The self-hosted archive store: an S3-compatible bucket, a folder, or the database fallback.
//!
//! `entry.node.ts` picks the same way: `FULLREVENUE_ARCHIVE_S3_BUCKET` wins, then
//! `FULLREVENUE_ARCHIVE_DIR` (`db` keeps the `archive_blobs` fallback, unset means
//! `.data/archives`).

use std::sync::Arc;

use fr_db::archive::{ArchiveBlobs, BlobFuture, DiskArchiveStore};
use fr_db::models::QueryError;
use fr_stores::archive::{S3Store, s3_config_from_env};

/// The default folder `entry.node.ts` uses when neither a bucket nor a folder is set.
pub const DEFAULT_ARCHIVE_DIR: &str = ".data/archives";

/// An S3-compatible bucket (AWS S3, R2's S3 API, MinIO) as the router's archive store.
pub struct S3ArchiveStore {
    inner: S3Store,
}

impl S3ArchiveStore {
    pub fn new(inner: S3Store) -> Self {
        Self { inner }
    }
}

impl ArchiveBlobs for S3ArchiveStore {
    fn kind(&self) -> &'static str {
        "s3"
    }

    fn put<'a>(&'a self, key: &'a str, bytes: &'a [u8]) -> BlobFuture<'a, ()> {
        Box::pin(async move {
            self.inner
                .put(key, bytes)
                .await
                .map_err(|message| QueryError::Store { message })
        })
    }

    fn get<'a>(&'a self, key: &'a str) -> BlobFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            self.inner
                .get(key)
                .await
                .map_err(|message| QueryError::Store { message })
        })
    }

    fn get_range<'a>(
        &'a self,
        key: &'a str,
        start: u64,
        end: u64,
    ) -> BlobFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            self.inner
                .get_range(key, start, end)
                .await
                .map_err(|message| QueryError::Store { message })
        })
    }

    fn delete_prefix<'a>(&'a self, prefix: &'a str) -> BlobFuture<'a, u64> {
        Box::pin(async move {
            self.inner
                .delete_prefix(prefix)
                .await
                .map_err(|message| QueryError::Store { message })
        })
    }

    fn signed_url<'a>(
        &'a self,
        key: &'a str,
        expires_seconds: u64,
    ) -> BlobFuture<'a, Option<String>> {
        Box::pin(async move { Ok(Some(self.inner.signed_url(key, expires_seconds))) })
    }
}

/// The bucket or folder this process writes archives to, or `None` for the database fallback.
pub fn archive_store_from_env(
    read: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Arc<dyn ArchiveBlobs>>, String> {
    if let Some(config) = s3_config_from_env(read) {
        let transport = Arc::new(fr_stores::archive::ReqwestS3Transport::new()?);
        return Ok(Some(Arc::new(S3ArchiveStore::new(S3Store::new(
            config, transport,
        )))));
    }
    let dir = read("FULLREVENUE_ARCHIVE_DIR")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_ARCHIVE_DIR.to_owned());
    if dir == "db" {
        return Ok(None);
    }
    let store = DiskArchiveStore::new(&dir)
        .map_err(|error| format!("the archive folder {dir:?} is unusable: {error}"))?;
    Ok(Some(Arc::new(store)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_folder_builds_and_db_keeps_the_fallback() {
        // The default folder is `.data/archives`; tests run with a temporary working directory.
        let dir = std::env::temp_dir().join(format!(
            "fr-archive-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let read =
            |name: &str| (name == "FULLREVENUE_ARCHIVE_DIR").then(|| dir.display().to_string());
        let store = archive_store_from_env(&read)
            .expect("the folder builds")
            .expect("a store");
        assert_eq!(store.kind(), "disk");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            archive_store_from_env(&|name| {
                (name == "FULLREVENUE_ARCHIVE_DIR").then(|| "db".to_owned())
            })
            .unwrap()
            .is_none()
        );
    }

    #[tokio::test]
    async fn the_disk_store_round_trips_and_refuses_to_escape() {
        let dir = std::env::temp_dir().join(format!(
            "fr-archive-rt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = DiskArchiveStore::new(&dir).expect("the folder builds");
        store
            .put("exports/p1/e1/manifest.json", b"{\"v\":1}")
            .await
            .expect("the write");
        assert_eq!(
            store.get("exports/p1/e1/manifest.json").await.unwrap(),
            Some(b"{\"v\":1}".to_vec())
        );
        assert_eq!(store.get("exports/p1/e1/none.json").await.unwrap(), None);
        // A key that escapes the folder is refused, never read or written.
        assert!(store.get("../outside.json").await.is_err());
        assert_eq!(store.delete_prefix("exports/p1").await.unwrap(), 1);
        assert_eq!(
            store.get("exports/p1/e1/manifest.json").await.unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
