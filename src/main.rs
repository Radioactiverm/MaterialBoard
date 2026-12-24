mod dsp;
mod editor;
mod engine;
mod hotkeys;
mod online;
mod prefs;
mod store;
mod system;
mod theme;
mod tray;
mod web;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use anyhow::{Context, Result, bail};
use ksni::TrayMethods;
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use tokio::sync::mpsc::UnboundedSender;

use editor::Editor;
use engine::{Clip, Engine, Preview, Shared};
use hotkeys::HotkeyCmd;
use online::Online;
use store::{Again, Config, Edit, Sound, Source};

slint::include_modules!();

const WAVE_BARS: usize = 36;
const MEASURE: Duration = Duration::from_secs(5);

/// Everything that can happen from outside the window: tray, hotkeys, command line,
/// and work finishing on other threads.
pub enum Msg {
    Show,
    Quit,
    StopAll,
    ToggleMute,
    Trigger(u32),
    PlayNamed(String),
    Import(Vec<PathBuf>),
    Imported {
        name: String,
        new: Result<NewSound>,
        /// Open the editor right away if there are tracks to choose from.
        edit: bool,
    },
    Loaded {
        id: u32,
        edit: Edit,
        clip: Result<Decoded>,
    },
    Peaks {
        id: u32,
        peaks: Result<Vec<Vec<f32>>>,
    },
    Preview {
        id: u32,
        span: (f32, f32),
        preview: Result<Arc<Preview>>,
    },
    Leveled(u32),
    Found {
        round: u32,
        result: Result<web::Page, web::SearchError>,
    },
    OnlinePreview {
        id: u64,
        preview: Result<Arc<Preview>>,
    },
    OnlineAdded(u64),
    LinkDone(String),
    Hotkeys(HashMap<String, String>),
    HotkeysFailed(String),
    Notice(String),
    Desktop(theme::Desktop),
}

pub struct Decoded {
    clip: Clip,
    /// Evens out loudness between clips.
    level: f32,
    wave: Vec<f32>,
}

/// Mixes the chosen part of a file down to one clip.
fn decode(path: &Path, edit: &Edit) -> Result<Decoded> {
    let tracks = store::decode_tracks(path, edit)?;
    let (samples, level) = dsp::mix(&tracks, &edit.volumes());
    Ok(Decoded {
        level,
        wave: store::waveform(&samples, WAVE_BARS),
        clip: Arc::new(samples),
    })
}

/// A file on its way into the library: its sound is in our folder, under a passing name.
pub struct NewSound {
    file: PathBuf,
    edit: Edit,
    decoded: Decoded,
    seconds: f32,
    source: Option<Source>,
}

/// Takes the audio out of any audio or video file. The original is only read.
fn import(path: &Path) -> Result<NewSound> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let dir = store::sounds_dir();
    fs::create_dir_all(&dir)?;
    let file = dir.join(format!("new-{}.part", COUNT.fetch_add(1, Relaxed)));
    let (edit, seconds) = store::probe(path)?;
    store::extract(path, &file)?;
    let decoded = decode(&file, &edit).inspect_err(|_| {
        let _ = fs::remove_file(&file);
    })?;
    Ok(NewSound {
        file,
        edit,
        decoded,
        seconds,
        source: None,
    })
}

fn seconds(clip: &Clip) -> f32 {
    clip.len() as f32 / 2.0 / dsp::RATE as f32
}

struct App {
    ui: AppWindow,
    engine: Engine,
    config: Config,
    clips: HashMap<u32, Result<Decoded>>,
    playing: HashMap<u32, Instant>,
    triggers: HashMap<String, String>,
    /// Sounds the desktop currently has hotkeys registered for.
    bound: Option<Vec<u32>>,
    mics: Vec<(String, String)>,
    model: Rc<VecModel<SoundItem>>,
    /// Removed clips, freed here once the audio thread has let go of them.
    retired: Vec<Arc<dyn std::any::Any + Send + Sync>>,
    editor: Option<Editor>,
    online: Online,
    hotkeys: UnboundedSender<HotkeyCmd>,
    runtime: tokio::runtime::Handle,
    theme_stamp: [Option<std::time::SystemTime>; 2],
    notice_until: Option<Instant>,
    desktop: theme::Desktop,
    problems: Vec<system::Problem>,
    /// While finding the right boost: when it started, and the loudness so far.
    measuring: Option<(Instant, Vec<f32>)>,
    dirty: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` with the app state. Only valid on the interface thread.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with_borrow_mut(|a| a.as_mut().map(f))
}

/// Hands a message to the interface thread from anywhere.
pub fn post(msg: Msg) {
    let _ = slint::invoke_from_event_loop(move || {
        with_app(|app| app.handle(msg));
    });
}

impl App {
    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Show => {
                self.refresh_mics();
                if let Err(e) = self.ui.show() {
                    eprintln!("cannot open the window: {e}");
                }
            }
            Msg::Quit => {
                self.save();
                let _ = slint::quit_event_loop();
            }
            Msg::StopAll => {
                self.engine.stop_all();
                self.pause_preview();
                self.stop_online();
                self.show_found();
                self.playing.clear();
                self.refresh_playing();
            }
            Msg::ToggleMute => {
                let muted = !self.engine.shared.muted.load(Relaxed);
                self.engine.shared.muted.store(muted, Relaxed);
                self.ui.set_muted(muted);
            }
            Msg::Trigger(id) => self.play(id),
            Msg::PlayNamed(name) => {
                let wanted = name.to_lowercase();
                let sounds = &self.config.sounds;
                let hit = sounds
                    .iter()
                    .find(|s| s.name.to_lowercase() == wanted)
                    .or_else(|| {
                        sounds
                            .iter()
                            .find(|s| s.name.to_lowercase().contains(&wanted))
                    });
                match hit.map(|s| s.id) {
                    Some(id) => self.play(id),
                    None => self.notify(format!("No sound is called \"{name}\".")),
                }
            }
            Msg::Import(paths) => {
                let edit = paths.len() == 1;
                thread::spawn(move || {
                    for path in paths {
                        let stem = path.file_stem().unwrap_or_default();
                        let name = stem.to_string_lossy().replace('_', " ");
                        post(Msg::Notice(format!("Adding \"{name}\"…")));
                        let new = import(&path);
                        post(Msg::Imported { name, new, edit });
                    }
                });
            }
            Msg::Imported { name, new, edit } => self.imported(name, new, edit),
            Msg::Loaded { id, edit, clip } => {
                // Skip it if the sound was edited again while this was being prepared.
                let sounds = &self.config.sounds;
                if sounds.iter().any(|s| s.id == id && s.edit == edit) {
                    self.clips.insert(id, clip);
                    self.rebuild();
                }
            }
            Msg::Peaks { id, peaks } => self.peaks_ready(id, peaks),
            Msg::Preview { id, span, preview } => self.preview_ready(id, span, preview),
            Msg::Leveled(id) => self.leveled(id),
            Msg::Found { round, result } => self.found(round, result),
            Msg::OnlinePreview { id, preview } => self.online_preview(id, preview),
            Msg::OnlineAdded(id) => self.online_added(id),
            Msg::LinkDone(status) => self.link_done(&status),
            Msg::Hotkeys(map) => {
                self.triggers.extend(map);
                self.ui.set_hotkeys_on(true);
                if !self.config.hotkeys {
                    self.config.hotkeys = true;
                    self.save();
                }
                self.rebuild();
            }
            Msg::HotkeysFailed(why) => {
                self.bound = None;
                self.notify(format!("Hotkeys were not set: {why}"));
            }
            Msg::Notice(text) => self.notify(text),
            Msg::Desktop(desktop) => {
                self.desktop = desktop;
                self.apply_theme();
            }
        }
    }

    fn play(&mut self, id: u32) {
        let Some(sound) = self.config.sounds.iter().find(|s| s.id == id) else {
            return;
        };
        let Some(Ok(d)) = self.clips.get(&id) else {
            return;
        };
        let (clip, gain) = (d.clip.clone(), sound.gain * d.level);
        self.refresh_playing(); // forgets sounds that ended while the window was closed
        if self.config.again == Again::Stop && self.playing.remove(&id).is_some() {
            self.engine.stop(id);
            return self.refresh_playing();
        }
        if self.config.one_at_a_time {
            self.engine.stop_all();
            self.playing.clear();
        }
        let overlap = self.config.again == Again::Overlap;
        self.engine.play(id, clip, gain, overlap);
        self.playing.insert(id, Instant::now());
        self.refresh_playing();
    }

    fn imported(&mut self, name: String, new: Result<NewSound>, edit: bool) {
        let id = self.config.next_id;
        let file = format!("{id}.mka");
        let added = new.and_then(|new| {
            fs::rename(&new.file, store::sounds_dir().join(&file))?;
            Ok(new)
        });
        let new = match added {
            Ok(new) => new,
            Err(e) => return self.notify(format!("\"{name}\" was not added: {e}")),
        };
        let tracks = new.edit.tracks.len();
        self.config.next_id += 1;
        self.config.sounds.push(Sound {
            id,
            name: name.clone(),
            file,
            gain: 1.0,
            edit: new.edit,
            source: new.source,
        });
        self.clips.insert(id, Ok(new.decoded));
        self.save();
        self.rebuild();
        if edit && tracks > 1 && self.editor.is_none() && self.ui.window().is_visible() {
            self.ui.set_notice("".into()); // it would cover the dialog's buttons
            editor::open(&self.ui, id);
        } else if new.seconds > store::MAX_SECONDS + 1.0 {
            self.notify(format!(
                "\"{name}\" is long, so its first 5 minutes play. Edit it to pick another part."
            ));
        } else {
            self.notify(format!("Added \"{name}\"."));
        }
    }

    /// Stops a sound and lets go of its clip.
    fn unload(&mut self, id: u32) {
        self.engine.stop(id);
        self.playing.remove(&id);
        if let Some(Ok(d)) = self.clips.remove(&id) {
            self.retired.push(d.clip);
        }
    }

    /// Prepares a sound again after its edit changed.
    fn reload(&mut self, id: u32) {
        self.unload(id);
        if let Some(sound) = self.config.sounds.iter().find(|s| s.id == id) {
            let path = store::sounds_dir().join(&sound.file);
            let edit = sound.edit.clone();
            thread::spawn(move || {
                let clip = decode(&path, &edit);
                post(Msg::Loaded { id, edit, clip });
            });
        }
    }

    fn remove(&mut self, id: u32) {
        self.close_editor();
        self.unload(id);
        if let Some(i) = self.config.sounds.iter().position(|s| s.id == id) {
            let sound = self.config.sounds.remove(i);
            // This is our own copy; the file you imported from is never touched.
            let _ = fs::remove_file(store::sounds_dir().join(sound.file));
        }
        self.save();
        self.rebuild();
    }

    fn save(&mut self) {
        self.dirty = false;
        if let Err(e) = self.config.save() {
            self.notify(format!("Settings were not saved: {e}"));
        }
    }

    fn notify(&mut self, text: String) {
        eprintln!("{text}");
        self.ui.set_notice(text.into());
        self.notice_until = Some(Instant::now() + Duration::from_secs(6));
    }

    /// Rebuilds the tiles. `refresh_playing` handles the frequent, small updates.
    fn rebuild(&mut self) {
        let query = self.ui.get_query().to_lowercase();
        let mut sounds: Vec<&Sound> = self.config.sounds.iter().collect();
        if self.config.sort_by_name {
            sounds.sort_by_key(|s| s.name.to_lowercase());
        }
        let items: Vec<SoundItem> = sounds
            .into_iter()
            .filter(|s| s.name.to_lowercase().contains(query.trim()))
            .map(|s| {
                let clip = self.clips.get(&s.id);
                let detail = match clip {
                    Some(Ok(d)) if seconds(&d.clip) >= 60.0 => {
                        let t = seconds(&d.clip) as u32;
                        format!("{}:{:02}", t / 60, t % 60)
                    }
                    Some(Ok(d)) => format!("{:.1} s", seconds(&d.clip)),
                    Some(Err(_)) => "File can't be read".into(),
                    None => "Loading…".into(),
                };
                let wave = match clip {
                    Some(Ok(d)) => d.wave.clone(),
                    _ => vec![],
                };
                let hotkey = self.triggers.get(&format!("sound-{}", s.id)).cloned();
                SoundItem {
                    id: s.id as i32,
                    name: s.name.as_str().into(),
                    detail: detail.into(),
                    hotkey: hotkey.unwrap_or_default().into(),
                    wave: ModelRc::new(VecModel::from(wave)),
                    ready: matches!(clip, Some(Ok(_))),
                    playing: false,
                    progress: 0.0,
                }
            })
            .collect();
        self.model.set_vec(items);
        self.ui.set_total(self.config.sounds.len() as i32);
        self.refresh_playing();
    }

    fn refresh_playing(&mut self) {
        let clips = &self.clips;
        let progress = |id: u32, since: &Instant| match clips.get(&id) {
            Some(Ok(d)) => since.elapsed().as_secs_f32() / seconds(&d.clip),
            _ => 1.0,
        };
        self.playing.retain(|id, since| progress(*id, since) < 1.0);
        for row in 0..self.model.row_count() {
            let Some(mut item) = self.model.row_data(row) else {
                continue;
            };
            let now = self
                .playing
                .get(&(item.id as u32))
                .map(|t| progress(item.id as u32, t));
            if now.is_some() || item.playing {
                item.playing = now.is_some();
                item.progress = now.unwrap_or(0.0);
                self.model.set_row_data(row, item);
            }
        }
    }

    fn refresh_mics(&mut self) {
        self.mics = system::microphones();
        let current = self
            .config
            .mic
            .clone()
            .or_else(|| system::default_microphone(&self.mics));
        let labels: Vec<slint::SharedString> =
            self.mics.iter().map(|m| m.1.as_str().into()).collect();
        self.ui.set_mics(ModelRc::new(VecModel::from(labels)));
        let index = self
            .mics
            .iter()
            .position(|m| Some(&m.0) == current.as_ref());
        self.ui.set_mic_index(index.map_or(-1, |i| i as i32));
        let ours = system::system_microphone().as_deref() == Some(engine::NODE_NAME);
        self.ui.set_default_mic(ours);
    }

    /// Makes the virtual mic the system default, or gives that back to the real one.
    fn toggle_default_mic(&mut self) {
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
            engine::NODE_NAME
        };
        if let Err(e) = system::set_system_microphone(target) {
            self.notify(format!("The default mic was not changed: {e}"));
        }
        // From here on "the system default" no longer says which mic is the real one.
        self.config.mic = Some(real);
        self.save();
        self.refresh_mics();
    }

    fn show_eq(&self) {
        let eq = self.config.eq;
        self.ui.set_eq(ModelRc::new(VecModel::from(eq.to_vec())));
        let preset = dsp::EQ_PRESETS.iter().position(|p| p.1 == eq);
        self.ui.set_eq_preset(preset.map_or(-1, |i| i as i32));
    }

    fn set_eq(&mut self, eq: [f32; 5]) {
        self.config.eq = eq;
        for (live, db) in self.engine.shared.eq.iter().zip(eq) {
            live.set(db);
        }
        self.show_eq();
        self.dirty = true;
    }

    /// Opens the real mic while something on screen needs to hear it.
    fn listen(&self) {
        let welcoming = self.ui.get_welcoming() && self.ui.window().is_visible();
        let wanted = welcoming || self.measuring.is_some();
        if wanted != self.engine.shared.measuring.load(Relaxed) {
            self.engine.set_measuring(wanted);
        }
    }

    fn measure(&mut self) {
        let Some((since, readings)) = &mut self.measuring else {
            return;
        };
        let left = MEASURE.saturating_sub(since.elapsed());
        // The first moments are the mic opening, not your voice.
        if since.elapsed() > Duration::from_millis(400) {
            readings.push(self.engine.shared.mic_level.get());
        }
        self.ui.set_measuring(left.as_secs_f32().ceil() as i32);
        if !left.is_zero() {
            return;
        }
        let boost = dsp::boost_for(readings);
        self.measuring = None;
        match boost {
            Some(db) => {
                self.config.boost = db;
                self.engine.shared.boost.set(db);
                self.ui.set_boost(db);
                self.save();
                self.notify(format!("Boost set to +{db} dB."));
            }
            None => self.notify("I couldn't hear a voice. Check the mic and try again.".into()),
        }
    }

    fn bind_hotkeys(&mut self) {
        let sounds: Vec<_> = self
            .config
            .sounds
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect();
        self.bound = Some(sounds.iter().map(|s| s.0).collect());
        let _ = self.hotkeys.send(HotkeyCmd::Bind(sounds));
    }

    fn hotkeys_clicked(&mut self) {
        let ids: Vec<u32> = self.config.sounds.iter().map(|s| s.id).collect();
        if self.bound.as_ref() == Some(&ids) {
            let _ = self.hotkeys.send(HotkeyCmd::Configure);
        } else {
            self.bind_hotkeys();
        }
    }

    /// Runs about 25 times a second; does next to nothing while the window is closed.
    fn tick(&mut self) {
        if self.dirty {
            self.save();
        }
        self.retired.retain(|c| Arc::strong_count(c) > 1);
        if self.notice_until.is_some_and(|t| Instant::now() > t) {
            self.notice_until = None;
            self.ui.set_notice("".into());
        }
        self.measure();
        self.listen();
        let s = &self.engine.shared;
        self.ui.set_in_use(s.in_use.load(Relaxed));
        self.ui.set_failed(s.failed.load(Relaxed));
        self.ui.set_level(s.voice_peak.get());
        if !self.ui.window().is_visible() {
            return;
        }
        self.refresh_playing();
        self.edit_tick();
        self.online_tick();
    }

    fn apply_theme(&self) {
        let (mode, colour) = (self.config.mode, self.config.colour.as_deref());
        theme::apply(&self.ui, mode, colour, self.desktop);
    }

    /// Every few seconds: notices what changed around the app.
    fn look_around(&mut self) {
        let stamp = theme::stamp();
        if stamp != self.theme_stamp {
            self.theme_stamp = stamp;
            self.apply_theme();
        }
        if self.engine.stopped() {
            // PipeWire was restarted, for example by an update.
            let shared = self.engine.shared.clone();
            self.engine = Engine::start(shared, self.config.mic.clone());
            self.playing.clear();
        }
        self.check_system();
    }
}

async fn pick_files() -> Result<Vec<PathBuf>> {
    use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
    let picked = SelectedFiles::open_file()
        .title("Add sounds from audio or video")
        .accept_label("Add")
        .multiple(true)
        .filter(
            FileFilter::new("Audio and video")
                .mimetype("audio/*")
                .mimetype("video/*"),
        )
        .send()
        .await?
        .response();
    match picked {
        Ok(files) => Ok(files
            .uris()
            .iter()
            .filter_map(|u| file_path(u.as_str()))
            .collect()),
        Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

fn file_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let raw = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = (raw[i] == b'%')
            .then(|| raw.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(raw[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    Some(std::ffi::OsString::from_vec(out).into())
}

fn connect_callbacks(ui: &AppWindow) {
    ui.on_play(|id| post(Msg::Trigger(id as u32)));
    ui.on_stop_all(|| post(Msg::StopAll));
    ui.on_toggle_mute(|| post(Msg::ToggleMute));
    ui.on_stop(|id| {
        with_app(|a| {
            a.engine.stop(id as u32);
            a.playing.remove(&(id as u32));
            a.refresh_playing();
        });
    });
    ui.on_add(|| {
        with_app(|a| {
            a.runtime.spawn(async {
                match pick_files().await {
                    Ok(files) if files.is_empty() => {}
                    Ok(files) => post(Msg::Import(files)),
                    Err(e) => post(Msg::Notice(match e {
                        e if system::no_portal(&e) => "Your desktop has no file picker for apps. \
                            Install xdg-desktop-portal, or run: materialboard add FILE"
                            .into(),
                        e => format!("The file picker did not open: {e}"),
                    })),
                }
            });
        });
    });
    ui.on_hotkeys(|| {
        with_app(App::hotkeys_clicked);
    });
    ui.on_search_changed(|| {
        with_app(App::rebuild);
    });
    ui.on_pick_mic(|i| {
        with_app(|a| {
            let Some((node, _)) = a.mics.get(i as usize) else {
                return;
            };
            a.config.mic = Some(node.clone());
            a.engine.set_mic(a.config.mic.clone());
            a.ui.set_mic_index(i);
            a.save();
        });
    });
    ui.on_pick_effect(|i| {
        with_app(|a| {
            a.config.effect = i as u32;
            a.engine.shared.effect.store(i as u32, Relaxed);
            a.ui.set_effect(i);
            a.save();
        });
    });
    ui.on_set_eq(|band, db| {
        with_app(|a| {
            let mut eq = a.config.eq;
            if let Some(b) = eq.get_mut(band as usize) {
                *b = db;
            }
            a.set_eq(eq);
        });
    });
    ui.on_pick_eq_preset(|i| {
        with_app(|a| {
            if let Some((_, eq)) = dsp::EQ_PRESETS.get(i as usize) {
                a.set_eq(*eq);
            }
        });
    });
    ui.on_find_boost(|| {
        with_app(|a| {
            if a.measuring.is_none() {
                a.measuring = Some((Instant::now(), vec![]));
            }
        });
    });
    ui.on_toggle_default_mic(|| {
        with_app(App::toggle_default_mic);
    });
    ui.on_toggle_hear_self(|| {
        with_app(|a| {
            let on = !a.engine.shared.hear_self.load(Relaxed);
            a.engine.set_hear_self(on);
            a.ui.set_hear_self(on);
        });
    });
    ui.on_set_gain(|which, value| {
        with_app(|a| {
            let (saved, live) = match which {
                0 => (&mut a.config.voice_gain, &a.engine.shared.voice_gain),
                1 => (&mut a.config.others_gain, &a.engine.shared.others_gain),
                2 => (&mut a.config.monitor_gain, &a.engine.shared.monitor_gain),
                _ => (&mut a.config.boost, &a.engine.shared.boost),
            };
            *saved = value;
            live.set(value);
            a.dirty = true; // written by the next tick, not on every pixel of a drag
        });
    });
    editor::connect(ui);
    online::connect(ui);
    prefs::connect(ui);
    ui.on_remove(|id| {
        with_app(|a| a.remove(id as u32));
    });
    ui.window().on_close_requested(|| {
        if with_app(|a| a.config.keep_running) == Some(false) {
            post(Msg::Quit);
        }
        slint::CloseRequestResponse::HideWindow
    });
}

fn socket_path() -> PathBuf {
    let dir = env::var_os("XDG_RUNTIME_DIR").map_or_else(env::temp_dir, PathBuf::from);
    dir.join("materialboard.sock")
}

fn parse_command(line: &str) -> Option<Msg> {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    match (verb, rest) {
        ("show", _) => Some(Msg::Show),
        ("stop", _) => Some(Msg::StopAll),
        ("mute", _) => Some(Msg::ToggleMute),
        ("quit", _) => Some(Msg::Quit),
        ("play", name) if !name.is_empty() => Some(Msg::PlayNamed(name.into())),
        ("add", path) if !path.is_empty() => Some(Msg::Import(vec![path.into()])),
        _ => None,
    }
}

/// Listens for `materialboard play airhorn` and friends from later launches.
fn serve(listener: UnixListener) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut files = vec![];
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                match parse_command(&line) {
                    // Files added together stay together, so they keep their order.
                    Some(Msg::Import(paths)) => files.extend(paths),
                    Some(msg) => post(msg),
                    None => {}
                }
            }
            if !files.is_empty() {
                post(Msg::Import(files));
            }
        }
    });
}

const HELP: &str = "\
MaterialBoard, built in Rust: a soundboard and voice changer with its own virtual microphone

usage: materialboard [COMMAND]

  (nothing)     open the window, starting the app if needed
  --hidden      start in the background
  play NAME     play a sound; part of its name is enough
  add FILE...   add audio or video files
  list          print the names of all sounds
  stop          stop all sounds
  mute          mute or unmute your voice
  show          open the window
  quit          quit, which removes the virtual microphone
  --version     print the version";

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help" | "-h" | "help") => {
            println!("{HELP}");
            return Ok(());
        }
        Some("--version" | "-V") => {
            println!("materialboard {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("list") => {
            for sound in Config::load().sounds {
                println!("{}", sound.name);
            }
            return Ok(());
        }
        _ => {}
    }
    let hidden = args.first().is_some_and(|a| a == "--hidden");
    let request: Vec<String> = match args.first().map(String::as_str) {
        None | Some("--hidden") => vec!["show".into()],
        Some("add") => args[1..]
            .iter()
            .map(|f| {
                fs::canonicalize(f)
                    .map(|p| format!("add {}", p.display()))
                    .context(f.clone())
            })
            .collect::<Result<_>>()?,
        _ => vec![args.join(" ")],
    };
    if request.is_empty() || request.iter().any(|r| parse_command(r).is_none()) {
        bail!("\"{}\" is not a command\n\n{HELP}", args.join(" "));
    }

    // One instance only: a second launch talks to the first.
    let socket = socket_path();
    if let Ok(mut running) = UnixStream::connect(&socket) {
        if !hidden {
            writeln!(running, "{}", request.join("\n"))?;
        }
        return Ok(());
    }
    if !args.is_empty() && !hidden {
        bail!("MaterialBoard is not running. Start it first.");
    }
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).context("cannot create the control socket")?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let mut config = Config::load();
    config.voice_gain = config.voice_gain.min(1.0); // louder than this is the boost's job
    let _ = slint::set_xdg_app_id(system::APP_ID);
    let ui = AppWindow::new()?;
    let mic = config
        .mic
        .clone()
        .or_else(|| system::default_microphone(&system::microphones()));
    if !hidden && config.mic.is_none() {
        // Opened by hand, so the desktop has settled. At login a mic may not be listed yet.
        config.mic = mic.clone();
        config.save()?;
    }
    let shared = Shared::new();
    shared.boost.set(config.boost);
    for (live, db) in shared.eq.iter().zip(config.eq) {
        live.set(db);
    }
    shared.voice_gain.set(config.voice_gain);
    shared.others_gain.set(config.others_gain);
    shared.monitor_gain.set(config.monitor_gain);
    shared.duck.set(config.duck);
    shared.effect.store(config.effect, Relaxed);
    let engine = Engine::start(Arc::new(shared), mic);

    let model = Rc::new(VecModel::default());
    ui.set_sounds(model.clone().into());
    let names: Vec<slint::SharedString> = dsp::Effect::ALL.iter().map(|e| e.1.into()).collect();
    ui.set_effects(ModelRc::new(VecModel::from(names)));
    ui.set_effect(config.effect as i32);
    let names = |n: &[&str]| -> ModelRc<slint::SharedString> {
        ModelRc::new(VecModel::from_iter(n.iter().map(|n| (*n).into())))
    };
    ui.set_eq_bands(names(&dsp::EQ_BANDS.map(|b| b.0)));
    ui.set_eq_presets(names(&dsp::EQ_PRESETS.map(|p| p.0)));
    ui.set_eq_range(dsp::EQ_RANGE);
    ui.set_boost_max(dsp::MAX_BOOST);
    ui.set_boost(config.boost);
    ui.set_voice_gain(config.voice_gain);
    ui.set_others_gain(config.others_gain);
    ui.set_monitor_gain(config.monitor_gain);
    ui.set_welcoming(!config.welcomed);
    connect_callbacks(&ui);

    let (hotkeys, hotkey_rx) = tokio::sync::mpsc::unbounded_channel();
    runtime.spawn(async {
        // First of all, or the desktop cannot tell which app is asking.
        if let Ok(id) = system::APP_ID.parse()
            && let Err(e) = ashpd::register_host_app(id).await
        {
            eprintln!("could not register with the desktop portal: {e}");
        }
        tokio::join!(theme::watch(), hotkeys::run(hotkey_rx));
    });
    let _tray = match runtime.block_on(
        // At login we can be up before the panel is; the icon then appears once it is ready.
        tray::Tray.assume_sni_available(true).spawn(),
    ) {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("no tray icon: {e}");
            None
        }
    };

    let to_load: Vec<_> = config
        .sounds
        .iter()
        .map(|s| (s.id, store::sounds_dir().join(&s.file), s.edit.clone()))
        .collect();
    let mut app = App {
        ui: ui.clone_strong(),
        engine,
        config,
        clips: HashMap::new(),
        playing: HashMap::new(),
        triggers: HashMap::new(),
        bound: None,
        mics: vec![],
        model,
        retired: vec![],
        editor: None,
        online: Online::default(),
        hotkeys,
        runtime: runtime.handle().clone(),
        theme_stamp: theme::stamp(),
        notice_until: None,
        desktop: theme::Desktop::default(),
        problems: vec![],
        measuring: None,
        dirty: false,
    };
    app.refresh_mics();
    app.check_system();
    app.apply_theme();
    app.show_prefs();
    app.show_eq();
    app.rebuild();
    if app.config.hotkeys {
        app.bind_hotkeys();
    }
    APP.set(Some(app));
    serve(listener);
    thread::spawn(move || {
        for (id, path, edit) in to_load {
            let clip = decode(&path, &edit);
            post(Msg::Loaded { id, edit, clip });
        }
    });

    let tick = Timer::default();
    tick.start(TimerMode::Repeated, Duration::from_millis(40), || {
        with_app(App::tick);
    });
    let slow_tick = Timer::default();
    slow_tick.start(TimerMode::Repeated, Duration::from_secs(3), || {
        with_app(App::look_around);
    });

    if !hidden {
        ui.show()?;
    }
    slint::run_event_loop_until_quit()?;
    let _ = fs::remove_file(socket);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_decode_to_paths() {
        assert_eq!(
            file_path("file:///a/b%20c%C5%99.mp3"),
            Some("/a/b cř.mp3".into())
        );
        assert_eq!(file_path("file:///100%"), Some("/100%".into()));
        assert_eq!(file_path("https://x"), None);
    }

    #[test]
    fn commands_parse() {
        assert!(
            matches!(parse_command("play air horn"), Some(Msg::PlayNamed(n)) if n == "air horn")
        );
        assert!(matches!(parse_command("stop"), Some(Msg::StopAll)));
        assert!(parse_command("play").is_none());
        assert!(parse_command("nonsense").is_none());
    }
}
