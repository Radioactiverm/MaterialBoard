//! Material 3 colours. Follows kde-material-you-colors, so the app matches the wallpaper.

use std::path::PathBuf;
use std::time::SystemTime;
use std::{env, fs};

use serde_json::Value;
use slint::{Color, ComponentHandle};

use crate::store::config_dir;
use crate::{AppWindow, Theme};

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

fn parse_hex(s: &str) -> Option<Color> {
    let n = u32::from_str_radix(s.strip_prefix('#')?, 16).ok()?;
    (s.len() == 7).then(|| Color::from_argb_encoded(0xff00_0000 | n))
}

pub fn apply(ui: &AppWindow) {
    let t = ui.global::<Theme>();
    if let Some(font) = kde_setting("font")
        .as_deref()
        .and_then(|f| f.split(',').next())
    {
        t.set_font(font.into());
    }
    let light = kde_setting("ColorScheme").is_some_and(|s| s.to_lowercase().contains("light"));
    let Some(json) = fs::read(palette_file())
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return; // no generator: keep the built-in palette
    };
    let scheme = &json["schemes"][if light { "light" } else { "dark" }];
    macro_rules! colours {
        ($($key:literal => $set:ident),* $(,)?) => {
            $(if let Some(c) = scheme[$key].as_str().and_then(parse_hex) { t.$set(c); })*
        };
    }
    colours! {
        "surface" => set_surface,
        "surfaceContainerLow" => set_container_low,
        "surfaceContainer" => set_container,
        "surfaceContainerHigh" => set_container_high,
        "surfaceContainerHighest" => set_container_highest,
        "onSurface" => set_on_surface,
        "onSurfaceVariant" => set_on_surface_variant,
        "outline" => set_outline,
        "outlineVariant" => set_outline_variant,
        "primary" => set_primary,
        "onPrimary" => set_on_primary,
        "primaryContainer" => set_primary_container,
        "onPrimaryContainer" => set_on_primary_container,
        "secondaryContainer" => set_secondary_container,
        "onSecondaryContainer" => set_on_secondary_container,
        "tertiaryContainer" => set_tertiary_container,
        "onTertiaryContainer" => set_on_tertiary_container,
        "error" => set_error,
        "errorContainer" => set_error_container,
        "onErrorContainer" => set_on_error_container,
        "inverseSurface" => set_inverse_surface,
        "inverseOnSurface" => set_inverse_on_surface,
    }
}
