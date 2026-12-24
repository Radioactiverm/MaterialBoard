//! Global hotkeys through the desktop portal, which is the only route that works on
//! Wayland while a game has focus. The desktop owns the key choices; we get told an id.

use std::collections::HashMap;

use anyhow::Result;
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut};
use futures_util::StreamExt;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{Msg, post, system};

pub enum HotkeyCmd {
    /// (Re)register these sounds. The desktop asks about any it has not seen before.
    Bind(Vec<(u32, String)>),
    /// Open the desktop's own shortcut editor.
    Configure,
}

fn report(shortcuts: &[Shortcut]) {
    let map: HashMap<String, String> = shortcuts
        .iter()
        .map(|s| (s.id().to_owned(), s.trigger_description().to_owned()))
        .collect();
    post(Msg::Hotkeys(map));
}

fn message_for(id: &str) -> Option<Msg> {
    match id {
        "stop-all" => Some(Msg::StopAll),
        "mute" => Some(Msg::ToggleMute),
        _ => id.strip_prefix("sound-")?.parse().ok().map(Msg::Trigger),
    }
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
    if system::no_portal(e) {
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
        NewShortcut::new("stop-all", "Stop all sounds"),
        NewShortcut::new("mute", "Mute or unmute my voice"),
    ];
    wanted.extend(
        sounds
            .iter()
            .map(|(id, name)| NewShortcut::new(format!("sound-{id}"), format!("Play {name}"))),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_ids_map_to_actions() {
        assert!(matches!(message_for("sound-12"), Some(Msg::Trigger(12))));
        assert!(matches!(message_for("stop-all"), Some(Msg::StopAll)));
        assert!(message_for("sound-x").is_none());
        assert!(message_for("other").is_none());
    }
}
