//! Microphones, starting with Windows, colours, and missing programs.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::{env, iter};

use anyhow::{Result, bail};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use super::devices::{self, Flow};
use crate::system::Problem;
use crate::theme::Desktop;

/// (id, name) of every real microphone.
pub fn microphones() -> Vec<(String, String)> {
    let mut mics = devices::all(Flow::Input);
    mics.retain(|m| !devices::is_cable(&m.1));
    mics
}

/// What apps record from when they do not ask for a particular mic.
pub fn system_microphone() -> Option<String> {
    devices::default(Flow::Input)
}

// ---- The registry ----

fn read_number(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4);
    // SAFETY: the pointers are valid during the call, and `size` says how much room there is.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    read.is_ok().then_some(value)
}

fn read_text(root: HKEY, key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut size = 0;
    // SAFETY: the pointers are valid during each call. The second one gets as much room as
    // the first one asked for, and fails if that is no longer enough.
    unsafe {
        RegGetValueW(root, key, name, RRF_RT_REG_SZ, None, None, Some(&mut size))
            .ok()
            .ok()?;
        let mut text = vec![0u16; size as usize / 2 + 1];
        size = (text.len() * 2) as u32;
        let to = Some(text.as_mut_ptr().cast());
        RegGetValueW(root, key, name, RRF_RT_REG_SZ, None, to, Some(&mut size))
            .ok()
            .ok()?;
        let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end]))
    }
}

const AUTOSTART: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("MaterialBoard");

pub fn autostart_enabled() -> bool {
    read_text(HKEY_CURRENT_USER, AUTOSTART, NAME).is_some()
}

pub fn set_autostart(on: bool) -> Result<()> {
    // SAFETY: all strings live through the calls, and the size is in bytes with the end mark.
    unsafe {
        if on {
            let command = format!("\"{}\" --hidden", env::current_exe()?.display());
            let command: Vec<u16> = command.encode_utf16().chain([0]).collect();
            let size = (command.len() * 2) as u32;
            let data = Some(command.as_ptr().cast());
            RegSetKeyValueW(HKEY_CURRENT_USER, AUTOSTART, NAME, REG_SZ.0, data, size).ok()?;
        } else if autostart_enabled() {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, AUTOSTART, NAME).ok()?;
        }
    }
    Ok(())
}

/// The light or dark choice and the accent colour from Windows' own settings.
pub fn look() -> Desktop {
    const THEME: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    const COLOURS: PCWSTR = w!(r"Software\Microsoft\Windows\DWM");
    Desktop {
        dark: read_number(THEME, w!("AppsUseLightTheme")).map(|light| light == 0),
        accent: read_number(COLOURS, w!("AccentColor")).map(from_bgr),
    }
}

/// Windows stores blue in the highest place and red in the lowest.
fn from_bgr(c: u32) -> u32 {
    (c & 0xff) << 16 | (c & 0xff00) | (c >> 16 & 0xff)
}

// ---- Other programs ----

/// Opens a web page or a folder in the program Windows uses for it.
pub fn open(target: &str) -> Result<()> {
    let target = HSTRING::from(target);
    // SAFETY: the strings live through the call. Above 32 means it worked.
    let result = unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL) };
    if result.0 as usize <= 32 {
        bail!("nothing could open it");
    }
    Ok(())
}

/// Where a program is: beside this one, on the search path, or where winget puts programs.
/// The path is read again each time, because Windows does not tell running programs about
/// what was installed since they started.
fn find(program: &str) -> Option<PathBuf> {
    const SYSTEM: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
    let file = format!("{program}.exe");
    let beside = env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.to_owned()));
    let winget =
        env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Microsoft\WinGet\Links"));
    let paths = [
        env::var("PATH").ok(),
        read_text(HKEY_CURRENT_USER, w!("Environment"), w!("Path")),
        read_text(HKEY_LOCAL_MACHINE, SYSTEM, w!("Path")),
    ];
    beside
        .into_iter()
        .chain(winget)
        .chain(paths.iter().flatten().flat_map(env::split_paths))
        .map(|dir| dir.join(&file))
        .find(|p| p.is_absolute() && p.is_file())
}

/// A helper program, ready to get its arguments. It opens no console window.
pub fn command(program: &str) -> Command {
    let mut command = Command::new(find(program).unwrap_or_else(|| program.into()));
    command.creation_flags(CREATE_NO_WINDOW.0);
    command
}

/// Looks at a few files and the list of devices, so it can run again and again.
pub fn problems() -> Vec<Problem> {
    let cable = devices::cable(&devices::all(Flow::Output), "CABLE Input").is_none();
    let cable = cable.then_some(Problem {
        title: "VB-CABLE is missing",
        help: "This free driver is the microphone your other apps will use. Unpack the download, \
            run VBCABLE_Setup_x64.exe as administrator, and restart your computer.",
        command: None,
        link: Some("https://vb-audio.com/Cable/"),
    });
    let ffmpeg = find("ffmpeg").is_none() || find("ffprobe").is_none();
    let ffmpeg = ffmpeg.then(|| Problem {
        title: "FFmpeg is missing",
        help: "It reads your sound and video files. Without it no sound can be added or played. \
            Run this in the Terminal app:",
        command: Some("winget install Gyan.FFmpeg".into()),
        link: None,
    });
    iter::chain(cable, ffmpeg).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_colours_are_turned_around() {
        assert_eq!(from_bgr(0xffd4_7800), 0x0078d4);
    }

    #[test]
    fn missing_values_are_no_error() {
        assert_eq!(
            read_text(HKEY_CURRENT_USER, w!("No Such Key"), w!("x")),
            None
        );
        assert_eq!(read_number(w!("No Such Key"), w!("x")), None);
        assert!(find("no-such-program-at-all").is_none());
    }
}
