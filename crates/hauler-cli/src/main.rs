use std::process::ExitCode;

use clap::{Parser, Subcommand};
use hauler_engine::header::{HeaderName, HeaderValue};

mod autostart;
mod browser;
mod config;
mod curl;
mod fetch;
mod get;
mod json;
mod native_host;
mod password;
mod queue;
mod remote;
mod scan;
mod storage;
mod tidy;
mod track;

/// Fast, resumable downloads over parallel connections.
#[derive(Parser)]
#[command(name = "hauler", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Get(get::GetArgs),
    Add(remote::AddArgs),
    Fetch(fetch::FetchArgs),
    Track(track::TrackArgs),
    /// curl, for saving files: a plain download goes through hauler, anything else to curl.
    #[command(disable_help_flag = true)]
    Curl {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    #[command(alias = "ls")]
    List(queue::ListArgs),
    /// Pause downloads.
    Pause(remote::IdsArgs),
    /// Resume paused or failed downloads.
    Resume(remote::IdsArgs),
    #[command(alias = "rm")]
    Remove(tidy::RemoveArgs),
    Clear(tidy::ClearArgs),
    ForgetHeaders(queue::ForgetArgs),
    Relink(remote::RelinkArgs),
    Login(remote::LoginArgs),
    Limit(remote::LimitArgs),
    Priority(remote::PriorityArgs),
    /// Follow downloads live.
    Watch,
    /// Show what the daemon is doing.
    Status(queue::StatusArgs),
    Config(config::ConfigArgs),
    Storage(storage::StorageArgs),
    Cleanup(storage::CleanupArgs),
    Scan(scan::ScanArgs),
    /// Hauler's browser extension for Chromium-family browsers.
    Browser(browser::BrowserArgs),
    /// The browser extension's native helper (started by the browser).
    #[command(hide = true)]
    NativeHost {
        /// What the browser passes (the extension's origin); not used.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

pub(crate) fn parse_size(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let (num, mult) = match s.char_indices().last() {
        Some((i, c)) if c.eq_ignore_ascii_case(&'k') => (&s[..i], 1024),
        Some((i, c)) if c.eq_ignore_ascii_case(&'m') => (&s[..i], 1024 * 1024),
        Some((i, c)) if c.eq_ignore_ascii_case(&'g') => (&s[..i], 1024 * 1024 * 1024),
        _ => (s, 1),
    };
    num.parse::<u64>().ok().and_then(|n| n.checked_mul(mult)).ok_or_else(|| format!("not a size: {s}"))
}

pub(crate) fn parse_header(s: &str) -> Result<(HeaderName, HeaderValue), String> {
    let (name, value) = s.split_once(':').ok_or("expected 'Name: value'")?;
    let name = HeaderName::from_bytes(name.trim().as_bytes()).map_err(|e| e.to_string())?;
    let value = HeaderValue::from_str(value.trim()).map_err(|e| e.to_string())?;
    Ok((name, value))
}

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    // Exit quietly when piped into `head` and the like, as other CLI tools do.
    // SAFETY: called before any other threads touch signal handling.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    // uQ's log format and a crash record on a panic (uQ's native/uq-diag).
    hauler_ipc::uq_diag::init_with(
        "hauler",
        tracing_subscriber::EnvFilter::try_from_env("HAULER_LOG").unwrap_or_else(|_| "warn".into()),
    );
    match Cli::parse().command {
        Command::Get(args) => get::run(args).await,
        Command::Add(args) => remote::add(args).await,
        Command::Fetch(args) => fetch::run(args).await,
        Command::Track(args) => track::run(args).await,
        Command::Curl { args } => curl::run(args).await,
        Command::Browser(args) => browser::run(args),
        Command::NativeHost { .. } => native_host::run().await,
        Command::List(args) => queue::list(args).await,
        Command::Pause(args) => remote::pause(args).await,
        Command::Resume(args) => remote::resume(args).await,
        Command::Remove(args) => tidy::remove(args).await,
        Command::Clear(args) => tidy::clear(args).await,
        Command::ForgetHeaders(args) => queue::forget_headers(args).await,
        Command::Relink(args) => remote::relink(args).await,
        Command::Login(args) => remote::login(args).await,
        Command::Limit(args) => remote::limit(args).await,
        Command::Priority(args) => remote::priority(args).await,
        Command::Watch => remote::watch().await,
        Command::Status(args) => queue::status(args).await,
        Command::Config(args) => config::run(args).await,
        Command::Storage(args) => storage::storage(args).await,
        Command::Cleanup(args) => storage::cleanup(args).await,
        Command::Scan(args) => scan::run(args).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("512K"), Ok(512 * 1024));
        assert_eq!(parse_size("4m"), Ok(4 * 1024 * 1024));
        assert_eq!(parse_size("100"), Ok(100));
        assert!(parse_size("lots").is_err());
        assert!(parse_size("99999999999G").is_err(), "overflow");
    }

    #[test]
    fn headers() {
        let (n, v) = parse_header("Cookie: a=b; c=d").unwrap();
        assert_eq!(n.as_str(), "cookie");
        assert_eq!(v, "a=b; c=d");
        assert!(parse_header("nocolon").is_err());
    }
}
