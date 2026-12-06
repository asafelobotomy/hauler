//! `hauler curl`: a curl-compatible front end, so whatever runs curl to save a file (pacman's
//! `XferCommand`, makepkg's `DLAGENTS`, Bindle, scripts) can have hauler download it instead.
//!
//! It takes the curl options such callers use. A plain GET of one http(s) URL into a file is
//! handed to haulerd (`hauler fetch`, in the hand-off lane, listed under its source), or run by
//! the engine in this process when running as root with no daemon of its own (pacman).
//! Anything else (several URLs, output to stdout, uploads, other methods, options hauler doesn't
//! know) runs the real curl with the arguments untouched, as does anything hauler doesn't take
//! (no daemon, hand-off off). So it is always safe to put in curl's place.
//!
//! `--hauler-from NAME` (first, before curl's own options) or `$HAULER_FROM` names the source;
//! the default is `curl`. `$HAULER_REAL_CURL` overrides `/usr/bin/curl`.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use crate::fetch::{self, Request};

/// What a curl command line asks for, when hauler can do it.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub url: String,
    pub to: PathBuf,
    pub headers: Vec<(String, String)>,
    pub quiet: bool,
    /// `--proto =https`: nothing but https, redirects included.
    pub https_only: bool,
}

/// Flags that change nothing hauler does: it always follows redirects, fails on HTTP errors,
/// retries, resumes, and speaks TLS 1.2 or later.
const IGNORED: &[&str] = &[
    "-L",
    "--location",
    "-f",
    "--fail",
    "--fail-with-body",
    "-S",
    "--show-error",
    "-#",
    "--progress-bar",
    "-g",
    "--globoff",
    "-q",
    "--disable",
    "--compressed",
    "--tlsv1.2",
    "--tlsv1.3",
    "--http1.1",
    "--no-progress-meter",
    "-R",
    "--remote-time",
    "--create-dirs",
    "-N",
    "--no-buffer",
];
/// Options with a value that changes nothing hauler does.
const IGNORED_VALUE: &[&str] = &[
    "--retry",
    "--retry-delay",
    "--retry-max-time",
    "--connect-timeout",
    "-m",
    "--max-time",
    "-Y",
    "--speed-limit",
    "-y",
    "--speed-time",
];
/// Short options that take a value (to split `-fLC -` and `-qgb ""`).
const SHORT_WITH_VALUE: &str = "oCHAebmYyu";

/// Reads a curl command line; `None` means "leave it to curl".
pub fn plan(args: &[String]) -> Option<Plan> {
    let mut p = Plan::default();
    let (mut urls, mut output, mut remote_name, mut dir) = (Vec::new(), None::<String>, false, None::<String>);
    let mut words = Vec::new();
    // Spread `-fLC -` into `-f -L -C -`; a value glued on (`-o/tmp/x`) stays with its option.
    for a in args {
        if a.starts_with("--") || !a.starts_with('-') || a.len() <= 2 {
            words.push(a.clone());
            continue;
        }
        for (i, c) in a[1..].char_indices() {
            words.push(format!("-{c}"));
            if SHORT_WITH_VALUE.contains(c) {
                let rest = &a[1 + i + c.len_utf8()..];
                if !rest.is_empty() {
                    words.push(rest.to_owned());
                }
                break;
            }
        }
    }
    let mut it = words.into_iter();
    while let Some(w) = it.next() {
        let w = w.as_str();
        let (name, glued) = match w.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_owned())),
            _ => (w, None),
        };
        let mut value = || glued.clone().or_else(|| it.next());
        match name {
            n if IGNORED.contains(&n) => {}
            n if IGNORED_VALUE.contains(&n) => {
                value()?;
            }
            "-s" | "--silent" => p.quiet = true,
            "-o" | "--output" => output = Some(value()?),
            "-O" | "--remote-name" => remote_name = true,
            "--output-dir" => dir = Some(value()?),
            // Only "carry on from where the file ends", which hauler does by itself.
            "-C" | "--continue-at" => (value()? == "-").then_some(())?,
            "-H" | "--header" => {
                let v = value()?;
                let (n, v) = v.split_once(':')?;
                p.headers.push((n.trim().to_owned(), v.trim().to_owned()));
            }
            "-A" | "--user-agent" => p.headers.push(("User-Agent".into(), value()?)),
            "-e" | "--referer" => p.headers.push(("Referer".into(), value()?)),
            // An empty cookie file just turns curl's cookie engine on; `name=value` is a cookie.
            // makepkg splits its DLAGENTS on spaces, so its `-b ""` arrives as two quote marks.
            "-b" | "--cookie" => match value()? {
                v if v.is_empty() || v == "\"\"" || v == "''" => {}
                v if v.contains('=') => p.headers.push(("Cookie".into(), v)),
                _ => return None,
            },
            // Only https, as Bindle and noti-fi ask; hauler holds the download to it, redirects too.
            "--proto" | "--proto-redir" => {
                (value()? == "=https").then_some(())?;
                p.https_only = true;
            }
            "--url" => urls.push(value()?),
            n if n.starts_with('-') && n != "-" => return None,
            _ => urls.push(w.to_owned()),
        }
    }
    let [url] = urls.as_slice() else { return None };
    if !(url.starts_with("https://") || (url.starts_with("http://") && !p.https_only)) {
        return None;
    }
    let name = match (output, remote_name) {
        (Some(o), _) if o != "-" => o,
        (None, true) => url.split(['?', '#']).next()?.rsplit('/').next().filter(|n| !n.is_empty())?.to_owned(),
        _ => return None,
    };
    p.to = dir.map(PathBuf::from).unwrap_or_default().join(name);
    p.url = url.clone();
    Some(p)
}

/// The real curl, with the arguments as given.
fn real_curl(args: &[String]) -> anyhow::Result<ExitCode> {
    let curl = std::env::var_os("HAULER_REAL_CURL").unwrap_or_else(|| "/usr/bin/curl".into());
    Err(Command::new(&curl).args(args).exec().into())
}

pub async fn run(mut args: Vec<String>) -> anyhow::Result<ExitCode> {
    let mut source = std::env::var("HAULER_FROM").unwrap_or_else(|_| "curl".into());
    if args.first().map(String::as_str) == Some("--hauler-from") && args.len() > 1 {
        source = args.remove(1);
        args.remove(0);
    }
    let Some(plan) = plan(&args).filter(|_| hauler_ipc::is_source(&source)) else { return real_curl(&args) };
    // Root (pacman's XferCommand) has no daemon of its own, and none is started for it: this
    // process downloads, the same engine, into pacman's cache.
    if rustix::process::geteuid().is_root()
        && hauler_ipc::Client::connect(hauler_ipc::default_socket_path()).await.is_err()
    {
        return root(plan).await;
    }
    let request = Request {
        url: plan.url,
        to: plan.to,
        source,
        checksum: None,
        headers: plan.headers,
        json: false,
        keep: false,
        quiet: true,
        https_only: plan.https_only,
    };
    // curl's own codes: 22 for a failed transfer, 42 for one called off.
    Ok(ExitCode::from(match fetch::hand_off(&request).await? {
        fetch::NOT_TAKEN => return real_curl(&args),
        0 => 0,
        fetch::CANCELLED => 42,
        fetch::STOPPED => 130,
        _ => 22,
    }))
}

async fn root(plan: Plan) -> anyhow::Result<ExitCode> {
    let to = std::path::absolute(&plan.to)?;
    let (Some(dir), Some(name)) = (to.parent(), to.file_name()) else {
        anyhow::bail!("{} is not a file", to.display())
    };
    let headers = plan.headers.iter().map(|(n, v)| crate::parse_header(&format!("{n}: {v}")));
    let args = crate::get::GetArgs {
        url: plan.url,
        dir: dir.to_owned(),
        output: Some(name.to_string_lossy().into_owned()),
        connections: 8,
        min_split: 1 << 20,
        limit: None,
        checksum: None,
        headers: headers.collect::<Result<_, _>>().map_err(anyhow::Error::msg)?,
        restart: false,
        quiet: true,
        replace: true,
    };
    let code = crate::get::run(args).await?;
    Ok(if code == ExitCode::SUCCESS { code } else { ExitCode::from(22) })
}

#[cfg(test)]
mod tests;
