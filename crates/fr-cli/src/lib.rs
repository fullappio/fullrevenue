//! `fullrevenue-cli`: the Rust command line, ported from `packages/importer/src/cli.ts`.
//!
//! What works today: `fullrevenue-cli import --from <archive>` reads a FullRevenue export (`.tar` or
//! `.tar.gz`), checks every file, row count and checksum with [`fr_importer`], opens the encrypted
//! secrets when a passphrase is given, prints the plan/report, and keeps a resumable state file.
//! `--ids` takes the report `import verify --json` writes (or a plain id list) and says which
//! customers a re-import would match.
//!
//! Everything that needs a database or another server is a stub that validates its flags and then
//! says so: loading rows into the database (the real `import`), `export`, `move`, and
//! `admin reset-password`. The HTTP and SQL executors live in `fr-api`/`fr-db` and are not wired
//! here yet.
//!
//! Exit codes match the TypeScript CLI: 0 success, 1 a failed run, 2 a usage error, 130 cancelled
//! at a prompt (this build prompts for nothing).

#![forbid(unsafe_code)]

pub mod cli;
pub mod error;
pub mod import;
pub mod state;
pub mod stubs;

use std::collections::BTreeMap;
use std::ffi::OsString;

use clap::Parser;

pub use cli::{AdminArgs, Cli, Command, ExportArgs, ImportArgs, MoveArgs};
pub use error::CliError;

/// What one invocation wrote, and its exit code. Keeping it in memory makes the CLI testable
/// without a terminal or process exit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// Runs one invocation with an explicit environment (tests pass their own; `run` uses the
/// process's). Nothing here touches the network or a database.
pub fn execute<I, S>(args: I, env: BTreeMap<String, String>) -> Output
where
    I: IntoIterator<Item = S>,
    S: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) => {
            use clap::error::ErrorKind;
            return match err.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => Output {
                    code: 0,
                    out: err.to_string(),
                    err: String::new(),
                },
                _ => Output {
                    code: 2,
                    out: String::new(),
                    err: err.to_string(),
                },
            };
        }
    };
    let mut io = Writer::default();
    let result = match cli.command {
        Command::Import(args) => import::run(args, &env, &mut io),
        Command::Export(args) => stubs::export(args, &env, &mut io),
        Command::Move(args) => stubs::move_project(args, &env, &mut io),
        Command::Admin(args) => stubs::admin(args, &env, &mut io),
    };
    match result {
        Ok(()) => Output {
            code: 0,
            out: io.out,
            err: io.err,
        },
        Err(CliError::Usage(message)) => {
            io.err.push_str(&message);
            io.err.push('\n');
            Output {
                code: 2,
                out: io.out,
                err: io.err,
            }
        }
        Err(CliError::Failed(message)) => {
            io.err.push_str("Failed: ");
            io.err.push_str(&message);
            io.err.push('\n');
            Output {
                code: 1,
                out: io.out,
                err: io.err,
            }
        }
        Err(CliError::Cancelled) => Output {
            code: 130,
            out: io.out,
            err: io.err,
        },
    }
}

/// Reads the process arguments and environment and prints what `execute` collected.
pub fn run() -> i32 {
    let env = std::env::vars().collect::<BTreeMap<_, _>>();
    let output = execute(std::env::args_os(), env);
    print!("{}", output.out);
    eprint!("{}", output.err);
    output.code
}

/// The two streams a command writes to, kept as strings for the tests.
#[derive(Debug, Default)]
pub struct Writer {
    pub out: String,
    pub err: String,
}

impl Writer {
    pub fn line(&mut self, text: impl AsRef<str>) {
        self.out.push_str(text.as_ref());
        self.out.push('\n');
    }

    pub fn blank(&mut self) {
        self.out.push('\n');
    }
}
