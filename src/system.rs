//! What the app needs from the system around it: microphones, autostart, helper programs.

use std::path::PathBuf;
use std::process::Command;
use std::{env, fs, io};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::store::config_dir;

pub const APP_ID: &str = "io.github.radioactiverm.MaterialBoard";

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

/// Whether the desktop has nobody who answers: small window managers often run without portals.
pub fn no_portal(e: &anyhow::Error) -> bool {
    match e.downcast_ref() {
        Some(ashpd::Error::PortalNotFound(_)) => true,
        Some(e) => e.to_string().contains("ServiceUnknown"),
        None => false,
    }
}

/// Something missing from this system, and the command that fixes it.
#[derive(PartialEq, Clone, Debug)]
pub struct Problem {
    pub title: &'static str,
    pub help: &'static str,
    pub command: Option<String>,
}

fn installed(program: &str) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

/// Reads a few files at most, so it can run again and again until everything is there.
pub fn problems() -> Vec<Problem> {
    let release = || fs::read_to_string("/etc/os-release").unwrap_or_default();
    let mut found = vec![];
    if !installed("ffmpeg") || !installed("ffprobe") {
        found.push(Problem {
            title: "FFmpeg is missing",
            help: "It reads your sound and video files. Without it no sound can be added or played.",
            command: install_command(&release(), Package::Ffmpeg),
        });
    }
    if !installed("pactl") {
        found.push(Problem {
            title: "pactl is missing",
            help: "It lists your microphones and sets the default one.",
            command: install_command(&release(), Package::Pactl),
        });
    }
    found
}

#[derive(Clone, Copy)]
enum Package {
    Ffmpeg,
    Pactl,
}

fn install_command(os_release: &str, package: Package) -> Option<String> {
    let field = |key: &str| {
        let line = os_release.lines().find_map(|l| l.strip_prefix(key))?;
        Some(line.trim_matches('"').to_lowercase())
    };
    let ids = [field("ID="), field("ID_LIKE=")];
    let mut ids = ids.iter().flatten().flat_map(|v| v.split_whitespace());
    let (install, ffmpeg, pactl) = ids.find_map(|id| match id {
        "arch" => Some(("pacman -S", "ffmpeg", "libpulse")),
        "debian" | "ubuntu" => Some(("apt install", "ffmpeg", "pulseaudio-utils")),
        "fedora" => Some(("dnf install", "ffmpeg-free", "pulseaudio-utils")),
        "suse" | "opensuse" => Some(("zypper install", "ffmpeg", "pulseaudio-utils")),
        "void" => Some(("xbps-install -S", "ffmpeg", "pulseaudio-utils")),
        "alpine" => Some(("apk add", "ffmpeg", "pulseaudio-utils")),
        _ => None,
    })?;
    let name = match package {
        Package::Ffmpeg => ffmpeg,
        Package::Pactl => pactl,
    };
    Some(format!("sudo {install} {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_commands_match_the_distribution() {
        let of = |text: &str, p| install_command(text, p);
        let arch = "NAME=\"CachyOS Linux\"\nID=cachyos\nID_LIKE=arch\n";
        assert_eq!(of(arch, Package::Pactl).unwrap(), "sudo pacman -S libpulse");
        let mint = "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
        assert_eq!(
            of(mint, Package::Ffmpeg).unwrap(),
            "sudo apt install ffmpeg"
        );
        let fedora = "ID=fedora\nVARIANT_ID=workstation\n";
        assert_eq!(
            of(fedora, Package::Ffmpeg).unwrap(),
            "sudo dnf install ffmpeg-free"
        );
        assert_eq!(of("ID=nixos\n", Package::Ffmpeg), None);
        assert_eq!(of("", Package::Ffmpeg), None);
    }
}
