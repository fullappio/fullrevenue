//! `fullrevenue-mcp`: serve FullRevenue's MCP tools over stdio.
//!
//! The binary only wires environment and stdio; the tools and their schemas live
//! in the library so tests and `--selftest` use exactly what a client sees.
//!
//! ```text
//! FULLREVENUE_API_KEY=sk_... fullrevenue-mcp
//! fullrevenue-mcp --selftest
//! fullrevenue-mcp --selftest --json
//! ```
//!
//! stdout is the MCP channel: only the SDK writes protocol messages there.
//! Diagnostics and startup failures go to stderr.

#![forbid(unsafe_code)]

use std::process::ExitCode;
use std::sync::Arc;

use fr_mcp::McpServer;
use fr_mcp::client::HttpApi;
use fr_mcp::tools::ToolRegistry;
use rmcp::ServiceExt;

const HELP: &str = "\
fullrevenue-mcp - FullRevenue's MCP server (tools over stdio)

Usage:
  fullrevenue-mcp [--selftest [--json]] [--help] [--version]

Environment:
  FULLREVENUE_API_KEY   Secret API key (sk_...); required to serve.
  FULLREVENUE_API_URL   FullRevenue server (default https://up.vocostar.com).

--selftest lists the tools and exits without reading the environment.";

#[derive(Debug, Default)]
struct Cli {
    selftest: bool,
    json: bool,
    help: bool,
    version: bool,
}

fn parse_cli(args: impl Iterator<Item = String>) -> Result<Cli, String> {
    let mut cli = Cli::default();
    for arg in args {
        match arg.as_str() {
            "--selftest" => cli.selftest = true,
            "--json" => cli.json = true,
            "--help" | "-h" => cli.help = true,
            "--version" | "-V" => cli.version = true,
            other => return Err(format!("unknown argument \"{other}\"")),
        }
    }
    if cli.json && !cli.selftest {
        return Err("--json is only used with --selftest".to_owned());
    }
    Ok(cli)
}

fn print_selftest(json: bool) {
    let registry = ToolRegistry::all();
    if json {
        let value = registry.json();
        println!(
            "{}",
            serde_json::to_string_pretty(&value).expect("the registry is serializable")
        );
        return;
    }
    println!(
        "fullrevenue-mcp {}: {} tools",
        env!("CARGO_PKG_VERSION"),
        registry.specs().len()
    );
    for spec in registry.specs() {
        println!("  {:<18} {}", spec.name, spec.title);
    }
    eprintln!(
        "Run without --selftest to serve over stdio; set FULLREVENUE_API_KEY \
         and optionally FULLREVENUE_API_URL."
    );
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match parse_cli(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("fullrevenue-mcp: {message}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };

    if cli.help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if cli.version {
        println!("fullrevenue-mcp {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if cli.selftest {
        print_selftest(cli.json);
        return ExitCode::SUCCESS;
    }

    let api = match HttpApi::from_env() {
        Ok(api) => api,
        Err(error) => {
            eprintln!("fullrevenue-mcp: {error}");
            return ExitCode::from(2);
        }
    };

    let server = McpServer::new(Arc::new(api));
    let service = match server.serve(rmcp::transport::stdio()).await {
        Ok(service) => service,
        Err(error) => {
            eprintln!("fullrevenue-mcp: could not start on stdio: {error}");
            return ExitCode::FAILURE;
        }
    };
    match service.waiting().await {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fullrevenue-mcp: the stdio connection ended with an error: {error}");
            ExitCode::FAILURE
        }
    }
}
