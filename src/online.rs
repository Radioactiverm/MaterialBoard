//! The "Find sounds online" dialog.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::{fs, thread};

use anyhow::Result;
use slint::{Model, ModelRc, VecModel};

use crate::engine::Preview;
use crate::store::{self, Source};
use crate::web::{self, Found, Page, SearchError};
use crate::{App, AppWindow, Msg, OnlineItem, dsp, import, post, with_app};

#[derive(Default)]
pub struct Online {
    words: String,
    page: u32,
    /// Counts searches, so a slow old one cannot replace a newer one.
    round: u32,
    found: Vec<Found>,
    preview: Option<(u64, Arc<Preview>)>,
    /// The sound to play once it has been fetched.
    wanted: Option<u64>,
    adding: Vec<u64>,
    /// Pasted links still being fetched.
    links: u32,
}

/// Fetched sounds are kept only while the dialog is open.
fn cache() -> PathBuf {
    store::cache_dir().join("online")
}

fn fetch(sound: &Found) -> Result<PathBuf> {
    let file = cache().join(format!("{}.ogg", sound.id));
    if !file.exists() {
        web::download(sound.sound_url(), &file)?;
    }
    Ok(file)
}

fn load_preview(sound: &Found) -> Result<Arc<Preview>> {
    let file = fetch(sound)?;
    let (edit, _) = store::probe(&file)?;
    let tracks = store::decode_tracks(&file, &edit)?;
    let level = dsp::mix(&tracks, &edit.volumes()).1;
    let preview = Preview::new(tracks, level);
    preview.volumes.iter().for_each(|v| v.set(1.0));
    Ok(Arc::new(preview))
}

fn length(seconds: f32) -> String {
    if seconds < 10.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{}:{:02}", seconds as u32 / 60, seconds as u32 % 60)
    }
}

/// Freesound names often are file names.
fn tidy(name: &str) -> String {
    let kinds = ["wav", "mp3", "ogg", "flac", "aif", "aiff", "m4a"];
    let stem = match name.rsplit_once('.') {
        Some((stem, end)) if kinds.contains(&end.to_lowercase().as_str()) => stem,
        _ => name,
    };
    stem.replace('_', " ")
}

impl App {
    fn online_status(&self, text: &str) {
        self.ui.set_online_status(text.into());
    }

    /// Searches Freesound, or adds the sound if the text is a MyInstants link.
    fn online_go(&mut self, text: &str) {
        let text = text.trim();
        if web::looks_like_link(text) {
            return self.add_link(text);
        }
        if text.is_empty() {
            return;
        }
        self.stop_online();
        self.online.words = text.into();
        self.online.page = 0;
        self.online.found.clear();
        self.show_found();
        self.search_more();
    }

    fn search_more(&mut self) {
        let Some(key) = web::key() else {
            return self.ui.set_online_key(false);
        };
        self.online.round += 1;
        let (round, page) = (self.online.round, self.online.page + 1);
        let words = self.online.words.clone();
        self.ui.set_online_more(false);
        self.online_status("Searching…");
        thread::spawn(move || {
            let result = web::search(&key, &words, page);
            post(Msg::Found { round, result });
        });
    }

    pub fn found(&mut self, round: u32, result: Result<Page, SearchError>) {
        if round != self.online.round {
            return;
        }
        match result {
            Ok(page) => {
                self.online.page += 1;
                self.online.found.extend(page.sounds);
                self.ui.set_online_more(page.more);
                self.online_status(&match page.total {
                    0 => "Nothing found. Try other words, in English if you can.".into(),
                    1 => "1 sound".into(),
                    n => format!("{n} sounds"),
                });
                self.show_found();
            }
            Err(SearchError::BadKey) => {
                self.ui.set_online_key(false);
                self.online_status("Freesound did not accept this key.");
            }
            Err(SearchError::Other(e)) => {
                self.ui.set_online_more(self.online.page > 0);
                self.online_status(&format!("{e}."));
            }
        }
    }

    pub fn show_found(&self) {
        let online = &self.online;
        let playing = online.preview.as_ref();
        let playing = playing.filter(|p| p.1.playing.load(Relaxed)).map(|p| p.0);
        let mine = |f: &Found| {
            let sources = self.config.sounds.iter().filter_map(|s| s.source.as_ref());
            sources.into_iter().any(|s| s.url == f.url)
        };
        let items = online.found.iter().map(|f| OnlineItem {
            name: f.name.as_str().into(),
            detail: format!("{} · {} · {}", length(f.duration), f.username, f.terms()).into(),
            playing: playing == Some(f.id),
            loading: online.wanted == Some(f.id),
            adding: online.adding.contains(&f.id),
            added: mine(f),
        });
        let shown = self.ui.get_online_found();
        if shown.row_count() == online.found.len() {
            for (i, item) in items.enumerate() {
                if shown.row_data(i).as_ref() != Some(&item) {
                    shown.set_row_data(i, item);
                }
            }
        } else {
            let items: Vec<OnlineItem> = items.collect();
            self.ui
                .set_online_found(ModelRc::new(VecModel::from(items)));
        }
    }

    pub fn stop_online(&mut self) {
        self.online.wanted = None;
        if let Some((_, p)) = self.online.preview.take() {
            p.playing.store(false, Relaxed);
            self.retired.push(p);
        }
    }

    /// Plays a result in your headphones only, or stops it.
    fn online_play(&mut self, row: usize) {
        let Some(sound) = self.online.found.get(row).cloned() else {
            return;
        };
        let active = self.online.preview.as_ref();
        let playing = active.is_some_and(|p| p.0 == sound.id && p.1.playing.load(Relaxed));
        let stop = playing || self.online.wanted == Some(sound.id);
        self.stop_online();
        if !stop {
            self.online.wanted = Some(sound.id);
            thread::spawn(move || {
                let preview = load_preview(&sound);
                post(Msg::OnlinePreview {
                    id: sound.id,
                    preview,
                });
            });
        }
        self.show_found();
    }

    pub fn online_preview(&mut self, id: u64, preview: Result<Arc<Preview>>) {
        if self.online.wanted != Some(id) {
            return; // something else was picked meanwhile
        }
        self.online.wanted = None;
        match preview {
            Ok(p) => {
                self.engine.preview(p.clone());
                self.online.preview = Some((id, p));
            }
            Err(e) => self.notify(format!("The sound can't be played: {e}")),
        }
        self.show_found();
    }

    fn online_add(&mut self, row: usize) {
        let Some(sound) = self.online.found.get(row).cloned() else {
            return;
        };
        if self.online.adding.contains(&sound.id) {
            return;
        }
        self.online.adding.push(sound.id);
        self.show_found();
        thread::spawn(move || {
            let new = fetch(&sound).and_then(|file| import(&file)).map(|mut new| {
                new.source = Some(Source {
                    url: sound.url.clone(),
                    credit: sound.credit(),
                });
                new
            });
            let name = tidy(&sound.name);
            post(Msg::Imported {
                name,
                new,
                edit: false,
            });
            post(Msg::OnlineAdded(sound.id));
        });
    }

    pub fn online_added(&mut self, id: u64) {
        self.online.adding.retain(|a| *a != id);
        self.show_found();
    }

    fn add_link(&mut self, text: &str) {
        let Some(link) = web::instants_link(text) else {
            return self.online_status(
                "That isn't a sound on MyInstants. Open the sound there and copy its link.",
            );
        };
        self.online_status("Getting the sound from MyInstants…");
        self.online.links += 1;
        thread::spawn(move || {
            let file = cache().join(format!("{:?}.instant", thread::current().id()));
            let (name, new) = match web::instant(&link) {
                Err(e) => ("The link".into(), Err(e)),
                Ok((name, url)) => {
                    let new = web::download(&url, &file).and_then(|()| import(&file));
                    let _ = fs::remove_file(&file);
                    let source = Source {
                        url: link,
                        credit: format!("\"{name}\" from MyInstants."),
                    };
                    let new = new.map(|mut new| {
                        new.source = Some(source);
                        new
                    });
                    (name, new)
                }
            };
            let status = match &new {
                Ok(_) => format!("Added \"{name}\" to your board."),
                Err(e) => format!("{name} was not added: {e}."),
            };
            post(Msg::Imported {
                name,
                new,
                edit: false,
            });
            post(Msg::LinkDone(status));
        });
    }

    pub fn link_done(&mut self, status: &str) {
        self.online.links -= 1;
        self.online_status(status);
    }

    /// Keeps the play buttons right when a sound ends by itself.
    pub fn online_tick(&mut self) {
        if let Some((_, p)) = &self.online.preview
            && !p.playing.load(Relaxed)
        {
            self.stop_online();
            self.show_found();
        }
    }

    fn close_online(&mut self) {
        self.stop_online();
        self.show_found();
        if self.online.adding.is_empty() && self.online.links == 0 {
            let _ = fs::remove_dir_all(cache());
        }
    }
}

pub fn connect(ui: &AppWindow) {
    ui.set_online_key(web::key().is_some());
    ui.on_online_go(|text| {
        with_app(|a| a.online_go(&text));
    });
    ui.on_online_link(|text| {
        with_app(|a| a.add_link(&text));
    });
    ui.on_online_next(|| {
        with_app(App::search_more);
    });
    ui.on_online_play(|row| {
        with_app(|a| a.online_play(row as usize));
    });
    ui.on_online_add(|row| {
        with_app(|a| a.online_add(row as usize));
    });
    ui.on_online_close(|| {
        with_app(App::close_online);
    });
    ui.on_online_save_key(|key| {
        with_app(|a| match web::save_key(&key) {
            Ok(()) => {
                a.ui.set_online_key(true);
                a.online_status("Key saved.");
                if !a.online.words.is_empty() {
                    a.search_more();
                }
                true
            }
            Err(e) => {
                a.online_status(&format!("The key was not saved: {e}."));
                false
            }
        })
        .unwrap_or(false)
    });
    let browse = |url: &str| {
        if let Err(e) = web::open_in_browser(url) {
            with_app(|a| a.notify(e.to_string()));
        }
    };
    ui.on_online_get_key(move || browse(web::GET_A_KEY));
    ui.on_online_browse(move |words| browse(&web::instants_search(&words)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_short_to_read() {
        assert_eq!(length(0.84), "0.8 s");
        assert_eq!(length(75.9), "1:15");
    }

    #[test]
    fn names_lose_only_their_file_ending() {
        assert_eq!(tidy("air_horn.WAV"), "air horn");
        assert_eq!(tidy("Boom Vol.2"), "Boom Vol.2");
    }
}
