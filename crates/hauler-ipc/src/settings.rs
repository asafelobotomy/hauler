//! The daemon's settings, and the hand-off modes other apps' downloads follow.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What happens when another app, the browser or the package manager hands hauler a download.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handoff {
    /// Not taken: that source keeps its own downloader.
    Off,
    /// haulerd takes it quietly; it shows in the list, the tray badge and uQ's Downloads island.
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
    /// Proxy for every download: empty follows the system (`https_proxy` and friends), `none`
    /// goes direct, else an `http://`, `https://`, `socks5://` or `socks5h://` address.
    #[serde(default)]
    pub proxy: String,
    /// Sort what people add into Videos, Music, Pictures and Documents by file type; anything
    /// else, and every hand-off from an app, goes to `download_dir`.
    #[serde(default = "yes")]
    pub categories: bool,
    /// `HH:MM-HH:MM` local time, empty for none: during these hours `quiet_limit` applies.
    #[serde(default)]
    pub quiet_hours: String,
    /// Bytes per second for everything during quiet hours; 0 holds what people add until they
    /// end (hand-offs from apps still run).
    #[serde(default)]
    pub quiet_limit: u64,
    /// Unpack each finished archive you add (zip, 7z, rar, tar.*) into a folder beside it, after
    /// oysterAV's scan when that is on. The archive stays.
    #[serde(default)]
    pub extract: bool,
    /// Once, when every download has finished: empty, `suspend` or `poweroff`. Cleared when it
    /// runs.
    #[serde(default)]
    pub when_done: String,
}

/// Minutes after midnight for each end of `HH:MM-HH:MM`; `None` for anything else.
pub fn parse_quiet_hours(s: &str) -> Option<(u32, u32)> {
    let minutes = |t: &str| -> Option<u32> {
        let (h, m) = t.trim().split_once(':')?;
        let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60 && t.trim().len() == 5).then_some(h * 60 + m)
    };
    let (a, b) = s.split_once('-')?;
    let (a, b) = (minutes(a)?, minutes(b)?);
    (a != b).then_some((a, b))
}

impl Settings {
    /// What a new Hauler starts with, saving to `download_dir`.
    pub fn defaults(download_dir: &Path) -> Self {
        Self {
            max_active: 3,
            connections: 8,
            global_limit: 0,
            download_dir: download_dir.to_string_lossy().into_owned(),
            pause_on_metered: true,
            history_days: 0,
            scrub_headers: true,
            https_only: false,
            min_free: 0,
            scan_downloads: false,
            handoff_apps: Handoff::Headless,
            handoff_browser: Handoff::Headless,
            handoff_system: Handoff::Off,
            proxy: String::new(),
            categories: true,
            quiet_hours: String::new(),
            quiet_limit: 0,
            extract: false,
            when_done: String::new(),
        }
    }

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
    pub proxy: Option<String>,
    pub categories: Option<bool>,
    pub quiet_hours: Option<String>,
    pub quiet_limit: Option<u64>,
    pub extract: Option<bool>,
    pub when_done: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::parse_quiet_hours;

    #[test]
    fn quiet_hours_parse() {
        assert_eq!(parse_quiet_hours("23:00-07:30"), Some((23 * 60, 7 * 60 + 30)));
        assert_eq!(parse_quiet_hours(" 09:00 - 17:00 "), Some((9 * 60, 17 * 60)));
        for bad in ["", "23:00", "24:00-01:00", "7:00-08:00", "08:00-08:00", "08:60-09:00", "a-b"] {
            assert_eq!(parse_quiet_hours(bad), None, "{bad}");
        }
    }
}

/// `XDG_DOWNLOAD_DIR` from `user-dirs.dirs`, else `~/Downloads`.
pub fn default_download_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
    xdg_dir("DOWNLOAD").unwrap_or_else(|| home.join("Downloads"))
}

/// `XDG_<key>_DIR` from `user-dirs.dirs`; none when unset, relative, or the home folder itself
/// (how xdg-user-dirs marks a folder that was turned off).
pub fn xdg_dir(key: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    let prefix = format!("XDG_{key}_DIR=");
    let v = text.lines().find_map(|l| l.strip_prefix(&prefix))?.trim().trim_matches('"');
    let path = match v.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(v),
    };
    (path.is_absolute() && path != home).then_some(path)
}
