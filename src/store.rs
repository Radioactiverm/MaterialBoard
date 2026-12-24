//! The sound library on disk, and decoding audio files.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, io};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const APP_ID: &str = "net.local.materialboard";

#[derive(Serialize, Deserialize, Clone)]
pub struct Sound {
    pub id: u32,
    pub name: String,
    /// File name inside the app's own sounds folder.
    pub file: String,
    pub gain: f32,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub sounds: Vec<Sound>,
    pub next_id: u32,
    pub mic: Option<String>,
    /// Equaliser bands and boost for the microphone, in dB.
    pub eq: [f32; 5],
    pub boost: f32,
    pub voice_gain: f32,
    pub others_gain: f32,
    pub monitor_gain: f32,
    pub effect: u32,
    pub hotkeys: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sounds: vec![],
            next_id: 1,
            mic: None,
            eq: [0.0; 5],
            boost: 0.0,
            voice_gain: 1.0,
            others_gain: 0.8,
            monitor_gain: 0.5,
            effect: 0,
            hotkeys: false,
        }
    }
}

pub fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).expect("HOME is set")
}

fn base(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(fallback), PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    base("XDG_CONFIG_HOME", ".config")
}

fn config_file() -> PathBuf {
    config_dir().join("materialboard/config.json")
}

pub fn sounds_dir() -> PathBuf {
    base("XDG_DATA_HOME", ".local/share").join("materialboard/sounds")
}

impl Config {
    pub fn load() -> Config {
        let path = config_file();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Config::default(),
            Err(e) => {
                eprintln!("cannot read {}: {e}", path.display());
                return Config::default();
            }
        };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            // Keep the damaged file: overwriting it would lose the whole library.
            let aside = path.with_extension("json.broken");
            eprintln!(
                "settings are damaged ({e}), keeping them as {}",
                aside.display()
            );
            let _ = fs::rename(&path, aside);
            Config::default()
        })
    }

    pub fn save(&self) -> Result<()> {
        let path = config_file();
        fs::create_dir_all(path.parent().context("config path has a parent")?)?;
        // Write beside it, then swap in, so a crash cannot leave half a file.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

/// Decodes anything ffmpeg can read to interleaved stereo f32 at 48 kHz.
pub fn decode(path: &Path) -> Result<Vec<f32>> {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        // Five minutes keeps one clip under 120 MB of memory.
        .args([
            "-t", "300", "-vn", "-f", "f32le", "-ac", "2", "-ar", "48000", "-",
        ])
        .stdin(Stdio::null())
        .output()
        .context("ffmpeg is not installed")?;
    if !out.status.success() || out.stdout.is_empty() {
        let why = String::from_utf8_lossy(&out.stderr);
        bail!("{}", why.lines().last().unwrap_or("no audio in this file"));
    }
    Ok(out
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

/// Bar heights (0..1) for the little waveform on each tile.
pub fn waveform(samples: &[f32], bars: usize) -> Vec<f32> {
    let step = samples.len().div_ceil(bars).max(1);
    let peaks: Vec<f32> = samples
        .chunks(step)
        .map(|c| c.iter().fold(0.0f32, |m, s| m.max(s.abs())))
        .collect();
    let top = peaks.iter().fold(0.001f32, |m, p| m.max(*p));
    peaks.iter().map(|p| (p / top).max(0.08)).collect()
}

/// (node name, label) of every real microphone.
pub fn microphones() -> Vec<(String, String)> {
    #[derive(Deserialize)]
    struct Source {
        name: String,
        description: String,
        #[serde(default)]
        monitor_source: String,
    }
    let Ok(out) = Command::new("pactl")
        .args(["-f", "json", "list", "sources"])
        .output()
    else {
        return vec![];
    };
    let all: Vec<Source> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    all.into_iter()
        .filter(|s| {
            s.monitor_source.is_empty()
                && !s.name.ends_with(".monitor")
                && s.name != crate::engine::NODE_NAME
        })
        .map(|s| (s.name, s.description))
        .collect()
}

/// The node apps record from when they do not ask for a particular mic.
pub fn system_microphone() -> Option<String> {
    let out = Command::new("pactl")
        .arg("get-default-source")
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub fn set_system_microphone(node: &str) -> Result<()> {
    let out = Command::new("pactl")
        .args(["set-default-source", node])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// The mic to use when none was chosen: the system default, unless that is our own.
pub fn default_microphone(mics: &[(String, String)]) -> Option<String> {
    let name = system_microphone()?;
    mics.iter()
        .find(|m| m.0 == name)
        .or(mics.first())
        .map(|m| m.0.clone())
}

fn autostart_file() -> PathBuf {
    config_dir().join(format!("autostart/{APP_ID}.desktop"))
}

pub fn autostart_enabled() -> bool {
    autostart_file().exists()
}

pub fn set_autostart(on: bool) -> Result<()> {
    let path = autostart_file();
    if !on {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(path.parent().context("autostart path has a parent")?)?;
    let exe = env::current_exe()?;
    fs::write(
        path,
        format!(
            "[Desktop Entry]\nType=Application\nName=MaterialBoard\nExec=\"{}\" --hidden\nIcon={APP_ID}\n",
            exe.display()
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_files_still_load() {
        let c: Config = serde_json::from_str(r#"{"sounds":[],"mic":"x"}"#).unwrap();
        assert_eq!(c.mic.as_deref(), Some("x"));
        assert_eq!(c.next_id, 1);
    }

    #[test]
    fn waveform_has_the_right_shape() {
        let mut s = vec![0.0; 4800];
        s[4000] = 0.5;
        let w = waveform(&s, 36);
        assert!(w.len() <= 36);
        assert_eq!(w.iter().filter(|x| **x == 1.0).count(), 1);
        assert!(waveform(&[], 36).is_empty());
    }

    #[test]
    fn decoding_rejects_a_file_that_is_not_audio() {
        assert!(decode(Path::new("Cargo.toml")).is_err());
    }
}
