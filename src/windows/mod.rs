//! Windows: WASAPI for sound, a virtual cable as the microphone, and a hidden window for
//! hotkeys and the icon near the clock.

pub mod audio;
mod devices;
pub mod hotkeys;
pub mod ipc;
mod keys;
mod shell;
mod system;

use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::Result;
use serde_json::Value;
use tokio::runtime::Runtime;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, SetForegroundWindow,
};
use windows::core::w;

pub use system::*;

use crate::{App, AppWindow};

/// What the microphone is called in other apps.
pub const MIC_LABEL: &str = "CABLE Output";
pub const MONO_FONT: &str = "Consolas";

pub fn init() {
    // SAFETY: neither call takes pointers.
    unsafe {
        // Started from a terminal, answers like --help belong there.
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        // Makes COM work on every thread, without choosing for the window's own thread.
        let _ = CoIncrementMTAUsage();
    }
}

/// Whether this microphone is the cable.
pub fn ours(mic: Option<&str>) -> bool {
    let cable = devices::cable(&devices::all(devices::Flow::Input), MIC_LABEL);
    cable.is_some() && cable.as_deref() == mic
}

pub fn seems_dark() -> bool {
    false
}

pub fn font() -> Option<String> {
    Some("Segoe UI".into())
}

/// Windows has one accent colour, not a whole set.
pub fn palette(_dark: bool) -> Option<Value> {
    None
}

/// The hidden window hears about new colours, so there are no files to watch.
pub fn stamp() -> [Option<SystemTime>; 2] {
    [None; 2]
}

/// Asks which files to add. Empty if the question was cancelled.
pub async fn pick_files() -> Result<Vec<PathBuf>> {
    let types = [
        "mp3", "wav", "ogg", "opus", "flac", "m4a", "aac", "wma", "mp4", "mkv", "mov", "webm",
        "avi", "mka", "wmv", "m4v",
    ];
    let ask = move || {
        rfd::FileDialog::new()
            .set_title("Add sounds from audio or video")
            .add_filter("Audio and video", &types)
            .add_filter("All files", &["*"])
            .pick_files()
    };
    Ok(tokio::task::spawn_blocking(ask).await?.unwrap_or_default())
}

/// Brings the window in front of others, also when it was minimised.
pub fn raise(ui: &AppWindow) {
    use slint::ComponentHandle;
    ui.window().set_minimized(false);
    let mut process = 0;
    // SAFETY: the pointer is valid during the call, and a missing window is an error.
    unsafe {
        if let Ok(window) = FindWindowW(None, w!("MaterialBoard")) {
            GetWindowThreadProcessId(window, Some(&mut process));
            if process == GetCurrentProcessId() {
                let _ = SetForegroundWindow(window);
            }
        }
    }
}

/// Starts everything that connects the app to Windows, for as long as the second part lives.
pub fn start(_runtime: &Runtime) -> (hotkeys::Hotkeys, impl Sized) {
    let shell = shell::start().expect("Windows can always make a hidden window");
    let closer = shell.closer();
    (hotkeys::Hotkeys::new(shell), closer)
}

impl App {
    /// Windows keeps the choice of the default microphone to its own settings.
    pub fn toggle_default_mic(&mut self) {
        if let Err(e) = system::open("ms-settings:sound") {
            self.notify(format!("Windows' sound settings did not open: {e}"));
        }
    }
}
