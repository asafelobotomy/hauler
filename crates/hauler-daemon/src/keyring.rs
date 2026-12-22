//! Logins kept for a host, in the session's keyring (GNOME Keyring on uQ) through libsecret's
//! `secret-tool`. Without it nothing is kept, and every login is asked for.

use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// What a login is kept under: the host of `url`, with its port when it has one of its own.
pub fn host(url: &str) -> Option<String> {
    let u = hauler_engine::Url::parse(url).ok()?;
    let host = u.host_str()?;
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    })
}

/// Looks like [`host`]'s answer, and so can't be read as an option by `secret-tool`.
fn is_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
}

/// Keep `user:password` for `host`.
pub async fn store(host: &str, pair: &str) -> std::io::Result<()> {
    if !is_host(host) {
        return Err(std::io::Error::other("no host"));
    }
    let mut child = Command::new("secret-tool")
        .args(["store", "--label", &format!("Hauler login for {host}"), "service", "hauler", "host", host])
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

/// The `user:password` kept for `host`, if any.
pub async fn lookup(host: &str) -> Option<String> {
    if !is_host(host) {
        return None;
    }
    let out = Command::new("secret-tool")
        .args(["lookup", "service", "hauler", "host", host])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    let pair = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && pair.contains(':')).then_some(pair)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_host_reaches_secret_tool() {
        for url in
            ["https://example.org/a", "http://10.0.0.2:8080/a", "https://[::1]:9/a", "https://b\u{fc}cher.example/"]
        {
            let host = host(url).unwrap();
            assert!(is_host(&host), "{host}");
        }
        for bad in ["", "--unlock", "a b", "a\nb", "a/b"] {
            assert!(!is_host(bad), "{bad:?}");
        }
    }
}
