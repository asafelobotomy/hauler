//! The download driver: probe, plan, parallel ranged fetches, resume.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::{self, HeaderMap};
use reqwest::{Client, Url};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::checksum::Checksum;
use crate::error::{Error, Result};
use crate::limit::Limiter;
use crate::plan::{Plan, SegmentView};
use crate::probe::{self, Probe, sanitize_filename};
use crate::state::ResumeState;

mod files;
mod mirrors;
mod retry;
mod segmented;
mod stream;

pub use files::{Partial, partials};
use files::{Paths, free_name, lock_part, part_path, state_path};
use retry::retry;
use segmented::run_segmented;
use stream::run_stream;

#[derive(Clone, Debug)]
pub struct Options {
    /// Parallel connections per download.
    pub connections: usize,
    /// Never split a segment into pieces smaller than this.
    pub min_split: u64,
    /// Bytes buffered per connection before a positional write.
    pub buffer: usize,
    /// How often resume state is checkpointed.
    pub save_interval: Duration,
    /// Restart a connection slower than this fraction of the mean.
    pub slow_ratio: f64,
    /// Let a new connection run this long before judging its speed.
    pub slow_grace: Duration,
    /// Consecutive failures allowed per segment before giving up.
    pub max_retries: u32,
    /// Give up on a connection that sends nothing for this long.
    pub stall_timeout: Duration,
    /// Extra request headers (cookies, referer, auth).
    pub headers: HeaderMap,
    /// Save under this name instead of the server's.
    pub filename: Option<String>,
    pub checksum: Option<Checksum>,
    /// Ignore existing resume state and start over.
    pub restart: bool,
    /// Speed limits to obey, e.g. this download's own and a global one.
    pub limiter: Vec<Arc<Limiter>>,
    /// Refuse an http address, and a redirect that ends on one.
    pub https_only: bool,
    /// Keep this many bytes free on the disk: a download that would leave
    /// less is refused before it starts. 0 means no reserve.
    pub min_free: u64,
    /// A finished file already at the target is replaced when this download completes, instead
    /// of this one taking `name (1)`: apps that hand hauler a download need it at one exact path.
    /// Another download's `.part` or `.hauler` there is still never shared.
    pub replace: bool,
    /// Other addresses for the same file; segments are spread across the ones that serve it.
    pub mirrors: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            connections: 8,
            min_split: 1024 * 1024,
            buffer: 1024 * 1024,
            save_interval: Duration::from_secs(2),
            slow_ratio: 0.3,
            slow_grace: Duration::from_secs(5),
            max_retries: 8,
            stall_timeout: Duration::from_secs(30),
            headers: HeaderMap::new(),
            filename: None,
            checksum: None,
            restart: false,
            limiter: Vec::new(),
            https_only: false,
            min_free: 0,
            replace: false,
            mirrors: Vec::new(),
        }
    }
}

/// An HTTP client suited to segmented downloads, using the system's proxy settings.
pub fn client() -> Result<Client> {
    client_with_proxy("")
}

/// As [`client`], through `proxy`: empty follows the system (`https_proxy`, `all_proxy`,
/// `no_proxy`), `none` goes direct, else an `http://`, `https://`, `socks5://` or `socks5h://`
/// address, with `user:password@` if the proxy needs a login. HTTP/2 is deliberately not
/// enabled: it would multiplex every segment onto one TCP connection and lose the point of
/// parallel connections.
pub fn client_with_proxy(proxy: &str) -> Result<Client> {
    // ring is rustls's crypto here (as in uQ), not aws-lc-rs: no C/CMake build. Installing it
    // twice is harmless, so every call tries and the first one wins. rustls 0.23.48 deprecates
    // ring's provider only because it lacks post-quantum key exchange; the classical groups it
    // offers are unchanged, so ring stays until hauler takes on aws-lc-rs's C build.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut builder = Client::builder()
        .user_agent(concat!("hauler/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(64)
        .tcp_nodelay(true);
    match proxy.trim() {
        "" => {}
        "none" => builder = builder.no_proxy(),
        p => {
            check_proxy(p)?;
            builder = builder.proxy(reqwest::Proxy::all(p)?);
        }
    }
    Ok(builder.build()?)
}

/// A proxy address hauler accepts: http, https, socks5 or socks5h, with a host.
pub fn check_proxy(proxy: &str) -> Result<()> {
    let bad = |why: &str| Error::Proxy(format!("{proxy}: {why}"));
    let url = Url::parse(proxy).map_err(|e| bad(&e.to_string()))?;
    if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") {
        return Err(bad("use http://, https://, socks5:// or socks5h://"));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(bad("no host"));
    }
    Ok(())
}

/// Live counters for a running download.
#[derive(Debug, Default)]
pub struct Progress {
    /// Bytes received, including bytes resumed from disk.
    pub received: AtomicU64,
    /// Connections currently streaming.
    pub connections: AtomicUsize,
    /// Segments split to keep idle connections busy.
    pub splits: AtomicU64,
    /// Slow connections restarted.
    pub restarts: AtomicU64,
    /// Failed requests retried.
    pub retries: AtomicU64,
    /// Segment map, refreshed about once a second. Empty in stream mode.
    segments: Mutex<Vec<SegmentView>>,
}

impl Progress {
    pub fn segments(&self) -> Vec<SegmentView> {
        self.segments.lock().unwrap().clone()
    }

    fn set_segments(&self, plan: &Plan) {
        *self.segments.lock().unwrap() = plan.view();
    }
}

#[derive(Debug)]
pub enum Outcome {
    Completed(PathBuf),
    /// Stopped by the caller; run the same download again to resume.
    Paused,
}

enum Mode {
    Segmented {
        plan: Plan,
        fresh: bool,
    },
    /// No range support or unknown size: one connection, not resumable.
    Stream,
}

pub struct Task {
    client: Client,
    opts: Options,
    url: String,
    probe: Probe,
    target: PathBuf,
    part: PathBuf,
    state_path: PathBuf,
    /// The `.part` file, exclusively locked for as long as the task lives.
    file: File,
    mode: Mode,
    progress: Arc<Progress>,
}

/// Probe `url` and decide where and how to download it, resuming earlier
/// progress when the remote file is unchanged.
pub async fn prepare(client: Client, url: &str, dir: &Path, opts: Options) -> Result<Task> {
    if opts.https_only {
        require_https(url)?;
    }
    let probe = retry(&opts, || probe::probe(&client, url, &opts.headers)).await?;
    if opts.https_only {
        require_https(&probe.final_url)?;
    }
    let mut opts = opts;
    opts.headers = headers_for(url, &probe.final_url, &opts.headers);
    let name = opts
        .filename
        .as_deref()
        .map(sanitize_filename)
        .filter(|n| !n.is_empty())
        .or_else(|| probe.filename.clone())
        .unwrap_or_else(|| "download".into());

    let mut target = dir.join(&name);
    let mut resume = !opts.restart && state_path(&target).exists();
    let taken = target.exists() && !opts.replace;
    if !resume && (taken || (!opts.restart && part_path(&target).exists())) {
        target = free_name(dir, &name);
    }
    // Before anything is created: a refusal leaves no empty `.part` behind.
    if opts.min_free > 0 {
        let have = fs::metadata(part_path(&target)).map(|m| m.len()).unwrap_or(0);
        check_space(dir, probe.size.unwrap_or(0).saturating_sub(have), opts.min_free)?;
    }
    // Never share a part file: if another download (another task, or a
    // `hauler get` next to the daemon) holds it, take the next free name.
    let file = loop {
        if let Some(f) = lock_part(&part_path(&target))? {
            break f;
        }
        info!("{} is in use by another download", part_path(&target).display());
        resume = false;
        target = free_name(dir, &name);
    };
    let part = part_path(&target);
    let state_path = state_path(&target);

    let saved = if resume {
        ResumeState::load(&state_path).unwrap_or_else(|e| {
            warn!("[HAULER-009] ignoring resume state: {e}");
            None
        })
    } else {
        None
    };
    // Progress on disk, but the server now answers from another URL with a
    // different file: more likely a "too many downloads" page than a new
    // version. Wait rather than throw the progress away.
    // A new address for the same download (a relinked, expired link): the bytes here are kept
    // when the size agrees and no validator on both sides disagrees.
    let relinked = saved.as_ref().is_some_and(|s| !s.segments.is_empty() && s.url != url);
    if relinked && let Some(saved) = &saved {
        if !saved.matches_relinked(probe.size.unwrap_or(0), probe.etag.as_deref()) {
            return Err(Error::OtherFile { have: saved.size, now: probe.size });
        }
    } else if let Some(saved) = &saved
        && !saved.segments.is_empty()
        && probe.final_url != saved.final_url
        && !saved.matches(probe.size.unwrap_or(0), probe.etag.as_deref(), probe.last_modified.as_deref())
    {
        return Err(Error::Refused(probe.final_url));
    }

    let mode = match probe.size {
        Some(size) if probe.ranges && size > 0 => {
            let mut plan = None;
            if let Some(saved) = saved {
                let part_ok = fs::metadata(&part).map(|m| m.len() == size).unwrap_or(false);
                let same = if relinked {
                    saved.matches_relinked(size, probe.etag.as_deref())
                } else {
                    saved.matches(size, probe.etag.as_deref(), probe.last_modified.as_deref())
                };
                if same && part_ok && saved.is_resumable() {
                    plan = Some(Plan::from_state(&saved.segments, opts.min_split));
                } else {
                    info!("remote file changed, partial data missing or a fresh start asked for; starting over");
                }
            }
            let fresh = plan.is_none();
            let plan = plan.unwrap_or_else(|| Plan::new(size, opts.connections, opts.min_split));
            Mode::Segmented { plan, fresh }
        }
        _ => Mode::Stream,
    };

    let progress = Arc::new(Progress::default());
    if let Mode::Segmented { plan, .. } = &mode {
        progress.received.store(plan.written(), Ordering::Relaxed);
    }
    Ok(Task { client, opts, url: url.to_owned(), probe, target, part, state_path, file, mode, progress })
}

impl Task {
    pub fn target(&self) -> &Path {
        &self.target
    }

    pub fn size(&self) -> Option<u64> {
        self.probe.size
    }

    pub fn resumable(&self) -> bool {
        matches!(self.mode, Mode::Segmented { .. })
    }

    /// Bytes already on disk from an earlier run.
    pub fn resumed_bytes(&self) -> u64 {
        match &self.mode {
            Mode::Segmented { plan, fresh: false } => plan.written(),
            _ => 0,
        }
    }

    pub fn progress(&self) -> Arc<Progress> {
        self.progress.clone()
    }

    /// Download until complete, failed, or `cancel` fires (a pause).
    pub async fn run(self, cancel: CancellationToken) -> Result<Outcome> {
        let Task { client, opts, url, probe, target, part, state_path, file, mode, progress } = self;
        let paths = Paths { target, part, state: state_path };
        match mode {
            Mode::Segmented { plan, fresh } => {
                let sources = mirrors::sources(&client, &opts, &url, &probe).await;
                run_segmented(client, opts, url, probe, sources, paths, file, plan, fresh, progress, cancel).await
            }
            Mode::Stream => run_stream(client, opts, url, probe, paths, file, progress, cancel).await,
        }
    }
}

fn require_https(url: &str) -> Result<()> {
    match Url::parse(url) {
        Ok(u) if u.scheme() == "https" => Ok(()),
        Ok(u) => Err(Error::Insecure(u.host_str().unwrap_or("that address").to_owned())),
        Err(_) => Err(Error::Insecure(url.to_owned())),
    }
}

/// Bytes free for this user on the disk holding `dir`.
pub fn free_space(dir: &Path) -> std::io::Result<u64> {
    let s = rustix::fs::statvfs(dir)?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize))
}

fn check_space(dir: &Path, need: u64, reserve: u64) -> Result<()> {
    // A disk that can't be measured is not a reason to refuse.
    let Ok(free) = free_space(dir) else { return Ok(()) };
    if need.saturating_add(reserve) > free {
        return Err(Error::NoSpace { need, reserve, free });
    }
    Ok(())
}

/// Headers to send to `final_url`. Credentials go only to the origin they
/// were given for: after a redirect to another origin they are dropped, as
/// browsers do, so a CDN or a hostile redirect never sees the user's cookies.
fn headers_for(original: &str, final_url: &str, headers: &HeaderMap) -> HeaderMap {
    let same_origin = match (Url::parse(original), Url::parse(final_url)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    };
    let mut h = headers.clone();
    if !same_origin {
        for name in [header::COOKIE, header::AUTHORIZATION, header::PROXY_AUTHORIZATION] {
            h.remove(name);
        }
    }
    h
}
