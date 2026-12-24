//! The "Edit sound" dialog: trimming, and the volume of each audio track.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread;

use anyhow::Result;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::dsp;
use crate::engine::Preview;
use crate::store::{self, Edit, MAX_SECONDS, PEAKS_PER_SECOND};
use crate::{App, AppWindow, EditView, Msg, TrackItem, post, with_app};

const MIN_SECONDS: f32 = 0.1;
const BARS: usize = 150;

pub struct Editor {
    pub id: u32,
    gain: f32,
    edit: Edit,
    /// Loudness of each track over the whole file, once it has been read.
    peaks: Vec<Vec<f32>>,
    /// The part of the file being shown, while zoomed in.
    zoom: Option<(f32, f32)>,
    preview: Option<Arc<Preview>>,
    /// The part of the file `preview` holds.
    preview_span: (f32, f32),
    loading: bool,
    /// Where to start playing as soon as the preview is ready.
    wanted: Option<f32>,
    /// The loudness has to be worked out again, and whether that is happening now.
    relevel: bool,
    leveling: bool,
}

impl Editor {
    fn new(id: u32, gain: f32, edit: Edit) -> Editor {
        Editor {
            id,
            gain,
            edit,
            peaks: vec![],
            zoom: None,
            preview: None,
            preview_span: (0.0, 0.0),
            loading: false,
            wanted: None,
            relevel: false,
            leveling: false,
        }
    }

    fn length(&self) -> f32 {
        let longest = self.peaks.iter().map(Vec::len).max().unwrap_or(0);
        longest as f32 / PEAKS_PER_SECOND as f32
    }

    /// The chosen part, in seconds.
    fn span(&self) -> (f32, f32) {
        let end = self.edit.end.unwrap_or(self.length());
        let end = end.min(self.length()).min(self.edit.start + MAX_SECONDS);
        (self.edit.start.min(end), end)
    }

    fn view(&self) -> (f32, f32) {
        self.zoom.unwrap_or((0.0, self.length()))
    }

    /// Moves one end of the chosen part. If it would get too long, the other end follows.
    fn trim(&mut self, end: bool, to: f32) {
        let length = self.length();
        if length <= MIN_SECONDS {
            return;
        }
        let (mut a, mut b) = self.span();
        if end {
            b = to.clamp((a + MIN_SECONDS).min(length), length);
            a = a.max(b - MAX_SECONDS);
        } else {
            a = to.clamp(0.0, (b - MIN_SECONDS).max(0.0));
            b = b.min(a + MAX_SECONDS);
        }
        self.edit.start = a;
        // Reaching the end means "to the end", however the length is rounded.
        self.edit.end = (b < length - 0.005).then_some(b);
        if self.zoom.is_some_and(|z| a < z.0 || b > z.1) {
            self.zoom_in();
        }
    }

    fn zoom_in(&mut self) {
        let (a, b) = self.span();
        let margin = ((b - a) * 0.15).max(0.25);
        self.zoom = Some(((a - margin).max(0.0), (b + margin).min(self.length())));
    }

    fn is_alone(&self, track: usize) -> bool {
        let tracks = self.edit.tracks.iter().enumerate();
        tracks.fold(true, |all, (i, t)| all && t.muted == (i != track))
    }

    /// Switches every other track off, or everything back on.
    fn only(&mut self, track: usize) {
        let restore = self.is_alone(track);
        for (i, t) in self.edit.tracks.iter_mut().enumerate() {
            t.muted = !restore && i != track;
        }
    }

    /// Bar heights (0..1) of what you would hear in the visible part.
    fn wave(&self) -> Vec<f32> {
        let volumes = self.edit.volumes();
        let (from, to) = self.view();
        let step = (to - from) * PEAKS_PER_SECOND as f32 / BARS as f32;
        if step <= 0.0 {
            return vec![];
        }
        let first = from * PEAKS_PER_SECOND as f32;
        let bars: Vec<f32> = (0..BARS)
            .map(|i| {
                let a = (first + i as f32 * step) as usize;
                let b = ((first + (i + 1) as f32 * step) as usize).max(a + 1);
                let loudest = |p: &Vec<f32>| {
                    let part = &p[a.min(p.len())..b.min(p.len())];
                    part.iter().fold(0.0f32, |m, x| m.max(*x))
                };
                let tracks = self.peaks.iter().zip(&volumes);
                tracks.map(|(p, v)| loudest(p) * v).sum()
            })
            .collect();
        let top = bars.iter().fold(0.001f32, |m, b| m.max(*b));
        bars.iter().map(|b| b / top).collect()
    }

    /// Hands the current volumes to the preview, if there is one.
    fn volumes_changed(&mut self) {
        if let Some(p) = &self.preview {
            for (live, v) in p.volumes.iter().zip(self.edit.volumes()) {
                live.set(v * self.gain);
            }
            self.relevel = true;
        }
    }
}

fn clock(seconds: f32) -> String {
    let tenths = (seconds * 10.0).round() as u32;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// How much louder the audible tracks have to be to match the other sounds.
fn level(tracks: &[Vec<f32>], volumes: &[f32]) -> f32 {
    let top = volumes.iter().fold(0.0f32, |m, v| m.max(*v));
    if top == 0.0 {
        return 0.0;
    }
    dsp::mix(tracks, volumes).1 / top
}

impl App {
    fn begin_edit(&mut self, id: u32) -> slint::SharedString {
        self.close_editor();
        let Some(sound) = self.config.sounds.iter().find(|s| s.id == id) else {
            return "".into();
        };
        let path = store::sounds_dir().join(&sound.file);
        let tracks = sound.edit.tracks.len();
        let name = sound.name.as_str().into();
        let credit = sound.source.as_ref().map(|s| s.credit.as_str());
        self.ui.set_edit_credit(credit.unwrap_or_default().into());
        self.editor = Some(Editor::new(id, sound.gain, sound.edit.clone()));
        thread::spawn(move || {
            let peaks = store::peaks(&path, tracks);
            post(Msg::Peaks { id, peaks });
        });
        self.ui.set_edit_wave(ModelRc::default());
        self.show_tracks();
        self.show_edit();
        name
    }

    pub fn peaks_ready(&mut self, id: u32, peaks: Result<Vec<Vec<f32>>>) {
        let Some(ed) = self.editor.as_mut().filter(|e| e.id == id) else {
            return;
        };
        match peaks {
            Ok(p) => ed.peaks = p,
            Err(e) => self.notify(format!("The sound can't be shown: {e}")),
        }
        self.show_wave();
        self.show_edit();
    }

    fn show_edit(&self) {
        let Some(ed) = &self.editor else { return };
        let (start, end) = ed.span();
        let view = ed.view();
        self.ui.set_edit(EditView {
            gain: ed.gain,
            ready: ed.length() > 0.0,
            start,
            end,
            view_start: view.0,
            view_end: view.1,
            zoomed: ed.zoom.is_some(),
            start_text: clock(start).into(),
            end_text: clock(end).into(),
            length_text: clock(end - start).into(),
        });
    }

    fn show_wave(&self) {
        let Some(ed) = &self.editor else { return };
        self.ui
            .set_edit_wave(ModelRc::new(VecModel::from(ed.wave())));
    }

    fn show_tracks(&self) {
        let Some(ed) = &self.editor else { return };
        let tracks = ed.edit.tracks.iter().enumerate();
        let items: Vec<TrackItem> = tracks
            .map(|(i, t)| TrackItem {
                name: t.name.as_str().into(),
                volume: t.volume,
                muted: t.muted,
                alone: ed.is_alone(i),
            })
            .collect();
        let shown = self.ui.get_edit_tracks();
        if shown.row_count() == items.len() {
            // Keeps the rows, and with them the keyboard focus.
            for (i, item) in items.into_iter().enumerate() {
                shown.set_row_data(i, item);
            }
        } else {
            self.ui.set_edit_tracks(ModelRc::new(VecModel::from(items)));
        }
    }

    /// Changes something about the tracks, and shows and plays the result.
    fn change_tracks(&mut self, change: impl FnOnce(&mut Editor)) {
        let Some(ed) = &mut self.editor else { return };
        change(ed);
        ed.volumes_changed();
        self.show_tracks();
        self.show_wave();
        self.show_edit();
    }

    fn change_trim(&mut self, change: impl FnOnce(&mut Editor)) {
        let Some(ed) = &mut self.editor else { return };
        let (span, view) = (ed.span(), ed.view());
        change(ed);
        if ed.span() != span {
            self.drop_preview();
        }
        if self.editor.as_ref().is_some_and(|e| e.view() != view) {
            self.show_wave();
        }
        self.show_edit();
    }

    fn drop_preview(&mut self) {
        let Some(ed) = &mut self.editor else { return };
        ed.wanted = None;
        if let Some(p) = ed.preview.take() {
            p.playing.store(false, Relaxed);
            self.retired.push(p);
        }
    }

    pub fn pause_preview(&mut self) {
        if let Some(ed) = &mut self.editor {
            ed.wanted = None;
            if let Some(p) = &ed.preview {
                p.playing.store(false, Relaxed);
            }
        }
    }

    /// Plays the chosen part from a moment in the file, in your headphones only.
    fn play_preview(&mut self, from: f32) {
        let Some(ed) = &mut self.editor else { return };
        if ed.length() <= 0.0 {
            return;
        }
        let span = ed.span();
        if let Some(p) = &ed.preview {
            p.seek(from - span.0);
            self.engine.preview(p.clone());
            return;
        }
        ed.wanted = Some(from);
        if ed.loading {
            return;
        }
        let Some(sound) = self.config.sounds.iter().find(|s| s.id == ed.id) else {
            return;
        };
        ed.loading = true;
        let path = store::sounds_dir().join(&sound.file);
        let (id, edit) = (ed.id, ed.edit.clone());
        thread::spawn(move || {
            let preview = store::decode_tracks(&path, &edit).map(|tracks| {
                let level = level(&tracks, &edit.volumes());
                Arc::new(Preview::new(tracks, level))
            });
            post(Msg::Preview { id, span, preview });
        });
    }

    pub fn preview_ready(&mut self, id: u32, span: (f32, f32), preview: Result<Arc<Preview>>) {
        let Some(ed) = self.editor.as_mut().filter(|e| e.id == id) else {
            return;
        };
        ed.loading = false;
        let wanted = ed.wanted.take();
        match preview {
            Err(e) => return self.notify(format!("The sound can't be played: {e}")),
            // Trimmed again in the meantime, so this is the wrong part.
            Ok(_) if ed.span() != span => {}
            Ok(p) => {
                ed.preview = Some(p);
                ed.preview_span = span;
                ed.volumes_changed();
            }
        }
        if let Some(from) = wanted {
            self.play_preview(from);
        }
    }

    pub fn edit_tick(&mut self) {
        let Some(ed) = &mut self.editor else { return };
        let playing = ed.preview.as_ref().filter(|p| p.playing.load(Relaxed));
        self.ui.set_edit_loading(ed.loading && ed.wanted.is_some());
        self.ui.set_edit_playing(playing.is_some());
        let now = playing.map_or(-1.0, |p| ed.preview_span.0 + p.position());
        self.ui.set_edit_playhead(now);
        if let Some(p) = ed.preview.clone()
            && ed.relevel
            && !ed.leveling
        {
            // Goes through every sample, which would make the slider stutter if done here.
            (ed.relevel, ed.leveling) = (false, true);
            let (id, volumes) = (ed.id, ed.edit.volumes());
            thread::spawn(move || {
                p.level.set(level(&p.tracks, &volumes));
                post(Msg::Leveled(id));
            });
        }
    }

    pub fn leveled(&mut self, id: u32) {
        if let Some(ed) = self.editor.as_mut().filter(|e| e.id == id) {
            ed.leveling = false;
        }
    }

    pub fn close_editor(&mut self) -> Option<Editor> {
        self.drop_preview();
        self.ui.set_edit_playing(false);
        self.ui.set_edit_loading(false);
        self.editor.take()
    }

    fn finish_edit(&mut self, name: &str) {
        let Some(ed) = self.close_editor() else {
            return;
        };
        let Some(sound) = self.config.sounds.iter_mut().find(|s| s.id == ed.id) else {
            return;
        };
        if !name.trim().is_empty() {
            sound.name = name.trim().into();
        }
        sound.gain = ed.gain;
        if sound.edit != ed.edit {
            sound.edit = ed.edit;
            self.reload(ed.id);
        }
        self.save();
        self.rebuild();
    }
}

pub fn connect(ui: &AppWindow) {
    ui.on_begin_edit(|id| with_app(|a| a.begin_edit(id as u32)).unwrap_or_default());
    ui.on_finish_edit(|name| {
        with_app(|a| a.finish_edit(&name));
    });
    ui.on_cancel_edit(|| {
        with_app(App::close_editor);
    });
    ui.on_edit_gain(|gain| {
        with_app(|a| {
            if let Some(ed) = &mut a.editor {
                ed.gain = gain;
                ed.volumes_changed();
            }
        });
    });
    ui.on_edit_volume(|track, volume| {
        with_app(|a| {
            a.change_tracks(|ed| {
                if let Some(t) = ed.edit.tracks.get_mut(track as usize) {
                    t.volume = volume;
                    t.muted = false; // moving the slider of a silent track means you want it
                }
            })
        });
    });
    ui.on_edit_mute(|track| {
        with_app(|a| {
            a.change_tracks(|ed| {
                if let Some(t) = ed.edit.tracks.get_mut(track as usize) {
                    t.muted = !t.muted;
                }
            })
        });
    });
    ui.on_edit_only(|track| {
        with_app(|a| a.change_tracks(|ed| ed.only(track as usize)));
    });
    ui.on_edit_trim(|end, to| {
        with_app(|a| a.change_trim(|ed| ed.trim(end, to)));
    });
    ui.on_edit_zoom(|| {
        with_app(|a| {
            a.change_trim(|ed| match ed.zoom {
                Some(_) => ed.zoom = None,
                None => ed.zoom_in(),
            })
        });
    });
    ui.on_edit_play(|from| {
        with_app(|a| a.play_preview(from));
    });
    ui.on_edit_pause(|| {
        with_app(App::pause_preview);
    });
}

/// Opens the dialog for a sound without a click.
pub fn open(ui: &AppWindow, id: u32) {
    let ui = ui.as_weak();
    // The dialog asks the app for the sound's details, so this has to wait its turn.
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(ui) = ui.upgrade() {
            ui.invoke_open_editor(id as i32);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Track;

    fn editor(seconds: usize, tracks: usize) -> Editor {
        let track = Track {
            name: "t".into(),
            volume: 1.0,
            muted: false,
        };
        let edit = Edit {
            tracks: vec![track; tracks],
            ..Edit::default()
        };
        let mut ed = Editor::new(1, 1.0, edit);
        ed.peaks = vec![vec![0.5; seconds * PEAKS_PER_SECOND]; tracks];
        ed
    }

    #[test]
    fn trimming_stays_inside_the_sound() {
        let mut ed = editor(10, 1);
        assert_eq!(ed.span(), (0.0, 10.0));
        ed.trim(false, 4.0);
        ed.trim(true, 6.0);
        assert_eq!(ed.span(), (4.0, 6.0));
        ed.trim(false, 9.0); // cannot pass the end
        assert!((ed.span().0 - 5.9).abs() < 0.001);
        ed.trim(false, -5.0);
        ed.trim(true, 99.0);
        assert_eq!(ed.edit, editor(10, 1).edit, "back to untrimmed");
    }

    #[test]
    fn a_long_video_can_be_used_from_any_part() {
        let mut ed = editor(3600, 1);
        assert_eq!(ed.span(), (0.0, MAX_SECONDS));
        ed.trim(true, 2400.0);
        assert_eq!(ed.span(), (2400.0 - MAX_SECONDS, 2400.0));
        ed.trim(false, 2390.0);
        assert_eq!(ed.span(), (2390.0, 2400.0));
        ed.trim(false, 100.0);
        assert_eq!(ed.span(), (100.0, 100.0 + MAX_SECONDS));
    }

    #[test]
    fn zoom_follows_the_chosen_part() {
        let mut ed = editor(100, 1);
        ed.trim(false, 40.0);
        ed.trim(true, 50.0);
        ed.zoom_in();
        assert_eq!(ed.view(), (38.5, 51.5));
        ed.trim(true, 60.0);
        assert!(ed.view().1 > 60.0);
        assert_eq!(ed.wave().len(), BARS);
    }

    #[test]
    fn only_isolates_a_track_and_brings_the_rest_back() {
        let mut ed = editor(10, 3);
        ed.edit.tracks[1].volume = 0.5;
        ed.only(1);
        assert_eq!(ed.edit.volumes(), [0.0, 0.5, 0.0]);
        assert!(ed.is_alone(1) && !ed.is_alone(0));
        ed.only(1);
        assert_eq!(ed.edit.volumes(), [1.0, 0.5, 1.0]);
    }

    #[test]
    fn the_wave_shows_only_what_is_heard() {
        let mut ed = editor(10, 2);
        ed.peaks[1][..500].fill(0.0); // the second track is silent at first
        ed.only(1);
        let wave = ed.wave();
        assert!(wave[10] == 0.0 && wave[140] == 1.0);
        ed.edit.tracks[1].muted = true;
        assert!(ed.wave().iter().all(|b| *b == 0.0));
    }

    #[test]
    fn times_are_readable() {
        assert_eq!(clock(3.24), "0:03.2");
        assert_eq!(clock(59.96), "1:00.0");
        assert_eq!(clock(2400.0), "40:00.0");
    }
}
