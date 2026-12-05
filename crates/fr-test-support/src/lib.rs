//! The shared database fixture for the `fr-api` integration suites.
//!
//! [`TestDb::start`] opens a unique temporary SQLite file, applies the schema
//! (`fr_db::migrations_sqlite::apply`, Enterprise tables included) and runs the suite's seed; the
//! file is deleted on drop. It is the same SQL the production Worker runs on Cloudflare D1. Suites
//! call `TestDb::start(seed).await`, `.url()`, [`connect_ready`] and build their own `AppState`.

#![forbid(unsafe_code)]

mod sqlite;
pub use sqlite::{TestDb, connect_ready};
