//! FullRevenue's MCP server, in Rust.
//!
//! The crate is two layers:
//!
//! - [`tools`] maps the MCP tools to REST API v2 requests and validates their
//!   arguments; it depends on the [`FullRevenueApi`] trait, not on HTTP or on
//!   `rmcp`;
//! - [`server`] is the `rmcp` adapter that publishes the registry over stdio and
//!   shapes tool results.
//!
//! [`client`] is the native `reqwest` transport (the `native` feature). Tests use
//! an in-crate fake and never open a socket.
//!
//! Configuration is environment-only, like the hosted TypeScript MCP server:
//! `FULLREVENUE_API_KEY` (a secret key) and `FULLREVENUE_API_URL` (for self-hosted
//! servers; Cloud is the default). `--selftest` lists the tools and exits without
//! reading either variable.
//!
//! This crate follows the read-only slice from `prd/rust-migration/PRD.md` phase 5
//! and adds the read tools the v2 API serves plus the three write actions that
//! exist in `crates/fr-api`. OAuth and an HTTP transport are not here yet.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod api;
#[cfg(feature = "native")]
pub mod client;
pub mod server;
pub mod tools;

#[cfg(test)]
mod test_support;

/// FullRevenue Cloud's API, used when `FULLREVENUE_API_URL` is not set.
pub const DEFAULT_API_URL: &str = "https://up.vocostar.com";

pub use api::{ApiError, ApiFuture, FullRevenueApi};
#[cfg(feature = "native")]
pub use client::{ClientError, HttpApi};
pub use server::{INSTRUCTIONS, McpServer, SERVER_NAME};
pub use tools::{
    Environment, Metric, TOOL_NAMES, ToolError, ToolRegistry, ToolSpec, WRITE_TOOL_NAMES,
};
