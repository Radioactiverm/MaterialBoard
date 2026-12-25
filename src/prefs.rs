//! The settings screen and the first-run introduction.

use std::sync::atomic::Ordering::Relaxed;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::store::{Again, Mode};
use crate::system::Problem;
use crate::{App, AppWindow, Place, Prefs, Setting, os, store, theme, web, with_app};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

impl App {
    pub fn show_prefs(&self) {
        let (p, c) = (self.ui.global::<Prefs>(), &self.config);
        p.set_mode(c.mode as i32);
        p.set_colour(preset(c.colour.as_deref()));
        p.set_again(c.again as i32);
        p.set_one_at_a_time(c.one_at_a_time);
        p.set_sort_by_name(c.sort_by_name);
        p.set_duck(c.duck);
        p.set_keep_running(c.keep_running);
        p.set_always_on(c.always_on);
        p.set_autostart(os::autostart_enabled());
    }

    fn change_prefs(&mut self, change: impl FnOnce(&mut App)) {
        change(self);
        self.save();
        self.show_prefs();
    }

    fn flip(&mut self, setting: Setting) {
        self.change_prefs(|a| match setting {
            Setting::Autostart => {
                if let Err(e) = os::set_autostart(!os::autostart_enabled()) {
                    a.notify(format!("Start at login was not changed: {e}"));
                }
            }
            Setting::KeepRunning => a.config.keep_running = !a.config.keep_running,
            Setting::AlwaysOn => {
                a.config.always_on = !a.config.always_on;
                a.engine.shared.always_on.store(a.config.always_on, Relaxed);
            }
            Setting::OneAtATime => a.config.one_at_a_time = !a.config.one_at_a_time,
            Setting::SortByName => {
                a.config.sort_by_name = !a.config.sort_by_name;
                a.rebuild();
            }
        });
    }

    fn open_place(&mut self, place: Place) {
        let target = match place {
            Place::Sounds => {
                let dir = store::sounds_dir();
                let _ = std::fs::create_dir_all(&dir); // it appears with the first sound
                dir.to_string_lossy().into_owned()
            }
            Place::Source => REPOSITORY.into(),
            Place::Issues => format!("{REPOSITORY}/issues"),
            Place::Licence => format!("{REPOSITORY}/blob/main/LICENSE"),
        };
        if let Err(e) = os::open(&target) {
            self.notify(e.to_string());
        }
    }

    /// Looks again for what the app needs, so a message goes away once it is installed.
    pub fn check_system(&mut self) {
        let now = os::problems();
        if now == self.problems {
            return;
        }
        let had_ffmpeg_trouble = self.clips.values().any(Result::is_err);
        if now.len() < self.problems.len() && had_ffmpeg_trouble {
            let failed: Vec<u32> = self
                .clips
                .iter()
                .filter(|c| c.1.is_err())
                .map(|c| *c.0)
                .collect();
            failed.into_iter().for_each(|id| self.reload(id));
        }
        let shown = now.iter().map(|p: &Problem| crate::Problem {
            title: p.title.into(),
            help: p.help.into(),
            command: p.command.clone().unwrap_or_default().into(),
            link: p.link.unwrap_or_default().into(),
        });
        let shown = ModelRc::new(VecModel::from_iter(shown));
        self.ui.global::<Prefs>().set_problems(shown);
        self.problems = now;
        self.refresh_mics();
    }
}

/// The number the settings screen uses: 0 follows the desktop.
fn preset(colour: Option<&str>) -> i32 {
    let picked = colour.and_then(theme::parse_hex);
    let at = theme::PRESETS.iter().position(|p| Some(p.1) == picked);
    at.map_or(0, |i| i as i32 + 1)
}

pub fn connect(ui: &AppWindow) {
    let p = ui.global::<Prefs>();
    p.set_version(env!("CARGO_PKG_VERSION").into());
    p.set_windows(cfg!(windows));
    p.set_mic_name(os::MIC_LABEL.into());
    let colours = theme::PRESETS.map(|(name, rgb)| (theme::colour(rgb), name.into()));
    p.set_colours(ModelRc::new(VecModel::from(colours.to_vec())));
    p.on_set_mode(|i| {
        with_app(|a| {
            a.change_prefs(|a| {
                a.config.mode = [Mode::System, Mode::Light, Mode::Dark][i.clamp(0, 2) as usize];
            });
            a.apply_theme();
        });
    });
    p.on_set_colour(|i| {
        with_app(|a| {
            a.change_prefs(|a| {
                let picked = usize::try_from(i - 1)
                    .ok()
                    .and_then(|i| theme::PRESETS.get(i));
                a.config.colour = picked.map(|p| format!("#{:06x}", p.1));
            });
            a.apply_theme();
        });
    });
    p.on_set_again(|i| {
        with_app(|a| {
            a.change_prefs(|a| {
                let all = [Again::Restart, Again::Stop, Again::Overlap];
                a.config.again = all[i.clamp(0, 2) as usize];
            });
        });
    });
    p.on_set_duck(|v| {
        with_app(|a| {
            a.config.duck = v;
            a.engine.shared.duck.set(v);
            a.dirty = true; // written by the next tick, not on every pixel of a drag
        });
    });
    p.on_flip(|s| {
        with_app(|a| a.flip(s));
    });
    p.on_open(|place| {
        with_app(|a| a.open_place(place));
    });
    p.on_open_link(|url| {
        with_app(|a| {
            if let Err(e) = os::open(&url) {
                a.notify(e.to_string());
            }
        });
    });
    p.on_forget_key(|| {
        with_app(|a| match web::forget_key() {
            Ok(()) => a.ui.set_online_key(false),
            Err(e) => a.notify(format!("The key was not removed: {e}")),
        });
    });
    ui.on_welcomed(|| {
        with_app(|a| {
            a.config.welcomed = true;
            a.save();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_colours_find_their_place_on_the_screen() {
        assert_eq!(preset(None), 0);
        assert_eq!(preset(Some("#6750a4")), 1);
        assert_eq!(preset(Some("nonsense")), 0);
    }
}
