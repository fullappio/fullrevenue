//! The commands whose executors are not ported: `export`, `move`, `admin reset-password`, and the
//! RevenueCat/`verify`/`plan` import modes. Each one parses and validates its flags exactly like
//! `packages/importer/src/cli.ts` and `move/command.ts`, then exits 1 with what it still needs.
//! No network call and no database connection is made.

use std::collections::BTreeMap;

use crate::cli::{
    AdminArgs, AdminCommand, ExportArgs, MoveArgs, ResetPasswordArgs, fullrevenue_key_problem,
    import_token_problem,
};
use crate::{CliError, Writer};

/// `fullrevenue-cli export`.
pub fn export(
    args: ExportArgs,
    env: &BTreeMap<String, String>,
    _io: &mut Writer,
) -> Result<(), CliError> {
    let from = args
        .from_url
        .clone()
        .or_else(|| env.get("FULLREVENUE_FROM_URL").cloned())
        .or_else(|| env.get("FULLREVENUE_URL").cloned());
    let Some(_from) = from else {
        return Err(CliError::usage(
            "Usage: fullrevenue-cli export --from <server URL> [--out file.tar] [--include-secrets]",
        ));
    };
    let key = args
        .from_key
        .clone()
        .or_else(|| env.get("FULLREVENUE_FROM_KEY").cloned())
        .or_else(|| env.get("FULLREVENUE_API_KEY").cloned());
    let Some(key) = key else {
        return Err(CliError::usage(
            "Missing the secret key (FULLREVENUE_FROM_KEY).",
        ));
    };
    if let Some(problem) = fullrevenue_key_problem(&key) {
        return Err(CliError::usage(problem));
    }
    if args.include_secrets {
        let passphrase = env
            .get("FULLREVENUE_EXPORT_PASSPHRASE")
            .filter(|p| !p.is_empty());
        let Some(passphrase) = passphrase else {
            return Err(CliError::usage(
                "--include-secrets needs a passphrase (asked in a terminal, or FULLREVENUE_EXPORT_PASSPHRASE).",
            ));
        };
        if passphrase.len() < 12 {
            return Err(CliError::usage("Use at least 12 characters."));
        }
    }
    Err(CliError::failed(
        "Exporting a project is not ported to the Rust CLI yet: it needs the server's HTTP API (fr-api) to start the export and read every archive file. Nothing was written.",
    ))
}

/// `fullrevenue-cli move`.
pub fn move_project(
    args: MoveArgs,
    env: &BTreeMap<String, String>,
    _io: &mut Writer,
) -> Result<(), CliError> {
    let to = args
        .to
        .clone()
        .or_else(|| env.get("FULLREVENUE_TO_URL").cloned());
    let from = args
        .from_url
        .clone()
        .or_else(|| env.get("FULLREVENUE_FROM_URL").cloned());
    if to.is_none() || (from.is_none() && args.from_archive.is_none()) {
        return Err(CliError::usage(
            "Usage: fullrevenue-cli move --from <old server URL> --to <new server URL> [--dry-run] [--finish]\n       fullrevenue-cli move --from-archive <export.tar> --to <new server URL>",
        ));
    }
    if args.from_archive.is_some() && args.finish {
        return Err(CliError::usage(
            "--finish needs --from <server>: an archive file cannot be paused or forward traffic.",
        ));
    }
    let from_key = args
        .from_key
        .clone()
        .or_else(|| env.get("FULLREVENUE_FROM_KEY").cloned());
    let token = args
        .to_token
        .clone()
        .or_else(|| env.get("FULLREVENUE_TO_TOKEN").cloned());
    if (args.from_archive.is_none() && from_key.is_none()) || token.is_none() {
        return Err(CliError::usage(
            "Missing keys. In a terminal the CLI asks for them; otherwise set FULLREVENUE_FROM_KEY and FULLREVENUE_TO_TOKEN.",
        ));
    }
    if args.from_archive.is_none()
        && let Some(key) = &from_key
        && let Some(problem) = fullrevenue_key_problem(key)
    {
        return Err(CliError::usage(problem));
    }
    if let Some(token) = &token
        && let Some(problem) = import_token_problem(token)
    {
        return Err(CliError::usage(problem));
    }
    Err(CliError::failed(
        "Moving a project is not ported to the Rust CLI yet: it needs the source and target servers' HTTP API (fr-api) and the import endpoints. Nothing was moved.",
    ))
}

/// `fullrevenue-cli admin reset-password`.
pub fn admin(
    args: AdminArgs,
    env: &BTreeMap<String, String>,
    _io: &mut Writer,
) -> Result<(), CliError> {
    match args.command {
        AdminCommand::ResetPassword(reset) => reset_password(reset, env),
    }
}

fn reset_password(args: ResetPasswordArgs, env: &BTreeMap<String, String>) -> Result<(), CliError> {
    let url = args
        .database_url
        .clone()
        .or_else(|| env.get("DATABASE_URL").cloned());
    if url.is_none() {
        return Err(CliError::usage(
            "Set DATABASE_URL (or --database-url) to the FullRevenue server's SQLite database file. With Docker, run it inside the server container, which has DATABASE_URL: docker compose exec fullrevenue fullrevenue-cli admin reset-password <email>",
        ));
    }
    if let Some(password) = &args.password
        && password.len() < 8
    {
        return Err(CliError::failed(
            "The password needs at least 8 characters.",
        ));
    }
    Err(CliError::failed(
        "Changing a password is not ported to the Rust CLI yet: it needs database access (fr-db). Nothing was changed.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cli;
    use clap::Parser;

    fn parse(args: &[&str]) -> crate::Output {
        let mut all = vec!["fullrevenue-cli"];
        all.extend_from_slice(args);
        let env = BTreeMap::new();
        crate::execute(all, env)
    }

    #[test]
    fn export_without_a_server_is_a_usage_error() {
        let out = parse(&["export"]);
        assert_eq!(out.code, 2);
        assert!(
            out.err
                .contains("Usage: fullrevenue-cli export --from <server URL>")
        );
        assert!(out.out.is_empty());
    }

    #[test]
    fn export_with_flags_says_the_http_executor_is_not_ported() {
        let out = parse(&[
            "export",
            "--from",
            "https://fr.example.com",
            "--from-key",
            "sk_abc",
        ]);
        assert_eq!(out.code, 1);
        assert!(
            out.err
                .starts_with("Failed: Exporting a project is not ported")
        );
    }

    #[test]
    fn export_checks_the_key_and_the_passphrase() {
        let out = parse(&[
            "export",
            "--from",
            "https://fr.example.com",
            "--from-key",
            "appl_public",
        ]);
        assert_eq!(out.code, 2);
        assert!(out.err.contains("not a FullRevenue secret key"));
        let out = parse(&[
            "export",
            "--from",
            "https://fr.example.com",
            "--from-key",
            "sk_abc",
            "--include-secrets",
        ]);
        assert_eq!(out.code, 2);
        assert!(out.err.contains("needs a passphrase"));
    }

    #[test]
    fn move_needs_a_target_and_a_source() {
        let out = parse(&["move"]);
        assert_eq!(out.code, 2);
        assert!(out.err.contains("Usage: fullrevenue-cli move"));
        let out = parse(&[
            "move",
            "--from-archive",
            "a.tar",
            "--to",
            "https://fr.example.com",
            "--finish",
        ]);
        assert_eq!(out.code, 2);
        assert!(out.err.contains("--finish needs --from <server>"));
    }

    #[test]
    fn move_needs_an_import_token_before_the_stub() {
        let out = parse(&[
            "move",
            "--from",
            "https://old.example.com",
            "--to",
            "https://new.example.com",
            "--from-key",
            "sk_abc",
        ]);
        assert_eq!(out.code, 2);
        assert!(out.err.contains("Missing keys."));
        let token = format!("fri_{}", "a".repeat(64));
        let out = parse(&[
            "move",
            "--from",
            "https://old.example.com",
            "--to",
            "https://new.example.com",
            "--from-key",
            "sk_abc",
            "--to-token",
            &token,
        ]);
        assert_eq!(out.code, 1);
        assert!(
            out.err
                .starts_with("Failed: Moving a project is not ported")
        );
    }

    #[test]
    fn admin_reset_password_needs_a_database_before_the_stub() {
        let out = parse(&["admin", "reset-password", "owner@example.com"]);
        assert_eq!(out.code, 2);
        assert!(out.err.contains("Set DATABASE_URL"));
        let out = parse(&[
            "admin",
            "reset-password",
            "owner@example.com",
            "--database-url",
            "/data/fullrevenue.db",
        ]);
        assert_eq!(out.code, 1);
        assert!(
            out.err
                .starts_with("Failed: Changing a password is not ported")
        );
    }

    #[test]
    fn every_command_parses_with_clap() {
        // The clap types are the CLI's public surface: these all parse before any executor runs.
        assert!(Cli::try_parse_from(["fullrevenue-cli", "import", "--from", "a.tar"]).is_ok());
        assert!(Cli::try_parse_from(["fullrevenue-cli", "export", "--from", "https://x"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "fullrevenue-cli",
                "move",
                "--from-archive",
                "a.tar",
                "--to",
                "https://x",
                "--to-token",
                "fri_x"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["fullrevenue-cli", "admin", "reset-password", "a@b.c"]).is_ok()
        );
        assert!(
            Cli::try_parse_from(["fullrevenue-cli", "import", "verify", "--rc-project", "p"])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from(["fullrevenue-cli", "import", "plan", "--to", "https://x"]).is_ok()
        );
    }
}
