//! Linux: PipeWire for sound, desktop portals for hotkeys, files and colours.

pub mod audio;
mod desktop;
pub mod hotkeys;
pub mod ipc;
mod system;
mod tray;

use std::process::Command;

use ksni::TrayMethods;
use tokio::runtime::Runtime;

pub use desktop::{font, no_portal, palette, pick_files, seems_dark, stamp};
pub use system::*;

use crate::system::APP_ID;
use crate::{App, AppWindow};

/// The virtual microphone, as PipeWire and as people know it.
pub const MIC_NODE: &str = "materialboard_mic";
pub const MIC_LABEL: &str = "MaterialBoard Mic";
pub const MONO_FONT: &str = "monospace";

pub fn init() {}

/// Whether this microphone is the one we make.
pub fn ours(mic: Option<&str>) -> bool {
    mic == Some(MIC_NODE)
}

/// A helper program, ready to get its arguments.
pub fn command(program: &str) -> Command {
    Command::new(program)
}

/// Wayland decides by itself which window comes to the front.
pub fn raise(_: &AppWindow) {}

/// Starts everything that connects the app to the desktop, for as long as the second part lives.
pub fn start(runtime: &Runtime) -> (hotkeys::Hotkeys, impl Sized) {
    let (commands, hotkey_rx) = tokio::sync::mpsc::unbounded_channel();
    runtime.spawn(async {
        // First of all, or the desktop cannot tell which app is asking.
        if let Ok(id) = APP_ID.parse()
            && let Err(e) = ashpd::register_host_app(id).await
        {
            eprintln!("could not register with the desktop portal: {e}");
        }
        tokio::join!(desktop::watch(), hotkeys::run(hotkey_rx));
    });
    let tray = runtime.block_on(
        // At login we can be up before the panel is; the icon then appears once it is ready.
        tray::Tray.assume_sni_available(true).spawn(),
    );
    let tray = tray.inspect_err(|e| eprintln!("no tray icon: {e}")).ok();
    (hotkeys::Hotkeys::new(commands), tray)
}

impl App {
    /// Makes the virtual mic the system default, or gives that back to the real one.
    pub fn toggle_default_mic(&mut self) {
        let real = usize::try_from(self.ui.get_mic_index())
            .ok()
            .and_then(|i| self.mics.get(i))
            .map(|m| m.0.clone());
        let Some(real) = real else {
            return self.notify("Choose your microphone first.".into());
        };
        let target = if self.ui.get_default_mic() {
            real.as_str()
        } else {
            MIC_NODE
        };
        if let Err(e) = set_system_microphone(target) {
            self.notify(format!("The default mic was not changed: {e}"));
        }
        // From here on "the system default" no longer says which mic is the real one.
        self.config.mic = Some(real);
        self.save();
        self.refresh_mics();
    }
}
