//! The import's error type, mirroring `ImportError` in
//! `apps/server/src/services/archive/import.ts`: a message for the reader and a code the route
//! turns into an HTTP status (422 schema, 409 conflict, 400 passphrase/checksum, 409 state).

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// What went wrong, for the API to choose a status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportErrorCode {
    /// Not an archive, or a damaged one.
    Invalid,
    /// Another project on the target holds this id, SDK key, web address or Verified address.
    Conflict,
    /// The archive needs a newer server.
    Schema,
    /// The passphrase is missing or wrong.
    Passphrase,
    /// A file does not match the manifest.
    Checksum,
    /// The import is not at the step this call needs (send the manifest first, files in order).
    State,
}

/// A refused archive or import step.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct ImportError {
    pub message: String,
    pub code: ImportErrorCode,
}

impl ImportError {
    pub fn new(code: ImportErrorCode, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ImportErrorCode::Invalid, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ImportErrorCode::Conflict, message)
    }

    pub fn schema(message: impl Into<String>) -> Self {
        Self::new(ImportErrorCode::Schema, message)
    }

    pub fn passphrase(message: impl Into<String>) -> Self {
        Self::new(ImportErrorCode::Passphrase, message)
    }

    pub fn checksum(message: impl Into<String>) -> Self {
        Self::new(ImportErrorCode::Checksum, message)
    }

    pub fn state(message: impl Into<String>) -> Self {
        Self::new(ImportErrorCode::State, message)
    }
}
