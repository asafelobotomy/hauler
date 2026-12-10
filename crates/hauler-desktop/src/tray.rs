//! Hauler's tray mark: a hand truck hauling a stack of two boxes (the lower with a download
//! arrow), so it is not the generic down arrow every download app shows. Tray icons are pictures, not themed text,
//! so the mark is written out in the theme's text colour and redrawn when that changes.

use std::path::PathBuf;

use cxx_qt_lib::QString;

use crate::backend::Backend;

/// The tray calls QML makes on the backend.
impl Backend {
    pub(crate) fn tray_icon(&self, colour: &QString) -> QString {
        QString::from(&icon_url(&colour.to_string()))
    }

    pub(crate) fn tray_host_ready(&self) -> bool {
        crate::app::ffi::hauler_tray_host_ready()
    }
}

const MARK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="COLOUR" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
<path d="M3 2h2.5l3.4 15H22"/><circle cx="9" cy="20" r="1.8"/><rect x="10.5" y="10" width="10" height="7" rx="1"/>
<rect x="12" y="2" width="7" height="4.6" rx="1"/><path d="M15.5 12v3m-1.5-1.5 1.5 1.5 1.5-1.5"/></svg>
"##;

/// `#rrggbb` (or `#aarrggbb`, as QML prints colours), nothing else: it goes into a file.
fn checked(colour: &str) -> Option<String> {
    let hex = colour.strip_prefix('#')?;
    let hex = match hex.len() {
        6 => hex,
        8 => &hex[2..],
        _ => return None,
    };
    hex.bytes().all(|b| b.is_ascii_hexdigit()).then(|| format!("#{}", hex.to_ascii_lowercase()))
}

fn dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("hauler")
}

/// The mark's SVG in `colour`.
pub fn svg(colour: &str) -> Option<String> {
    Some(MARK.replace("COLOUR", &checked(colour)?))
}

/// A `file://` URL of the mark in `colour`, or "" (QML then falls back to a themed icon).
pub fn icon_url(colour: &str) -> String {
    let Some(svg) = svg(colour) else { return String::new() };
    let dir = dir();
    let file = dir.join(format!("tray-{}.svg", colour.trim_start_matches('#')));
    if !file.exists() && (std::fs::create_dir_all(&dir).is_err() || std::fs::write(&file, svg).is_err()) {
        return String::new();
    }
    format!("file://{}", file.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_colours_reach_the_file() {
        assert_eq!(checked("#E8E8E8").as_deref(), Some("#e8e8e8"));
        assert_eq!(checked("#ff112233").as_deref(), Some("#112233"));
        assert!(checked("red").is_none());
        assert!(checked("#12\"/><script").is_none());
        assert!(svg("#123456").unwrap().contains("stroke=\"#123456\""));
    }
}
