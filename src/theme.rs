//! Material 3 colours. They follow the desktop, or a colour picked in the settings.

use std::path::PathBuf;
use std::time::SystemTime;
use std::{env, fs};

use ashpd::desktop::settings::{ColorScheme, Settings};
use futures_util::StreamExt;
use material_colors::color::Rgb;
use material_colors::dynamic_color::{DynamicScheme, Variant};
use material_colors::scheme::Scheme;
use serde_json::Value;
use slint::{Color, ComponentHandle};

use crate::store::{Mode, config_dir};
use crate::{AppWindow, Msg, Theme, post};

/// Colours offered in the settings.
pub const PRESETS: [(&str, u32); 6] = [
    ("Purple", 0x6750a4),
    ("Blue", 0x2563c9),
    ("Teal", 0x00897b),
    ("Green", 0x4c8c2b),
    ("Orange", 0xd9730d),
    ("Pink", 0xc2417c),
];

/// What the desktop says about its looks. Any part of it may be unknown.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Desktop {
    pub dark: Option<bool>,
    pub accent: Option<u32>,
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

pub fn parse_hex(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#').filter(|h| h.len() == 6)?;
    u32::from_str_radix(hex, 16).ok()
}

pub fn colour(rgb: u32) -> Color {
    Color::from_argb_encoded(0xff00_0000 | rgb)
}

macro_rules! roles {
    ($($key:literal, $field:ident => $set:ident;)*) => {
        fn apply_scheme(t: &Theme, s: &Scheme) {
            $(t.$set(Color::from_rgb_u8(s.$field.red, s.$field.green, s.$field.blue));)*
        }
        fn apply_json(t: &Theme, s: &Value) {
            $(if let Some(c) = s[$key].as_str().and_then(parse_hex) { t.$set(colour(c)); })*
        }
    };
}
roles! {
    "surface", surface => set_surface;
    "surfaceContainerLow", surface_container_low => set_container_low;
    "surfaceContainer", surface_container => set_container;
    "surfaceContainerHigh", surface_container_high => set_container_high;
    "surfaceContainerHighest", surface_container_highest => set_container_highest;
    "onSurface", on_surface => set_on_surface;
    "onSurfaceVariant", on_surface_variant => set_on_surface_variant;
    "outline", outline => set_outline;
    "outlineVariant", outline_variant => set_outline_variant;
    "primary", primary => set_primary;
    "onPrimary", on_primary => set_on_primary;
    "primaryContainer", primary_container => set_primary_container;
    "onPrimaryContainer", on_primary_container => set_on_primary_container;
    "secondaryContainer", secondary_container => set_secondary_container;
    "onSecondaryContainer", on_secondary_container => set_on_secondary_container;
    "tertiaryContainer", tertiary_container => set_tertiary_container;
    "onTertiaryContainer", on_tertiary_container => set_on_tertiary_container;
    "error", error => set_error;
    "errorContainer", error_container => set_error_container;
    "onErrorContainer", on_error_container => set_on_error_container;
    "inverseSurface", inverse_surface => set_inverse_surface;
    "inverseOnSurface", inverse_on_surface => set_inverse_on_surface;
}

fn scheme(seed: u32, dark: bool) -> Scheme {
    DynamicScheme::by_variant(Rgb::from_u32(seed), &Variant::TonalSpot, dark, None).into()
}

fn is_dark(mode: Mode, desktop: Desktop) -> bool {
    match mode {
        Mode::Light => false,
        Mode::Dark => true,
        Mode::System => desktop.dark.unwrap_or_else(|| {
            !kde_setting("ColorScheme").is_some_and(|s| s.to_lowercase().contains("light"))
        }),
    }
}

pub fn apply(ui: &AppWindow, mode: Mode, picked: Option<&str>, desktop: Desktop) {
    let t = ui.global::<Theme>();
    if let Some(font) = kde_setting("font")
        .as_deref()
        .and_then(|f| f.split(',').next())
    {
        t.set_font(font.into());
    }
    let dark = is_dark(mode, desktop);
    let picked = picked.and_then(parse_hex);
    let seed = picked.or(desktop.accent).unwrap_or(PRESETS[0].1);
    apply_scheme(&t, &scheme(seed, dark));
    if picked.is_none()
        && let Ok(json) = fs::read(palette_file())
        && let Ok(json) = serde_json::from_slice::<Value>(&json)
    {
        apply_json(&t, &json["schemes"][if dark { "dark" } else { "light" }]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_read_safely() {
        assert_eq!(parse_hex("#6750a4"), Some(0x6750a4));
        assert_eq!(parse_hex("6750a4"), None);
        assert_eq!(parse_hex("#67é0a"), None);
        assert_eq!(pack([1.0, 0.0, 0.5]), Some(0xff0080));
        assert_eq!(pack([-1.0, -1.0, -1.0]), None);
    }

    #[test]
    fn every_preset_is_readable_in_light_and_dark() {
        let luminance = |c: Rgb| {
            let part = |v: u8| (f32::from(v) / 255.0).powf(2.2);
            0.2126 * part(c.red) + 0.7152 * part(c.green) + 0.0722 * part(c.blue)
        };
        let contrast = |a, b| {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for (name, seed) in PRESETS {
            for dark in [false, true] {
                let s = scheme(seed, dark);
                for (ink, paper) in [
                    (s.on_surface, s.surface_container_highest),
                    (s.on_surface_variant, s.surface_container_high),
                    (s.on_primary, s.primary),
                    (s.on_secondary_container, s.secondary_container),
                    (s.on_tertiary_container, s.tertiary_container),
                ] {
                    assert!(contrast(ink, paper) >= 4.5, "{name}, dark: {dark}");
                }
                assert_eq!(luminance(s.surface) < 0.2, dark);
            }
        }
    }

    #[test]
    fn the_settings_win_over_the_desktop() {
        let light = Desktop {
            dark: Some(false),
            accent: None,
        };
        assert!(!is_dark(Mode::System, light));
        assert!(is_dark(Mode::Dark, light));
    }
}
