//! `hauler native-host`: the native messaging helper of Hauler's browser extension.
//!
//! The browser starts it (through `/usr/lib/hauler/native-host`, named in the host manifest
//! `io.github.asafelobotomy.hauler.json`) and talks to it on stdin/stdout: each message is a
//! 32-bit native-endian length, then that many bytes of JSON. Messages:
//!
//! - `{"type":"hello"}` → `{"mode":"off|headless|window|ask","version":"…"}`: Hauler's
//!   "From the browser" setting, so the extension knows whether to hand downloads over.
//! - `{"type":"take","url":…,"referrer":…,"cookies":…,"user_agent":…,"filename":…,"force":bool}`
//!   → `{"taken":true,"id":N}` or `{"taken":false,"reason":"…"}`. `force` is the user's own
//!   choice from an "ask" notification. The extension cancels its own download only on `taken`.
//!
//! Anything that goes wrong is an answer with `taken: false`, so the browser keeps the download.

use std::io::{Read, Write};
use std::process::{Command, ExitCode};

use hauler_ipc::{AddParams, Handoff, TaskId};
use serde::Deserialize;
use serde_json::{Value, json};

/// Chrome's limit for a message to the host is 64 MiB; ours are small, so refuse anything big.
const MAX_IN: usize = 1 << 20;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Take {
    url: String,
    referrer: String,
    cookies: String,
    user_agent: String,
    filename: String,
    force: bool,
}

pub async fn run() -> anyhow::Result<ExitCode> {
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    while let Some(message) = read(&mut input)? {
        let reply = answer(&message).await;
        write(&mut output, &reply)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// One message, or `None` when the browser closed the pipe.
fn read(input: &mut impl Read) -> anyhow::Result<Option<Value>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_ne_bytes(len) as usize;
    anyhow::ensure!(len <= MAX_IN, "message of {len} bytes is too big");
    let mut body = vec![0u8; len];
    input.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

fn write(output: &mut impl Write, value: &Value) -> anyhow::Result<()> {
    let body = serde_json::to_vec(value)?;
    output.write_all(&(body.len() as u32).to_ne_bytes())?;
    output.write_all(&body)?;
    output.flush()?;
    Ok(())
}

async fn answer(message: &Value) -> Value {
    match message["type"].as_str() {
        Some("hello") => json!({ "mode": mode().await.as_str(), "version": env!("CARGO_PKG_VERSION") }),
        Some("take") => match serde_json::from_value::<Take>(message.clone()) {
            Ok(take) => match take_it(&take).await {
                Ok(id) => json!({ "taken": true, "id": id }),
                Err(why) => json!({ "taken": false, "reason": why }),
            },
            Err(e) => json!({ "taken": false, "reason": e.to_string() }),
        },
        _ => json!({ "error": "unknown message" }),
    }
}

/// Hauler's "From the browser" setting; off when the daemon can't be reached.
async fn mode() -> Handoff {
    match crate::remote::connect().await {
        Ok(mut client) => client.settings().await.map(|s| s.handoff_browser).unwrap_or(Handoff::Off),
        Err(_) => Handoff::Off,
    }
}

async fn take_it(take: &Take) -> Result<TaskId, String> {
    if !(take.url.starts_with("https://") || take.url.starts_with("http://")) {
        return Err("only http and https downloads".into());
    }
    let mut client = crate::remote::connect().await.map_err(|e| e.to_string())?;
    let mode = client.settings().await.map_err(|e| e.to_string())?.handoff_browser;
    let window = match mode {
        Handoff::Off => return Err("Hauler leaves browser downloads to the browser".into()),
        Handoff::Ask if !take.force => return Err("waiting for the user's choice".into()),
        Handoff::Window => true,
        Handoff::Headless | Handoff::Ask => false,
    };
    let task = client.add(&params(take)).await.map_err(|e| e.to_string())?;
    if window {
        crate::autostart::spawn_detached(Command::new(crate::autostart::sibling("hauler-desktop")));
    }
    Ok(task.id)
}

/// The download as the browser would have made it: its cookies, referrer and user agent.
fn params(take: &Take) -> AddParams {
    let mut headers = Vec::new();
    for (name, value) in [("Cookie", &take.cookies), ("Referer", &take.referrer), ("User-Agent", &take.user_agent)] {
        // A header value can't hold a line break; a page could try to smuggle one in.
        if !value.is_empty() && !value.contains(['\r', '\n']) {
            headers.push((name.to_owned(), value.clone()));
        }
    }
    let filename = std::path::Path::new(&take.filename)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.starts_with('.'))
        .map(str::to_owned);
    AddParams { url: take.url.clone(), filename, headers, source: Some("browser".into()), ..Default::default() }
}

#[cfg(test)]
mod tests;
