//! Logins kept for a host, in the session's keyring (GNOME Keyring on uQ) through libsecret's
//! `secret-tool`. Without it nothing is kept, and every login is asked for.

use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

fn host(url: &str) -> Option<String> {
    let u = hauler_engine::Url::parse(url).ok()?;
    let host = u.host_str()?;
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    })
}

/// Keep `user:password` for the host of `url`.
pub async fn store(url: &str, pair: &str) -> std::io::Result<()> {
    let host = host(url).ok_or_else(|| std::io::Error::other("no host"))?;
    let mut child = Command::new("secret-tool")
        .args(["store", "--label", &format!("Hauler login for {host}"), "service", "hauler", "host", &host])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().expect("piped").write_all(pair.as_bytes()).await?;
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        return Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_owned()));
    }
    Ok(())
}

/// The `user:password` kept for the host of `url`, if any.
pub async fn lookup(url: &str) -> Option<String> {
    let host = host(url)?;
    let out = Command::new("secret-tool")
        .args(["lookup", "service", "hauler", "host", &host])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    let pair = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && pair.contains(':')).then_some(pair)
}
