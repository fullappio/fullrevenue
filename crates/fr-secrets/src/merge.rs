//! `mergeSecrets` from `services/secrets.ts`: one write applied to the stored map.

use std::collections::BTreeMap;

use crate::SecretMap;
use crate::error::SecretError;
use crate::hint::hint_of;
use crate::key::SecretKey;
use crate::seal::{seal_secrets, unseal};

/// What a write does to one field: a string sets it, `Clear` removes it. A field left out of the
/// update keeps its saved value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretUpdate {
    /// Sets the field. An empty string clears it, as the TypeScript API treats `""`.
    Set(String),
    /// Removes the field (`null` in the TypeScript API).
    Clear,
}

impl From<&str> for SecretUpdate {
    fn from(value: &str) -> Self {
        Self::Set(value.to_owned())
    }
}

impl From<String> for SecretUpdate {
    fn from(value: String) -> Self {
        Self::Set(value)
    }
}

/// The result of a merge: the value to store, the hints to show, and the opened map in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedSecrets {
    /// The new `v1:` or `plain:` text, or `None` when no secret is left (the column goes null).
    pub sealed: Option<String>,
    /// One hint per remaining field, as the dashboard shows it.
    pub hints: BTreeMap<String, String>,
    /// The opened map after the update, in memory only.
    pub values: SecretMap,
}

/// Merges a write into the stored secrets and re-seals the result with the primary key.
///
/// A stored value this server cannot open is treated as empty, matching the TypeScript
/// `unseal(...).catch(() => ({}))`: the caller decides whether an unopenable value should block the
/// write (the store paths do, by comparing the saved hints first). Hints are recomputed for every
/// remaining field with [`hint_of`].
pub fn merge_secrets(
    stored: Option<&str>,
    update: &BTreeMap<String, SecretUpdate>,
    key: Option<&SecretKey>,
) -> Result<MergedSecrets, SecretError> {
    let mut values = unseal(stored, key).unwrap_or_default();
    for (name, change) in update {
        match change {
            SecretUpdate::Clear => {
                values.remove(name);
            }
            SecretUpdate::Set(value) if value.is_empty() => {
                values.remove(name);
            }
            SecretUpdate::Set(value) => {
                values.insert(name.clone(), value.clone());
            }
        }
    }
    let hints = values
        .iter()
        .map(|(name, value)| (name.clone(), hint_of(name, value)))
        .collect();
    let sealed = seal_secrets(&values, key)?;
    Ok(MergedSecrets {
        sealed,
        hints,
        values,
    })
}
