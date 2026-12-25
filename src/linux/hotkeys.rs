//! Global hotkeys through the desktop portal, which is the only route that works on
//! Wayland while a game has focus. The desktop owns the key choices; we get told an id.

use std::collections::HashMap;

use anyhow::Result;
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut};
use futures_util::StreamExt;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use super::no_portal;
use crate::keys::{self, message_for};
use crate::{App, Msg, post};

pub enum HotkeyCmd {
    /// (Re)register these sounds. The desktop asks about any it has not seen before.
    Bind(Vec<(u32, String)>),
    /// Open the desktop's own shortcut editor.
    Configure,
}

/// The app's end: what to register, and what already is.
pub struct Hotkeys {
    commands: UnboundedSender<HotkeyCmd>,
    /// Sounds the desktop currently has hotkeys registered for.
    bound: Option<Vec<u32>>,
}

impl Hotkeys {
    pub fn new(commands: UnboundedSender<HotkeyCmd>) -> Hotkeys {
        Hotkeys {
            commands,
            bound: None,
        }
    }
    pub fn failed(&mut self) {
        self.bound = None;
    }
}

impl App {
    pub fn bind_hotkeys(&mut self) {
        let sounds: Vec<_> = self
            .config
            .sounds
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect();
        self.hotkeys.bound = Some(sounds.iter().map(|s| s.0).collect());
        let _ = self.hotkeys.commands.send(HotkeyCmd::Bind(sounds));
    }

    pub fn hotkeys_clicked(&mut self) {
        let ids: Vec<u32> = self.config.sounds.iter().map(|s| s.id).collect();
        if self.hotkeys.bound.as_ref() == Some(&ids) {
            let _ = self.hotkeys.commands.send(HotkeyCmd::Configure);
        } else {
            self.bind_hotkeys();
        }
    }

    /// The desktop keeps the keys, so there is nothing to look after here.
    pub fn hotkeys_tick(&mut self) {}
    pub fn sound_removed(&mut self) {}
}

fn report(shortcuts: &[Shortcut]) {
    let map: HashMap<String, String> = shortcuts
        .iter()
        .map(|s| (s.id().to_owned(), s.trigger_description().to_owned()))
        .collect();
    post(Msg::Hotkeys(map));
}

pub async fn run(mut commands: UnboundedReceiver<HotkeyCmd>) {
    let mut next = commands.recv().await;
    while let Some(cmd) = next {
        next = match cmd {
            HotkeyCmd::Configure => commands.recv().await,
            HotkeyCmd::Bind(sounds) => match session(sounds, &mut commands).await {
                Ok(next) => next,
                Err(e) => {
                    post(Msg::HotkeysFailed(explain(&e)));
                    commands.recv().await
                }
            },
        };
    }
}

fn explain(e: &anyhow::Error) -> String {
    if e.downcast_ref().is_some_and(no_portal) {
        "your desktop doesn't offer them to apps. Set a shortcut for \"materialboard play NAME\" \
            in its keyboard settings instead."
            .into()
    } else {
        e.to_string()
    }
}

/// Serves one set of shortcuts until a new set arrives, which it returns.
async fn session(
    sounds: Vec<(u32, String)>,
    commands: &mut UnboundedReceiver<HotkeyCmd>,
) -> Result<Option<HotkeyCmd>> {
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let mut activated = std::pin::pin!(portal.receive_activated().await?);
    let mut changed = std::pin::pin!(portal.receive_shortcuts_changed().await?);

    let mut wanted = vec![
        NewShortcut::new(keys::STOP_ALL, "Stop all sounds"),
        NewShortcut::new(keys::MUTE, "Mute or unmute my voice"),
    ];
    wanted.extend(
        sounds
            .iter()
            .map(|(id, name)| NewShortcut::new(keys::for_sound(*id), format!("Play {name}"))),
    );
    let bound = portal
        .bind_shortcuts(&session, &wanted, None, Default::default())
        .await?;
    report(bound.response()?.shortcuts());

    loop {
        tokio::select! {
            Some(event) = activated.next() => {
                if let Some(msg) = message_for(event.shortcut_id()) {
                    post(msg);
                }
            }
            Some(event) = changed.next() => report(event.shortcuts()),
            cmd = commands.recv() => match cmd {
                Some(HotkeyCmd::Configure) => {
                    if let Err(e) = portal.configure_shortcuts(&session, None, Default::default()).await {
                        post(Msg::HotkeysFailed(e.to_string()));
                    }
                }
                other => {
                    let _ = session.close().await;
                    return Ok(other);
                }
            },
        }
    }
}
