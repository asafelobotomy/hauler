//! `hauler config`: show or change the daemon's settings.
//!
//! `config show [--json]` prints them with what each accepts; `config set
//! <key> <value> [--dry-run] [--json]` changes one, checking the value as the
//! daemon does. The old flag form (`config --max-active 5`) still works.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, bail};
use clap::{ArgAction, Args, Subcommand};
use hauler_ipc::{Handoff, Settings, SettingsPatch, TaskInfo, TaskState};
use indicatif::HumanBytes;
use serde_json::{Value, json};

use crate::json::{self, Change, Plan};
use crate::parse_size;
use crate::remote::connect;

/// Show or change daemon settings.
#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct ConfigArgs {
    #[command(subcommand)]
    command: Option<ConfigCommand>,
    /// Downloads running at once.
    #[arg(long)]
    max_active: Option<u32>,
    /// Default connections per download.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=32))]
    connections: Option<u16>,
    /// Default download directory.
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Pause while on a metered connection.
    #[arg(long, action = ArgAction::Set)]
    pause_on_metered: Option<bool>,
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print every setting.
    Show {
        #[arg(long)]
        json: bool,
    },
    /// Change one setting.
    Set {
        /// One of: max_active, connections, global_limit, download_dir, pause_on_metered, history_days,
        /// scrub_headers, https_only, min_free, scan_downloads, handoff_apps, handoff_browser, handoff_system
        /// (off, headless, window; ask for the browser only), proxy (empty, none, or http://, socks5://...),
        /// categories, quiet_hours (HH:MM-HH:MM, or empty), quiet_limit (0 holds downloads), extract,
        /// when_done (none, suspend, poweroff).
        key: String,
        value: String,
        /// Print what would change, and change nothing.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
}

/// Each setting: name, kind, smallest and largest value (for numbers).
const SCHEMA: &[(&str, &str, Option<u64>, Option<u64>)] = &[
    ("max_active", "int", Some(1), None),
    ("connections", "int", Some(1), Some(32)),
    ("global_limit", "size", Some(0), None),
    ("download_dir", "dir", None, None),
    ("pause_on_metered", "bool", None, None),
    ("history_days", "int", Some(0), Some(36_500)),
    ("scrub_headers", "bool", None, None),
    ("https_only", "bool", None, None),
    ("min_free", "size", Some(0), None),
    ("scan_downloads", "bool", None, None),
    ("handoff_apps", "choice", None, None),
    ("handoff_browser", "choice", None, None),
    ("handoff_system", "choice", None, None),
    ("proxy", "text", None, None),
    ("categories", "bool", None, None),
    ("quiet_hours", "text", None, None),
    ("quiet_limit", "size", Some(0), None),
    ("extract", "bool", None, None),
    ("when_done", "choice", None, None),
];

pub async fn run(args: ConfigArgs) -> anyhow::Result<ExitCode> {
    match args.command {
        Some(ConfigCommand::Show { json }) => json::run(json, show(json)).await,
        Some(ConfigCommand::Set { key, value, dry_run, json }) => json::run(json, set(key, value, dry_run, json)).await,
        None => legacy(args.max_active, args.connections, args.dir, args.pause_on_metered).await,
    }
}

fn values(s: &Settings) -> Value {
    json!({
        "max_active": s.max_active,
        "connections": s.connections,
        "global_limit": s.global_limit,
        "download_dir": s.download_dir,
        "pause_on_metered": s.pause_on_metered,
        "history_days": s.history_days,
        "scrub_headers": s.scrub_headers,
        "https_only": s.https_only,
        "min_free": s.min_free,
        "scan_downloads": s.scan_downloads,
        "handoff_apps": s.handoff_apps.as_str(),
        "handoff_browser": s.handoff_browser.as_str(),
        "handoff_system": s.handoff_system.as_str(),
        "proxy": s.proxy,
        "categories": s.categories,
        "quiet_hours": s.quiet_hours,
        "quiet_limit": s.quiet_limit,
        "extract": s.extract,
        "when_done": s.when_done,
    })
}

fn schema() -> Value {
    SCHEMA.iter().map(|(key, kind, min, max)| json!({ "key": key, "kind": kind, "min": min, "max": max })).collect()
}

async fn show(as_json: bool) -> anyhow::Result<ExitCode> {
    let s = connect().await?.settings().await?;
    if as_json {
        return Ok(json::ok(json!({
            "settings": values(&s),
            "defaults": values(&Settings::defaults(&hauler_ipc::default_download_dir())),
            "schema": schema(),
        })));
    }
    let size = |n: u64| if n == 0 { "none".to_string() } else { format!("{}", HumanBytes(n)) };
    println!("max_active        {}", s.max_active);
    println!("connections       {}", s.connections);
    println!(
        "global_limit      {}",
        if s.global_limit == 0 { "none".into() } else { format!("{}/s", HumanBytes(s.global_limit)) }
    );
    println!("download_dir      {}", s.download_dir);
    println!("pause_on_metered  {}", s.pause_on_metered);
    println!("history_days      {}", if s.history_days == 0 { "forever".into() } else { s.history_days.to_string() });
    println!("scrub_headers     {}", s.scrub_headers);
    println!("https_only        {}", s.https_only);
    println!("min_free          {}", size(s.min_free));
    println!("scan_downloads    {}", s.scan_downloads);
    println!("handoff_apps      {}", s.handoff_apps.as_str());
    println!("handoff_browser   {}", s.handoff_browser.as_str());
    println!("handoff_system    {}", s.handoff_system.as_str());
    println!("proxy             {}", if s.proxy.is_empty() { "system" } else { &s.proxy });
    println!("categories        {}", s.categories);
    println!("quiet_hours       {}", if s.quiet_hours.is_empty() { "none" } else { &s.quiet_hours });
    println!("extract           {}", s.extract);
    println!("when_done         {}", if s.when_done.is_empty() { "none" } else { &s.when_done });
    println!(
        "quiet_limit       {}",
        if s.quiet_limit == 0 { "hold".into() } else { format!("{}/s", HumanBytes(s.quiet_limit)) }
    );
    Ok(ExitCode::SUCCESS)
}

fn parse_bool(text: &str) -> anyhow::Result<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => bail!("{text:?} is not true or false"),
    }
}

/// A hand-off mode; `ask` only where a person can answer (the browser's downloads).
fn handoff(text: &str, ask: bool) -> anyhow::Result<Handoff> {
    match Handoff::parse(&text.to_ascii_lowercase()) {
        Some(Handoff::Ask) if !ask => bail!("ask is only for browser downloads; use off, headless or window"),
        Some(h) => Ok(h),
        None => bail!("{text:?} is not off, headless, window or ask"),
    }
}

fn whole(text: &str, min: u64, max: Option<u64>) -> anyhow::Result<u64> {
    let n: u64 = text.parse().map_err(|_| anyhow::anyhow!("{text:?} is not a whole number"))?;
    if n < min || max.is_some_and(|m| n > m) {
        match max {
            Some(m) => bail!("must be {min} to {m}"),
            None => bail!("must be at least {min}"),
        }
    }
    Ok(n)
}

/// The patch that sets `key` to `value`, or why it can't.
pub fn patch_for(key: &str, value: &str) -> anyhow::Result<SettingsPatch> {
    let mut p = SettingsPatch::default();
    let (_, _, min, max) =
        *SCHEMA.iter().find(|(k, ..)| *k == key).with_context(|| format!("no setting called {key}"))?;
    let min = min.unwrap_or(0);
    match key {
        "max_active" => p.max_active = Some(whole(value, min, max)? as u32),
        "connections" => p.connections = Some(whole(value, min, max)? as u16),
        "history_days" => p.history_days = Some(whole(value, min, max)? as u32),
        "global_limit" => p.global_limit = Some(parse_size(value).map_err(anyhow::Error::msg)?),
        "min_free" => p.min_free = Some(parse_size(value).map_err(anyhow::Error::msg)?),
        "pause_on_metered" => p.pause_on_metered = Some(parse_bool(value)?),
        "scrub_headers" => p.scrub_headers = Some(parse_bool(value)?),
        "https_only" => p.https_only = Some(parse_bool(value)?),
        "scan_downloads" => p.scan_downloads = Some(parse_bool(value)?),
        "handoff_apps" => p.handoff_apps = Some(handoff(value, false)?),
        "handoff_browser" => p.handoff_browser = Some(handoff(value, true)?),
        "handoff_system" => p.handoff_system = Some(handoff(value, false)?),
        "categories" => p.categories = Some(parse_bool(value)?),
        "extract" => p.extract = Some(parse_bool(value)?),
        "when_done" => {
            p.when_done = Some(match value.trim() {
                "" | "none" => String::new(),
                v @ ("suspend" | "poweroff") => v.to_owned(),
                v => bail!("{v:?} is not none, suspend or poweroff"),
            })
        }
        "quiet_limit" => p.quiet_limit = Some(parse_size(value).map_err(anyhow::Error::msg)?),
        "proxy" => {
            let v = value.trim();
            if !matches!(v, "" | "none" | "system") {
                hauler_engine::check_proxy(v)?;
            }
            p.proxy = Some(if v == "system" { String::new() } else { v.to_owned() });
        }
        "quiet_hours" => {
            let v = value.trim();
            if !matches!(v, "" | "none") && hauler_ipc::parse_quiet_hours(v).is_none() {
                bail!("{v:?} is not HH:MM-HH:MM, like 23:00-07:00");
            }
            p.quiet_hours = Some(if v == "none" { String::new() } else { v.to_owned() });
        }
        "download_dir" => {
            let dir = std::path::absolute(value)?;
            if !dir.is_dir() {
                bail!("{} is not an existing folder", dir.display());
            }
            p.download_dir = Some(dir.to_string_lossy().into_owned());
        }
        _ => unreachable!("checked against SCHEMA"),
    }
    Ok(p)
}

async fn set(key: String, value: String, dry_run: bool, as_json: bool) -> anyhow::Result<ExitCode> {
    let patch = match patch_for(&key, &value) {
        Ok(p) => p,
        Err(e) if dry_run => {
            Plan::refuse(format!("{key}: {e}")).print(as_json);
            return Ok(ExitCode::SUCCESS);
        }
        Err(e) => return Err(e.context(key)),
    };
    let mut client = connect().await?;
    if dry_run {
        let tasks = client.list().await?;
        plan(&key, &patch, &tasks, json::now()).print(as_json);
        return Ok(ExitCode::SUCCESS);
    }
    let s = client.set_settings(&patch).await?;
    if as_json {
        Ok(json::ok(json!({ "settings": values(&s) })))
    } else {
        println!("{key} set");
        Ok(ExitCode::SUCCESS)
    }
}

fn change(group: &str, task: &TaskInfo, detail: String, reversible: Option<bool>) -> Change {
    Change { group: group.into(), label: json::label(task), detail, bytes: None, reversible }
}

/// What setting `key` would do to the downloads that exist, from `now`.
fn plan(key: &str, patch: &SettingsPatch, tasks: &[TaskInfo], now: i64) -> Plan {
    let mut changes = Vec::new();
    let summary: String = match key {
        "history_days" => {
            let days = i64::from(patch.history_days.unwrap_or(0));
            if days > 0 {
                for t in tasks.iter().filter(|t| t.state.is_finished()) {
                    if let Some(at) = t.finished_at.filter(|at| *at < now - days * 86_400) {
                        changes.push(change(
                            "Leave the history",
                            t,
                            format!("finished {}", json::days_ago(now, at)),
                            Some(false),
                        ));
                    }
                }
            }
            match (days, changes.len()) {
                (0, _) => "The history is kept for ever.".into(),
                (_, 0) => format!("Nothing is older than {days} days."),
                (_, n) => format!("{n} download{} leave the history. Their files stay.", if n == 1 { "" } else { "s" }),
            }
        }
        "scrub_headers" if patch.scrub_headers == Some(true) => {
            for t in tasks.iter().filter(|t| t.state == TaskState::Completed && t.has_headers) {
                changes.push(change("Saved cookies and headers dropped", t, json::shown_url(&t.url), Some(false)));
            }
            match changes.len() {
                0 => "No finished download holds saved cookies or headers.".into(),
                n => format!(
                    "{n} finished download{} forget their saved cookies and headers.",
                    if n == 1 { "" } else { "s" }
                ),
            }
        }
        "https_only" if patch.https_only == Some(true) => {
            for t in tasks.iter().filter(|t| !t.state.is_finished() && t.url.starts_with("http://")) {
                changes.push(change(
                    "Would fail to start",
                    t,
                    format!("{} is plain http", json::shown_url(&t.url)),
                    Some(true),
                ));
            }
            match changes.len() {
                0 => "Every waiting download is https.".into(),
                n => format!("{n} waiting download{} use plain http and will fail.", if n == 1 { "" } else { "s" }),
            }
        }
        _ => "Nothing is removed.".into(),
    };
    Plan { summary, changes, would_refuse: false, reason: String::new() }
}

async fn legacy(
    max_active: Option<u32>,
    connections: Option<u16>,
    dir: Option<PathBuf>,
    pause_on_metered: Option<bool>,
) -> anyhow::Result<ExitCode> {
    let patch = SettingsPatch {
        max_active,
        connections,
        download_dir: dir.map(|d| std::path::absolute(d).map(|p| p.to_string_lossy().into_owned())).transpose()?,
        pause_on_metered,
        ..Default::default()
    };
    let any = patch.max_active.is_some()
        || patch.connections.is_some()
        || patch.download_dir.is_some()
        || patch.pause_on_metered.is_some();
    if any {
        connect().await?.set_settings(&patch).await?;
    }
    show(false).await
}

#[cfg(test)]
mod tests;
