//! Global hotkeys. Windows leaves the choice of keys to the app, so they live in our
//! settings and are chosen in our own dialog. `shell` registers them.

use std::collections::BTreeMap;

use slint::{ComponentHandle, ModelRc, VecModel};

use super::keys::{self, Keys};
use super::shell::Shell;
use crate::keys::{MUTE, STOP_ALL, for_sound};
use crate::{App, KeysDialogRow, with_app};

pub struct Hotkeys {
    shell: Shell,
    /// What each row of the dialog is for.
    rows: Vec<String>,
    /// The row that gets the next keys. They count once everything was let go of first.
    waiting: Option<(usize, bool)>,
}

impl Hotkeys {
    pub fn new(shell: Shell) -> Hotkeys {
        Hotkeys {
            shell,
            rows: vec![],
            waiting: None,
        }
    }
    pub fn failed(&mut self) {}
}

/// Gives keys to one action, and takes them from any other.
fn assign(all: &mut BTreeMap<String, Keys>, action: &str, keys: Keys) {
    all.retain(|_, k| *k != keys);
    all.insert(action.to_owned(), keys);
}

impl App {
    /// Registers the hotkeys in the settings.
    pub fn bind_hotkeys(&mut self) {
        let sounds = &self.config.sounds;
        let exists = |action: &str| {
            action == STOP_ALL || action == MUTE || sounds.iter().any(|s| for_sound(s.id) == action)
        };
        self.config.keys.retain(|action, _| exists(action));
        self.triggers = self
            .config
            .keys
            .iter()
            .map(|(action, k)| (action.clone(), keys::describe(*k)))
            .collect();
        self.config.hotkeys = !self.config.keys.is_empty();
        self.ui.set_hotkeys_on(self.config.hotkeys);
        self.hotkeys.shell.register(self.config.keys.clone());
        self.rebuild();
        self.show_keys();
    }

    pub fn sound_removed(&mut self) {
        self.bind_hotkeys();
        self.save();
    }

    pub fn hotkeys_clicked(&mut self) {
        let dialog = self.ui.global::<crate::Keys>();
        dialog.on_choose(|row| {
            with_app(|a| a.choose_keys(row as usize));
        });
        dialog.on_clear(|row| {
            with_app(|a| {
                if let Some(action) = a.hotkeys.rows.get(row as usize) {
                    a.config.keys.remove(action);
                    a.stop_choosing();
                    a.save();
                }
            });
        });
        dialog.on_close(|| {
            with_app(|a| {
                a.stop_choosing();
                a.ui.global::<crate::Keys>().set_open(false);
            });
        });
        dialog.set_problem("".into());
        dialog.set_open(true);
        self.show_keys();
    }

    fn show_keys(&mut self) {
        let mut rows = vec![
            (STOP_ALL.to_owned(), "Stop all sounds".to_owned()),
            (MUTE.to_owned(), "Mute or unmute my voice".to_owned()),
        ];
        let sounds = self.config.sounds.iter();
        rows.extend(sounds.map(|s| (for_sound(s.id), format!("Play {}", s.name))));
        let shown = rows.iter().map(|(action, name)| KeysDialogRow {
            name: name.into(),
            keys: self
                .triggers
                .get(action)
                .cloned()
                .unwrap_or_default()
                .into(),
        });
        let dialog = self.ui.global::<crate::Keys>();
        dialog.set_rows(ModelRc::new(VecModel::from_iter(shown)));
        self.hotkeys.rows = rows.into_iter().map(|r| r.0).collect();
    }

    fn choose_keys(&mut self, row: usize) {
        self.hotkeys.waiting = Some((row, false));
        // Or pressing one that is taken would play its sound.
        self.hotkeys.shell.register(BTreeMap::new());
        let dialog = self.ui.global::<crate::Keys>();
        dialog.set_problem("".into());
        dialog.set_waiting(row as i32);
    }

    fn stop_choosing(&mut self) {
        self.hotkeys.waiting = None;
        self.ui.global::<crate::Keys>().set_waiting(-1);
        self.bind_hotkeys();
    }

    /// Watches the keyboard while a row waits for its keys.
    pub fn hotkeys_tick(&mut self) {
        let Some((row, ready)) = self.hotkeys.waiting else {
            return;
        };
        if !self.ui.window().is_visible() {
            return self.stop_choosing();
        }
        const ESCAPE: Keys = (0, 0x1b);
        match keys::pressed() {
            None => self.hotkeys.waiting = Some((row, true)),
            Some(_) if !ready => {} // still the key that pressed the button
            Some(ESCAPE) => self.stop_choosing(),
            Some(k) if keys::allowed(k) => {
                if let Some(action) = self.hotkeys.rows.get(row) {
                    assign(&mut self.config.keys, action, k);
                }
                self.stop_choosing();
                self.save();
            }
            Some(_) => self.ui.global::<crate::Keys>().set_problem(
                "Hold Ctrl, Alt or the Windows key with it, or you couldn't type that key any more."
                    .into(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_only_one_thing() {
        let mut all = BTreeMap::new();
        assign(&mut all, "mute", (2, 0x41));
        assign(&mut all, "sound-1", (2, 0x42));
        assign(&mut all, "sound-2", (2, 0x41));
        assert_eq!(all.len(), 2);
        assert_eq!(all.get("sound-2"), Some(&(2, 0x41)));
        assert!(!all.contains_key("mute"));
    }
}
