//! Hauler's tray mark: a hand truck hauling a stack of two boxes (the lower with a download
//! arrow), so it is not the generic down arrow every download app shows. Tray icons are pictures, not themed text,
//! so the mark is written out in the theme's text colour and redrawn when that changes. While
//! downloads run, the upper box gives way to a badge with how many (9+ past nine).

use std::path::PathBuf;

use cxx_qt_lib::QString;

use crate::backend::Backend;

/// The tray calls QML makes on the backend.
impl Backend {
    pub(crate) fn tray_icon(&self, colour: &QString, accent: &QString, count: i32) -> QString {
        let badge = Badge { fill: accent.to_string(), count: count.max(0) as u32 };
        QString::from(&icon_url(&colour.to_string(), &badge))
    }

    pub(crate) fn tray_host_ready(&self) -> bool {
        crate::app::ffi::hauler_tray_host_ready()
    }
}

const MARK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="COLOUR" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
<path d="M3 2h2.5l3.4 15H22"/><circle cx="9" cy="20" r="1.8"/><rect x="10.5" y="10" width="10" height="7" rx="1"/>
TOP</svg>
"##;

/// The upper box of the stack, when nothing is downloading.
const TOP_BOX: &str = r##"<rect x="12" y="2" width="7" height="4.6" rx="1"/><path d="M15.5 12v3m-1.5-1.5 1.5 1.5 1.5-1.5"/>
"##;

/// The count badge in its place: a filled circle with the number on it.
const TOP_BADGE: &str = r##"<path d="M15.5 12v3m-1.5-1.5 1.5 1.5 1.5-1.5"/>
<circle cx="17.2" cy="6.8" r="6.8" fill="FILL" stroke="none"/>
<text x="17.2" y="SIZE_Y" text-anchor="middle" font-family="sans-serif" font-weight="bold" font-size="SIZE" fill="TEXT" stroke="none">COUNT</text>
"##;

/// How many downloads run, and the colour to show it in.
pub struct Badge {
    pub fill: String,
    pub count: u32,
}

/// Black or white, whichever reads better on `fill` (`#rrggbb`): at tray size the number needs
/// all the contrast it can get, more than the theme's highlighted text gives on some accents.
fn ink(fill: &str) -> &'static str {
    let c = |i: usize| u8::from_str_radix(&fill[i..i + 2], 16).unwrap_or(0) as f32 / 255.0;
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let l = 0.2126 * lin(c(1)) + 0.7152 * lin(c(3)) + 0.0722 * lin(c(5));
    // The luminance where black and white text have equal contrast.
    if l > 0.179 { "#000000" } else { "#ffffff" }
}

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

/// The mark's SVG in `colour`, with `badge` when something is downloading.
pub fn svg(colour: &str, badge: &Badge) -> Option<String> {
    let top = if badge.count == 0 {
        TOP_BOX.to_owned()
    } else {
        let fill = checked(&badge.fill)?;
        let (count, size, y) =
            if badge.count > 9 { ("9+".to_owned(), "9", "10") } else { (badge.count.to_string(), "12", "11") };
        TOP_BADGE
            .replace("FILL", &fill)
            .replace("TEXT", ink(&fill))
            .replace("SIZE_Y", y)
            .replace("SIZE", size)
            .replace("COUNT", &count)
    };
    Some(MARK.replace("TOP", &top).replace("COLOUR", &checked(colour)?))
}

/// A `file://` URL of the mark in `colour` with `badge`, or "" (QML then falls back to a themed icon).
pub fn icon_url(colour: &str, badge: &Badge) -> String {
    let Some(svg) = svg(colour, badge) else { return String::new() };
    let dir = dir();
    let key = |c: &str| c.trim_start_matches('#').to_owned();
    let name = match badge.count.min(10) {
        0 => format!("tray-{}.svg", key(colour)),
        n => format!("tray-{}-{}-{n}.svg", key(colour), key(&badge.fill)),
    };
    let file = dir.join(name);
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
        let none = Badge { fill: "#3daee9".into(), count: 0 };
        let svg0 = svg("#123456", &none).unwrap();
        assert!(svg0.contains("stroke=\"#123456\"") && svg0.contains("<rect x=\"12\"") && !svg0.contains("<text"));
        let bad = Badge { fill: "red".into(), ..none };
        assert!(svg("#123456", &Badge { count: 2, ..bad }).is_none());
    }

    #[test]
    fn the_badge_counts_running_downloads() {
        let badge = |fill: &str, count| Badge { fill: fill.into(), count };
        let three = svg("#e8e8e8", &badge("#3DAEE9", 3)).unwrap();
        assert!(three.contains(">3</text>") && three.contains("fill=\"#3daee9\"") && !three.contains("<rect x=\"12\""));
        assert!(three.contains("fill=\"#000000\""), "dark number on a light accent");
        assert!(svg("#e8e8e8", &badge("#1d4ed8", 1)).unwrap().contains("fill=\"#ffffff\""));
        assert!(svg("#e8e8e8", &badge("#3daee9", 12)).unwrap().contains(">9+</text>"));
    }
}
