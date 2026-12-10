// uq-handoff 1.0.0
//! Handing a job to the uQ app that owns it: a virus check to oysterAV (`oyst-cli scan`) and a
//! download to hauler (`hauler fetch`). Only the contract lives here (paths, exit codes, how the
//! answer reads), so every app reads oysterAV and hauler the same way; how an app runs the
//! program (sync, async, sandboxed, with a cancel) stays the app's. Vendored unchanged from uQ's
//! native/uq-handoff; needs `serde_json`. Contracts: uQ's compat/family.toml `oyst-scan` 1 and
//! hauler's `hauler fetch` (hauler-cli/src/fetch.rs).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

/// oysterAV's command-line program and the package that installs it.
pub const OYST_CLI: &str = "/usr/bin/oyst-cli";
pub const OYST_PACKAGE: &str = "oysterav";
/// `oyst-cli scan` exit codes (oysterAV's docs/cli/gui-contract.md): clean, threats found, an
/// error, another oysterAV job is running, the required pack (ClamAV) is missing.
pub const OYST_CLEAN: i32 = 0;
pub const OYST_THREATS: i32 = 1;
pub const OYST_ERROR: i32 = 2;
pub const OYST_BUSY: i32 = 3;
pub const OYST_NO_PACK: i32 = 5;
/// oysterAV runs one job at a time: when busy, ask again this often, this many times (5 min).
pub const OYST_BUSY_DELAY: Duration = Duration::from_secs(5);
pub const OYST_BUSY_TRIES: u32 = 60;

/// What the person is told when oysterAV isn't installed.
pub const OYST_MISSING: &str = "oysterAV isn't installed (oyst-cli not found; package: oysterav)";

/// `$<env_var>` when set (tests, odd installs), else `/usr/bin/oyst-cli`.
pub fn oyst_cli(env_var: &str) -> PathBuf {
    std::env::var_os(env_var).map_or_else(|| PathBuf::from(OYST_CLI), PathBuf::from)
}

/// One file oysterAV flagged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub threat: String,
}

/// What one `oyst-cli scan --ndjson` run said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanAnswer {
    Clean,
    Threats(Vec<Finding>),
    /// The scan could not run or finish; why, in at most 300 characters.
    Failed(String),
    /// Another oysterAV job is running: ask again later.
    Busy,
}

impl ScanAnswer {
    /// The threat names, each once, joined with ", "; empty unless `Threats`.
    pub fn threat_names(&self) -> String {
        let ScanAnswer::Threats(found) = self else {
            return String::new();
        };
        let mut names: Vec<&str> = Vec::new();
        for f in found {
            if !names.contains(&f.threat.as_str()) {
                names.push(&f.threat);
            }
        }
        names.join(", ")
    }
}

fn clip(s: &str) -> String {
    s.trim().chars().take(300).collect()
}

/// Reads a finished `oyst-cli scan --ndjson` run: its exit code, stdout and stderr. Only exit 0
/// with `clean: true` is clean; exit 1 is threats even when none is named; anything else could
/// not check, never clean. The reason shown is the first stderr line, else the first pack error.
pub fn read_scan(code: Option<i32>, stdout: &str, stderr: &str) -> ScanAnswer {
    let first_err = stderr.lines().find(|l| !l.trim().is_empty());
    match code {
        Some(OYST_BUSY) => return ScanAnswer::Busy,
        Some(OYST_NO_PACK) => {
            let why =
                first_err.unwrap_or("oysterAV has no ClamAV yet (its required pack is missing)");
            return ScanAnswer::Failed(clip(why));
        }
        _ => {}
    }
    let result = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .rfind(|v| v.get("event").and_then(Value::as_str) == Some("result"))
        .unwrap_or(Value::Null);
    let mut found: Vec<Finding> = result
        .get("findings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|f| Finding {
            path: f
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            threat: f
                .get("threat_name")
                .and_then(Value::as_str)
                .unwrap_or("unknown threat")
                .to_string(),
        })
        .collect();
    if code == Some(OYST_THREATS) && found.is_empty() {
        found.push(Finding {
            path: String::new(),
            threat: "unknown threat".into(),
        });
    }
    if !found.is_empty() {
        return ScanAnswer::Threats(found);
    }
    let pack_error = result
        .get("pack_errors")
        .and_then(Value::as_array)
        .and_then(|e| e.first())
        .and_then(|e| e.get("error").and_then(Value::as_str));
    if pack_error.is_none()
        && code == Some(OYST_CLEAN)
        && result.get("clean").and_then(Value::as_bool) == Some(true)
    {
        return ScanAnswer::Clean;
    }
    let why = first_err.or(pack_error);
    match (why, result.is_null()) {
        (Some(w), _) => ScanAnswer::Failed(clip(w)),
        (None, true) => ScanAnswer::Failed("oysterAV gave no result".into()),
        (None, false) => ScanAnswer::Failed("oysterAV could not finish the scan".into()),
    }
}

/// The percent of a `{"event":"progress","percent":N}` line, 0 to 100.
pub fn scan_percent(line: &str) -> Option<f64> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("event")?.as_str()? != "progress" {
        return None;
    }
    v.get("percent")?.as_f64().map(|p| p.clamp(0.0, 100.0))
}

/// hauler's program on PATH.
pub const HAULER: &str = "hauler";
/// `hauler fetch` exit codes.
pub const FETCH_DONE: i32 = 0;
pub const FETCH_FAILED: i32 = 1;
pub const FETCH_NOT_TAKEN: i32 = 2;
pub const FETCH_CANCELLED: i32 = 3;

/// `$<env_var>` when set (empty: hand-off off, None), else `hauler` on PATH.
pub fn hauler_program(env_var: &str) -> Option<String> {
    match std::env::var(env_var) {
        Ok(p) if p.is_empty() => None,
        Ok(p) => Some(p),
        Err(_) => Some(HAULER.into()),
    }
}

/// `fetch URL --to FILE --from SOURCE --json [--checksum sha256:HEX]`: the arguments after the
/// program for one hand-off.
pub fn fetch_args(
    url: &str,
    to: &Path,
    source: &str,
    sha256: Option<&str>,
) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> = vec!["fetch".into(), url.into(), "--to".into(), to.into()];
    a.extend(["--from", source, "--json"].map(Into::into));
    if let Some(sum) = sha256 {
        a.push("--checksum".into());
        a.push(format!("sha256:{sum}").into());
    }
    a
}

/// One line of `hauler fetch --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchEvent {
    Progress { received: u64, size: Option<u64> },
    Failed(String),
    Other,
}

pub fn read_fetch_line(line: &str) -> FetchEvent {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return FetchEvent::Other;
    };
    match v.get("event").and_then(Value::as_str) {
        Some("progress") => FetchEvent::Progress {
            received: v.get("received").and_then(Value::as_u64).unwrap_or(0),
            size: v.get("size").and_then(Value::as_u64),
        },
        Some("failed") => FetchEvent::Failed(
            v.get("error")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
        _ => FetchEvent::Other,
    }
}

/// What happened to a download offered to hauler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchOutcome {
    /// The file is at `--to`.
    Done,
    /// hauler isn't there, is too old, or doesn't take this app's downloads: download it yourself.
    NotTaken,
    /// Someone removed it in hauler: treat it as cancelled, don't download it yourself.
    Cancelled,
    /// hauler tried and failed (it keeps the download for a retry); its error, if it said one.
    Failed(Option<String>),
}

/// The outcome from `hauler fetch`'s exit code (None: killed, or never ran) and the last
/// `failed` event's error.
pub fn fetch_outcome(code: Option<i32>, error: Option<String>) -> FetchOutcome {
    match code {
        Some(FETCH_DONE) => FetchOutcome::Done,
        Some(FETCH_FAILED) => FetchOutcome::Failed(error.filter(|e| !e.is_empty())),
        Some(FETCH_CANCELLED) => FetchOutcome::Cancelled,
        // 2 is "not taken", and also what a hauler without `fetch` (before 0.3) answers.
        _ => FetchOutcome::NotTaken,
    }
}
