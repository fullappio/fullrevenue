//! `fr-db`: the schema and every query of FullRevenue, on SQLite.
//!
//! One SQL dialect, two drivers: Cloudflare D1 in the production Worker (wasm32) and `rusqlite` for
//! self-hosting, tests and tools (native). The schema is `packages/db/migrations-sqlite/*.sql`
//! ([`schema_sqlite`]), applied by [`migrations_sqlite::apply`] natively and by
//! `wrangler d1 migrations apply` on Cloudflare. See [`client`] for the backend-neutral API.

#![forbid(unsafe_code)]

pub mod account;
pub mod ads;
pub mod alerts;
pub mod api_keys;
pub mod apps;
pub mod archive;
pub mod archive_apply;
pub mod assistant;
pub mod attribution;
pub mod audiences;
pub mod auth;
pub mod benchmarks;
pub mod billing;
pub mod catalog;
pub mod catalog_v2;
pub mod catalog_write;
pub mod chart_extras;
pub mod charts;
pub mod client;
pub mod commission;
pub mod country;
pub mod customer_actions;
pub mod customer_counts;
pub mod customers;
pub mod data_exports;
pub mod db;
pub mod deep_links;
pub mod ee;
pub mod ee_scim;
pub mod ee_sso;
pub mod experiments;
pub mod fx;
pub mod identity;
pub mod imports;
pub mod insights;
pub mod integration_delivery;
pub mod integrations;
pub mod journeys;
pub mod js;
pub mod lifecycle;
pub mod metrics;
#[cfg(not(target_arch = "wasm32"))]
pub mod migrations_sqlite;
pub mod models;
pub mod notifications;
pub mod oauth;
pub mod onboardings;
pub mod paywalls;
pub mod product_edits;
pub mod project_auth;
pub mod purchases;
pub mod rate_limit;
pub mod refund_control;
pub mod rest_v1;
pub mod schema;
pub mod schema_sqlite;
pub mod sdk_surface;
pub mod settings;
pub mod setup;
pub mod store_listings;
pub mod stripe;
pub mod stripe_connect;
pub mod targeting;
pub mod transactions;
pub mod web;
pub mod web_checkout;
pub mod webhook_delivery;
pub mod webhooks;
pub mod zod;

pub use client::{
    Client, ConnectError, DbError, DbErrorKind, DbFuture, Executor, FromValue, IntoValue, Param,
    Row, RowIndex, Statement, Transaction, Value, connect,
};
#[cfg(target_arch = "wasm32")]
pub use client::{d1_client, install_d1};
#[cfg(not(target_arch = "wasm32"))]
pub use client::{open_sqlite, open_sqlite_memory};
pub use schema::TABLES;
