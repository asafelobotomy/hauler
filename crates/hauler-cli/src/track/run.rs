//! `hauler track run`: run a fetching command and track it in hauler.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Args;
use hauler_ipc::{TaskState, TrackAction, TrackReply, TrackUpdate};
use tokio::process::Command;
use tokio::signal::unix::{SignalKind, signal};

use super::{Tracker, What};

#[derive(Args)]
pub struct RunArgs {
    #[command(flatten)]
    what: What,
    /// Report this file's size, or everything in this folder, as progress.
    #[arg(long, value_name = "PATH")]
    watch: Option<PathBuf>,
    /// The command and its arguments.
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

/// Bytes in a file, or in every file under a folder (symlinks not followed; stops counting
/// after 200 000 entries so a huge tree can't stall the loop).
pub fn size_of(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    let mut seen = 0u32;
    while let Some(p) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.is_file() {
            total += meta.len();
        } else if meta.is_dir()
            && let Ok(rd) = std::fs::read_dir(&p)
        {
            for e in rd.flatten() {
                seen += 1;
                if seen > 200_000 {
                    return total;
                }
                stack.push(e.path());
            }
        }
    }
    total
}

fn signal_group(pid: Option<u32>, sig: i32) {
    if let Some(pid) = pid {
        // SAFETY: kill has no memory preconditions; a negative pid names the child's own group.
        unsafe { libc::kill(-(pid as i32), sig) };
    }
}

fn update(state: TaskState, received: Option<u64>, speed: Option<u64>, error: Option<String>) -> TrackUpdate {
    TrackUpdate { id: 0, state, received, size: None, speed, name: None, error }
}

pub async fn run(args: RunArgs) -> anyhow::Result<ExitCode> {
    let mut cmd = Command::new(&args.command[0]);
    cmd.args(&args.command[1..]).process_group(0).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("cannot run {}: {e}", args.command[0]))?;
    let pid = child.id();
    let mut tracker = Tracker::start(args.what.params()).await;

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let (mut last, mut last_at) = (0u64, Instant::now());
    let mut paused = false;
    let mut cancelled = false;
    let status = loop {
        tokio::select! {
            s = child.wait() => break s?,
            _ = term.recv() => { signal_group(pid, libc::SIGCONT); signal_group(pid, libc::SIGTERM); }
            _ = int.recv() => { signal_group(pid, libc::SIGCONT); signal_group(pid, libc::SIGINT); }
            _ = tick.tick() => {
                let Some(t) = tracker.as_mut() else { continue };
                let received = args.watch.as_deref().map(size_of);
                let speed = received.map(|r| {
                    let s = r.saturating_sub(last) as f64 / last_at.elapsed().as_secs_f64().max(0.001);
                    last = r;
                    last_at = Instant::now();
                    s as u64
                });
                let state = if paused { TaskState::Paused } else { TaskState::Running };
                match t.update(update(state, received, speed, None)).await {
                    Ok(TrackReply { action: Some(TrackAction::Pause) }) if !paused => {
                        signal_group(pid, libc::SIGSTOP);
                        paused = true;
                        let _ = t.update(update(TaskState::Paused, received, Some(0), None)).await;
                    }
                    Ok(TrackReply { action: Some(TrackAction::Resume) }) if paused => {
                        signal_group(pid, libc::SIGCONT);
                        paused = false;
                        let _ = t.update(update(TaskState::Running, received, None, None)).await;
                    }
                    Ok(TrackReply { action: Some(TrackAction::Cancel) }) => {
                        cancelled = true;
                        signal_group(pid, libc::SIGCONT);
                        signal_group(pid, libc::SIGTERM);
                    }
                    _ => {}
                }
            }
        }
    };
    if let Some(t) = tracker.as_mut()
        && !cancelled
    {
        let received = args.watch.as_deref().map(size_of);
        let u = if status.success() {
            update(TaskState::Completed, received, Some(0), None)
        } else {
            let why = match status.code() {
                Some(c) => format!("{} exited with {c}", args.what.via),
                None => format!("{} was stopped", args.what.via),
            };
            update(TaskState::Failed, received, Some(0), Some(why))
        };
        let _ = t.update(u).await;
    }
    Ok(match status.code() {
        Some(c) => ExitCode::from(c.clamp(0, 255) as u8),
        None => ExitCode::from(130),
    })
}
