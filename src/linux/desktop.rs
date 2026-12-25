//! What the desktop decides: colours, fonts, and the file picker.

use std::path::PathBuf;
use std::time::SystemTime;
use std::{env, fs};

use anyhow::{Result, bail};
use ashpd::desktop::settings::{ColorScheme, Settings};
use futures_util::StreamExt;
use serde_json::Value;

use crate::store::config_dir;
use crate::theme::Desktop;
use crate::{Msg, post};

/// Whether the desktop has nobody who answers: small window managers often run without portals.
pub fn no_portal(e: &ashpd::Error) -> bool {
    matches!(e, ashpd::Error::PortalNotFound(_)) || e.to_string().contains("ServiceUnknown")
}

/// Reports the desktop's light/dark choice and accent colour, now and on every change.
pub async fn watch() {
    if let Err(e) = follow().await {
        eprintln!("the desktop does not share its colours: {e}");
    }
}

async fn follow() -> ashpd::Result<()> {
    let dark = |s| match s {
        ColorScheme::PreferDark => Some(true),
        ColorScheme::PreferLight => Some(false),
        ColorScheme::NoPreference => None,
    };
    let accent = |c: ashpd::desktop::Color| pack([c.red(), c.green(), c.blue()]);
    let settings = Settings::new().await?;
    let mut schemes = std::pin::pin!(settings.receive_color_scheme_changed().await?);
    let mut accents = std::pin::pin!(settings.receive_accent_color_changed().await?);
    let mut now = Desktop {
        dark: settings.color_scheme().await.ok().and_then(dark),
        accent: settings.accent_color().await.ok().and_then(accent),
    };
    loop {
        post(Msg::Desktop(now));
        tokio::select! {
            Some(s) = schemes.next() => now.dark = dark(s),
            Some(c) = accents.next() => now.accent = accent(c),
            else => return Ok(()),
        }
    }
}

/// The portal sends numbers outside 0..=1 when no accent colour is set.
fn pack(rgb: [f64; 3]) -> Option<u32> {
    rgb.iter().try_fold(0, |all, c| {
        (0.0..=1.0)
            .contains(c)
            .then(|| all << 8 | (c * 255.0).round() as u32)
    })
}

/// Written by kde-material-you-colors, which builds a whole palette from the wallpaper.
fn palette_file() -> PathBuf {
    let user = env::var("USER").unwrap_or_default();
    PathBuf::from(format!("/tmp/kde-material-you-colors-{user}.json"))
}

fn kde_setting(key: &str) -> Option<String> {
    let text = fs::read_to_string(config_dir().join("kdeglobals")).ok()?;
    let prefix = format!("{key}=");
    text.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .map(str::to_owned)
}

/// Changes whenever the wallpaper or the light/dark scheme does.
pub fn stamp() -> [Option<SystemTime>; 2] {
    [palette_file(), config_dir().join("kdeglobals")]
        .map(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// For desktops that do not say whether they are dark.
pub fn seems_dark() -> bool {
    !kde_setting("ColorScheme").is_some_and(|s| s.to_lowercase().contains("light"))
}

pub fn font() -> Option<String> {
    let font = kde_setting("font")?;
    font.split(',').next().map(str::to_owned)
}

/// A complete set of colours, if the desktop has one.
pub fn palette(dark: bool) -> Option<Value> {
    let json: Value = serde_json::from_slice(&fs::read(palette_file()).ok()?).ok()?;
    json["schemes"]
        .get(if dark { "dark" } else { "light" })
        .cloned()
}

/// Asks which files to add. Empty if the question was cancelled.
pub async fn pick_files() -> Result<Vec<PathBuf>> {
    use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
    let picked = SelectedFiles::open_file()
        .title("Add sounds from audio or video")
        .accept_label("Add")
        .multiple(true)
        .filter(
            FileFilter::new("Audio and video")
                .mimetype("audio/*")
                .mimetype("video/*"),
        )
        .send()
        .await
        .and_then(|request| request.response());
    match picked {
        Ok(files) => Ok(files
            .uris()
            .iter()
            .filter_map(|u| file_path(u.as_str()))
            .collect()),
        Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => Ok(vec![]),
        Err(e) if no_portal(&e) => bail!(
            "Your desktop has no file picker for apps. \
            Install xdg-desktop-portal, or run: materialboard add FILE"
        ),
        Err(e) => bail!("The file picker did not open: {e}"),
    }
}

fn file_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let raw = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = (raw[i] == b'%')
            .then(|| raw.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(raw[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    Some(std::ffi::OsString::from_vec(out).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_decode_to_paths() {
        assert_eq!(
            file_path("file:///a/b%20c%C5%99.mp3"),
            Some("/a/b cř.mp3".into())
        );
        assert_eq!(file_path("file:///100%"), Some("/100%".into()));
        assert_eq!(file_path("https://x"), None);
    }

    #[test]
    fn portal_colours_are_read_safely() {
        assert_eq!(pack([1.0, 0.0, 0.5]), Some(0xff0080));
        assert_eq!(pack([-1.0, -1.0, -1.0]), None);
    }
}
