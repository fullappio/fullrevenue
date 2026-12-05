//! The command line itself: every command and flag, with the names `packages/importer/src/cli.ts`
//! and its `move/command.ts` use.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// `fullrevenue-cli` — migrations, moves and exports.
#[derive(Debug, Parser)]
#[command(
    name = "fullrevenue-cli",
    version,
    about = "Migrate a RevenueCat project, move or export FullRevenue projects, and verify migration archives.",
    long_about = "Migrate a RevenueCat project, move or export FullRevenue projects, and verify migration archives.\n\n\
                  import --from <archive> verifies an export offline (files, row counts, checksums and encrypted\n\
                  secrets) and prints its plan. Applying rows needs the server's database executor, which is not\n\
                  ported to this CLI yet; export, move and admin reset-password are stubs that validate their flags\n\
                  and say what they still need.",
    arg_required_else_help = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

// One enum built once per process; clap's derive works on plain `Args` structs, so the large
// `ImportArgs` stays inline instead of being boxed.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Verify an export archive (and, later, load it into a server).
    Import(ImportArgs),
    /// Save a project as a .tar archive (needs the server HTTP API; not ported).
    Export(ExportArgs),
    /// Move a project between servers, or from an archive (needs the servers' HTTP API; not ported).
    Move(MoveArgs),
    /// Self-host administration (needs database access; not ported).
    Admin(AdminArgs),
}

/// `fullrevenue-cli import`.
#[derive(Debug, Args)]
pub struct ImportArgs {
    /// An archive written by `fullrevenue-cli export`, as .tar or .tar.gz.
    #[arg(long, value_name = "ARCHIVE", conflicts_with = "from_revenuecat")]
    pub from: Option<PathBuf>,

    /// Import from RevenueCat's API (needs the HTTP clients; not ported).
    #[arg(long)]
    pub from_revenuecat: bool,

    /// The export passphrase, for an archive with encrypted secrets (or FULLREVENUE_EXPORT_PASSPHRASE).
    #[arg(long, value_name = "PASSPHRASE", num_args = 0..=1, default_missing_value = "", requires = "from")]
    pub passphrase: Option<String>,

    /// Read and verify the archive, then print the plan; write nothing to a database.
    #[arg(long)]
    pub dry_run: bool,

    /// State file for resuming (default: ./fullrevenue-import-<project id>.json).
    #[arg(long, value_name = "FILE")]
    pub state: Option<PathBuf>,

    /// Ignore the state file and start over.
    #[arg(long)]
    pub restart: bool,

    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,

    /// Import only these customers: the report from `import verify --json`, a JSON id array, or one id per line.
    #[arg(long, value_name = "FILE", requires = "from")]
    pub ids: Option<PathBuf>,

    /// `import verify` / `import plan` (need the RevenueCat and FullRevenue HTTP clients; not ported).
    #[command(subcommand)]
    pub command: Option<ImportCommand>,

    /// RevenueCat secret API key (v2, sk_... or atk_...).
    #[arg(long, value_name = "KEY", requires = "from_revenuecat")]
    pub rc_key: Option<String>,

    /// RevenueCat project id (proj...).
    #[arg(long, value_name = "ID", requires = "from_revenuecat")]
    pub rc_project: Option<String>,

    /// Another RevenueCat API host (tests, proxies).
    #[arg(long, value_name = "URL", requires = "from_revenuecat")]
    pub rc_url: Option<String>,

    /// The FullRevenue server to import into.
    #[arg(long, value_name = "URL", requires = "from_revenuecat")]
    pub to: Option<String>,

    /// A FullRevenue secret key for the target project.
    #[arg(long, value_name = "KEY", requires = "from_revenuecat")]
    pub to_key: Option<String>,

    /// The FullRevenue project id (default: the key's project).
    #[arg(long, value_name = "ID", requires = "from_revenuecat")]
    pub to_project: Option<String>,

    /// Customers fetched in parallel (default 4; RevenueCat allows 480 requests a minute).
    #[arg(long, value_name = "N", requires = "from_revenuecat")]
    pub concurrency: Option<usize>,

    /// Import only the first N customers (a trial run).
    #[arg(long, value_name = "N", requires = "from_revenuecat")]
    pub limit: Option<usize>,

    /// Customers per page and per import call (default 50, at most 100).
    #[arg(long, value_name = "N", requires = "from_revenuecat")]
    pub page_size: Option<usize>,

    /// Google purchase tokens: a CSV with purchase_token and order_id, or app_user_id and product_id.
    #[arg(long, value_name = "CSV", requires = "from_revenuecat")]
    pub google_tokens: Option<PathBuf>,

    /// Keep FullRevenue's own SDK keys instead of RevenueCat's.
    #[arg(long, requires = "from_revenuecat")]
    pub no_public_keys: bool,

    /// Record lifecycle events and send webhooks for imported purchases (default: none).
    #[arg(long, requires = "from_revenuecat")]
    pub emit_events: bool,
}

#[derive(Debug, Subcommand)]
pub enum ImportCommand {
    /// Compare access per customer between RevenueCat and FullRevenue (needs HTTP; not ported).
    Verify(VerifyArgs),
    /// Print the cutover steps for a project (needs HTTP; not ported).
    Plan(PlanArgs),
}

/// `fullrevenue-cli import verify`.
#[derive(Debug, Args)]
pub struct VerifyArgs {
    /// RevenueCat secret API key (v2, sk_... or atk_...).
    #[arg(long, value_name = "KEY")]
    pub rc_key: Option<String>,
    /// RevenueCat project id (proj...).
    #[arg(long, value_name = "ID")]
    pub rc_project: Option<String>,
    /// Another RevenueCat API host (tests, proxies).
    #[arg(long, value_name = "URL")]
    pub rc_url: Option<String>,
    /// The FullRevenue server.
    #[arg(long, value_name = "URL")]
    pub to: Option<String>,
    /// A FullRevenue secret key for the target project.
    #[arg(long, value_name = "KEY")]
    pub to_key: Option<String>,
    /// The FullRevenue project id (default: the key's project).
    #[arg(long, value_name = "ID")]
    pub to_project: Option<String>,
    /// Customers checked in parallel (default 4).
    #[arg(long, value_name = "N")]
    pub concurrency: Option<usize>,
    /// Check only the first N customers.
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `fullrevenue-cli import plan`.
#[derive(Debug, Args)]
pub struct PlanArgs {
    /// The FullRevenue server.
    #[arg(long, value_name = "URL")]
    pub to: Option<String>,
    /// A FullRevenue secret key for the target project.
    #[arg(long, value_name = "KEY")]
    pub to_key: Option<String>,
    /// The FullRevenue project id (default: the key's project).
    #[arg(long, value_name = "ID")]
    pub to_project: Option<String>,
    /// RevenueCat project id, for the printed commands.
    #[arg(long, value_name = "ID")]
    pub rc_project: Option<String>,
    /// Print the steps as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `fullrevenue-cli move`.
#[derive(Debug, Args)]
pub struct MoveArgs {
    /// The server the project is on now (or FULLREVENUE_FROM_URL).
    #[arg(long = "from", value_name = "URL", conflicts_with = "from_archive")]
    pub from_url: Option<String>,
    /// A secret API key of the project on --from (or FULLREVENUE_FROM_KEY).
    #[arg(long = "from-key", value_name = "KEY")]
    pub from_key: Option<String>,
    /// An archive from `fullrevenue-cli export` instead of --from.
    #[arg(long = "from-archive", value_name = "FILE")]
    pub from_archive: Option<PathBuf>,
    /// The server the project moves to (or FULLREVENUE_TO_URL).
    #[arg(long, value_name = "URL")]
    pub to: Option<String>,
    /// An import token from --to (Receive a project, fri_...; or FULLREVENUE_TO_TOKEN).
    #[arg(long = "to-token", value_name = "TOKEN")]
    pub to_token: Option<String>,
    /// Export and show what would change on the target (rows per table); write nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Pause writes on --from, copy again, verify, go live on --to, forward --from there.
    #[arg(long)]
    pub finish: bool,
    /// State file for resuming (default: ./fullrevenue-move-<from>-to-<to>.json).
    #[arg(long, value_name = "FILE")]
    pub state: Option<PathBuf>,
    /// Replace a moved-away copy of the project that is still on --to.
    #[arg(long)]
    pub replace: bool,
    /// Ignore the state file and start over.
    #[arg(long)]
    pub restart: bool,
    /// Print the plan, verification and report as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `fullrevenue-cli export`.
#[derive(Debug, Args)]
pub struct ExportArgs {
    /// The server the project is on (or FULLREVENUE_FROM_URL / FULLREVENUE_URL).
    #[arg(long = "from", value_name = "URL")]
    pub from_url: Option<String>,
    /// A secret API key of the project (or FULLREVENUE_FROM_KEY / FULLREVENUE_API_KEY).
    #[arg(long = "from-key", value_name = "KEY")]
    pub from_key: Option<String>,
    /// Where to save the .tar (default: ./fullrevenue-<project>-<date>.tar).
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
    /// Include store keys and webhook secrets, encrypted with a passphrase (or FULLREVENUE_EXPORT_PASSPHRASE).
    #[arg(long)]
    pub include_secrets: bool,
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
}

/// `fullrevenue-cli admin`.
#[derive(Debug, Args)]
pub struct AdminArgs {
    #[command(subcommand)]
    pub command: AdminCommand,
}

#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Set a password directly in the server's database (needs the DB executor; not ported).
    ResetPassword(ResetPasswordArgs),
}

/// `fullrevenue-cli admin reset-password`.
#[derive(Debug, Args)]
pub struct ResetPasswordArgs {
    /// The account's email.
    pub email: String,
    /// The new password (default: generated and printed once).
    #[arg(long, value_name = "PASSWORD")]
    pub password: Option<String>,
    /// The server's database URL (or DATABASE_URL).
    #[arg(long = "database-url", value_name = "URL")]
    pub database_url: Option<String>,
}

/// The `--rc-key` prefixes the TypeScript CLI accepts.
pub fn revenuecat_key_ok(key: &str) -> bool {
    key.starts_with("sk_") || key.starts_with("atk_")
}

/// A FullRevenue secret key for `move`/`export`.
pub fn fullrevenue_key_problem(key: &str) -> Option<&'static str> {
    (!key.starts_with("sk_")).then_some("That is not a FullRevenue secret key (sk_…). Create one in the source project's API keys page.")
}

/// An import token for `move`.
pub fn import_token_problem(token: &str) -> Option<&'static str> {
    let valid = token.len() == 68
        && token.starts_with("fri_")
        && token[4..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    (!valid).then_some(
        "That is not an import token (fri_…). Create one on the destination: Receive a project.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_checked_like_the_typescript_cli() {
        assert!(revenuecat_key_ok("sk_abc"));
        assert!(revenuecat_key_ok("atk_abc"));
        assert!(!revenuecat_key_ok("appl_public"));
        assert!(fullrevenue_key_problem("sk_abc").is_none());
        assert!(
            fullrevenue_key_problem("appl_public")
                .unwrap()
                .contains("not a FullRevenue secret key")
        );
        let token = format!("fri_{}", "a".repeat(64));
        assert!(import_token_problem(&token).is_none());
        assert!(
            import_token_problem("fri_short")
                .unwrap()
                .contains("not an import token")
        );
        assert!(import_token_problem(&format!("fri_{}", "A".repeat(64))).is_some());
    }
}
