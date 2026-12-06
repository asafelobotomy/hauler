//! The daemon's settings, and the hand-off modes other apps' downloads follow.

use serde::{Deserialize, Serialize};

/// What happens when another app, the browser or the package manager hands hauler a download.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handoff {
    /// Not taken: that source keeps its own downloader.
    Off,
    /// haulerd takes it quietly; it shows in the list, uQ's Downloads island and a notification.
    #[default]
    Headless,
    /// As headless, and the hauler window opens on it.
    Window,
    /// The Add dialog opens filled in first (browser and links only; apps need a fixed place).
    Ask,
}

impl Handoff {
    pub const ALL: [Handoff; 4] = [Handoff::Off, Handoff::Headless, Handoff::Window, Handoff::Ask];

    pub fn as_str(self) -> &'static str {
        match self {
            Handoff::Off => "off",
            Handoff::Headless => "headless",
            Handoff::Window => "window",
            Handoff::Ask => "ask",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|h| h.as_str() == s)
    }
}

/// A source name: 1 to 40 of `a-z 0-9 . _ -`, starting with a letter or digit.
pub fn is_source(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        && s.as_bytes()[0].is_ascii_alphanumeric()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Downloads running at once.
    pub max_active: u32,
    /// Default connections per download.
    pub connections: u16,
    /// Limit across all downloads in bytes per second; 0 means none.
    pub global_limit: u64,
    pub download_dir: String,
    /// Pause downloads while the connection is metered.
    pub pause_on_metered: bool,
    /// Forget finished and failed downloads after this many days; 0 keeps them.
    #[serde(default)]
    pub history_days: u32,
    /// Drop a download's saved request headers (cookies, tokens) once it completes.
    #[serde(default = "yes")]
    pub scrub_headers: bool,
    /// Refuse http URLs, and redirects that end on one.
    #[serde(default)]
    pub https_only: bool,
    /// Leave at least this many bytes free on the disk, in bytes; 0 means no reserve.
    #[serde(default)]
    pub min_free: u64,
    /// Scan each download with oysterAV once it completes.
    #[serde(default)]
    pub scan_downloads: bool,
    /// Downloads other apps hand over (Off, Headless or Window).
    #[serde(default)]
    pub handoff_apps: Handoff,
    /// Downloads the browser extension hands over (any mode).
    #[serde(default)]
    pub handoff_browser: Handoff,
    /// Package downloads (pacman, makepkg) through `hauler curl`. Bindle's switch turns this
    /// on; off leaves them to curl.
    #[serde(default = "off")]
    pub handoff_system: Handoff,
}

impl Settings {
    /// The mode for downloads from `source`: `browser`, the package tools, or any other app.
    pub fn handoff_for(&self, source: &str) -> Handoff {
        match source {
            "browser" => self.handoff_browser,
            "pacman" | "makepkg" | "system" => self.handoff_system,
            _ => self.handoff_apps,
        }
    }
}

fn off() -> Handoff {
    Handoff::Off
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SettingsPatch {
    pub max_active: Option<u32>,
    pub connections: Option<u16>,
    pub global_limit: Option<u64>,
    pub download_dir: Option<String>,
    pub pause_on_metered: Option<bool>,
    pub history_days: Option<u32>,
    pub scrub_headers: Option<bool>,
    pub https_only: Option<bool>,
    pub min_free: Option<u64>,
    pub scan_downloads: Option<bool>,
    pub handoff_apps: Option<Handoff>,
    pub handoff_browser: Option<Handoff>,
    pub handoff_system: Option<Handoff>,
}
