//! The audio engine: your real mic comes in, the virtual mic and your headphones go out.
//! What connects these three to the system lives in `os::audio`.
//!
//! Everything in `Parts` runs on real-time threads: no locks, no allocation, no I/O.
//! They talk to the rest of the app only through atomics and lock-free ring buffers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::dsp::{self, Effect, MicTone, RATE, VoiceFx};
use crate::os;
use crate::store::MAX_TRACKS;

const MAX_VOICES: usize = 32;
/// Voice audio waiting in a ring beyond this is dropped, so latency cannot creep up.
const MAX_BACKLOG: usize = RATE / 25; // 40 ms
/// If an output slept longer than this, whatever was playing on it is over.
const STALE: Duration = Duration::from_millis(400);

/// An `f32` that can be shared with the audio thread.
pub struct AtomicF32(AtomicU32);
impl AtomicF32 {
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
}

pub struct Shared {
    /// Equaliser bands and boost for the microphone, in dB.
    pub eq: [AtomicF32; 5],
    pub boost: AtomicF32,
    pub voice_gain: AtomicF32,
    pub others_gain: AtomicF32,
    pub monitor_gain: AtomicF32,
    pub muted: AtomicBool,
    pub hear_self: AtomicBool,
    pub effect: AtomicU32,
    pub voice_peak: AtomicF32,
    /// Loudness before the boost, for working out how much boost is needed.
    pub mic_level: AtomicF32,
    pub measuring: AtomicBool,
    /// True while at least one app is recording from the virtual mic.
    pub in_use: AtomicBool,
    /// Windows only: act as if an app were always recording.
    pub always_on: AtomicBool,
    pub failed: AtomicBool,
    /// How much quieter your voice gets while a sound plays, 0.0 to 1.0.
    pub duck: AtomicF32,
}

impl Shared {
    pub fn new() -> Shared {
        Shared {
            eq: std::array::from_fn(|_| AtomicF32::new(0.0)),
            boost: AtomicF32::new(0.0),
            voice_gain: AtomicF32::new(1.0),
            others_gain: AtomicF32::new(0.8),
            monitor_gain: AtomicF32::new(0.5),
            muted: AtomicBool::new(false),
            hear_self: AtomicBool::new(false),
            effect: AtomicU32::new(0),
            voice_peak: AtomicF32::new(0.0),
            mic_level: AtomicF32::new(0.0),
            measuring: AtomicBool::new(false),
            in_use: AtomicBool::new(false),
            always_on: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            duck: AtomicF32::new(0.0),
        }
    }
    /// The real mic is only open while something needs it.
    pub fn needs_mic(&self) -> bool {
        self.in_use.load(Relaxed) || self.hear_self.load(Relaxed) || self.measuring.load(Relaxed)
    }
}

/// Decoded clip: interleaved stereo at 48 kHz.
pub type Clip = Arc<Vec<f32>>;

/// A sound being edited: its tracks play side by side, so volumes can change live.
/// Only you hear it; it never goes to the virtual mic.
pub struct Preview {
    pub tracks: Vec<Vec<f32>>,
    pub volumes: Vec<AtomicF32>,
    pub level: AtomicF32,
    pub playing: AtomicBool,
    /// In frames.
    pos: AtomicUsize,
}

impl Preview {
    pub fn new(tracks: Vec<Vec<f32>>, level: f32) -> Preview {
        Preview {
            volumes: tracks.iter().map(|_| AtomicF32::new(0.0)).collect(),
            tracks,
            level: AtomicF32::new(level),
            playing: AtomicBool::new(false),
            pos: AtomicUsize::new(0),
        }
    }
    pub fn seek(&self, seconds: f32) {
        let frame = (seconds.max(0.0) * RATE as f32) as usize;
        self.pos.store(frame, Relaxed);
    }
    pub fn position(&self) -> f32 {
        self.pos.load(Relaxed) as f32 / RATE as f32
    }
    fn frames(&self) -> usize {
        self.tracks.iter().map(|t| t.len() / 2).max().unwrap_or(0)
    }
}

#[derive(Clone)]
enum Cmd {
    Preview(Arc<Preview>),
    Play {
        id: u32,
        clip: Clip,
        gain: f32,
        /// Leave the same sound running if it already plays.
        overlap: bool,
        at: Instant,
    },
    Stop(u32),
    StopAll,
}

/// What the system side needs to know about.
pub enum Control {
    Mic(Option<String>),
    MicNeedChanged,
    /// There is something to play, in case an output fell asleep.
    Sound,
}

pub struct Engine {
    pub shared: Arc<Shared>,
    to_mic: Producer<Cmd>,
    to_monitor: Producer<Cmd>,
    audio: os::audio::Audio,
}

impl Engine {
    /// Runs until the sound system goes away; `shared` then says so, and a new one can be started.
    pub fn start(shared: Arc<Shared>, mic: Option<String>) -> Engine {
        let (to_mic, mic_cmds) = RingBuffer::new(64);
        let (to_monitor, monitor_cmds) = RingBuffer::new(64);
        let (voice_tx, voice_rx) = RingBuffer::new(RATE / 2);
        let (self_tx, self_rx) = RingBuffer::new(RATE / 2);
        let parts = Parts {
            voice: VoiceIn {
                shared: shared.clone(),
                fx: VoiceFx::new(),
                tone: MicTone::new(),
                energy: 0.0,
                to_mic: voice_tx,
                to_self: self_tx,
            },
            mic: MicOut {
                shared: shared.clone(),
                mixer: Mixer::new(mic_cmds),
                voice: voice_rx,
                duck: 1.0,
                level: 0.0,
            },
            monitor: MonitorOut {
                shared: shared.clone(),
                mixer: Mixer::new(monitor_cmds),
                voice: self_rx,
            },
        };
        Engine {
            audio: os::audio::Audio::start(shared.clone(), parts, mic),
            shared,
            to_mic,
            to_monitor,
        }
    }

    pub fn stopped(&self) -> bool {
        self.audio.stopped()
    }

    fn send(&mut self, cmd: Cmd) {
        // A full queue means 64 unplayed commands: dropping one is the right outcome.
        let _ = self.to_mic.push(cmd.clone());
        let _ = self.to_monitor.push(cmd);
        self.audio.send(Control::Sound);
    }
    pub fn play(&mut self, id: u32, clip: Clip, gain: f32, overlap: bool) {
        self.send(Cmd::Play {
            id,
            clip,
            gain,
            overlap,
            at: Instant::now(),
        });
    }
    pub fn preview(&mut self, preview: Arc<Preview>) {
        preview.playing.store(true, Relaxed);
        let _ = self.to_monitor.push(Cmd::Preview(preview));
        self.audio.send(Control::Sound);
    }
    pub fn stop(&mut self, id: u32) {
        self.send(Cmd::Stop(id));
    }
    pub fn stop_all(&mut self) {
        self.send(Cmd::StopAll);
    }
    pub fn set_mic(&self, node_name: Option<String>) {
        self.audio.send(Control::Mic(node_name));
    }
    pub fn set_hear_self(&self, on: bool) {
        self.shared.hear_self.store(on, Relaxed);
        self.audio.send(Control::MicNeedChanged);
    }
    pub fn set_measuring(&self, on: bool) {
        self.shared.measuring.store(on, Relaxed);
        self.audio.send(Control::MicNeedChanged);
    }
}

struct Voice {
    id: u32,
    clip: Clip,
    pos: usize,
    gain: f32,
    /// Counts down once stopped, for a short fade instead of a click.
    fade: Option<u32>,
}

/// The sounds playing on one output. The virtual mic and your headphones each have their
/// own, because the two devices run on different clocks.
struct Mixer {
    cmds: Consumer<Cmd>,
    voices: Vec<Voice>,
    preview: Option<Arc<Preview>>,
    /// The volume each preview track has right now, gliding to the one that was set.
    heard: [f32; MAX_TRACKS],
    /// Where the preview was when this block began, and where it is now.
    from: usize,
    at: usize,
    last_run: Instant,
}

impl Mixer {
    const FADE: u32 = 480; // 10 ms

    fn new(cmds: Consumer<Cmd>) -> Self {
        Self {
            cmds,
            voices: Vec::with_capacity(MAX_VOICES),
            preview: None,
            heard: [0.0; MAX_TRACKS],
            from: 0,
            at: 0,
            last_run: Instant::now(),
        }
    }

    fn begin_block(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.last_run) > STALE {
            self.voices.clear();
        }
        self.last_run = now;
        while let Ok(cmd) = self.cmds.pop() {
            match cmd {
                Cmd::Play {
                    id,
                    clip,
                    gain,
                    overlap,
                    at,
                } => {
                    if !overlap {
                        self.fade_where(|v| v.id == id);
                    }
                    if now.duration_since(at) < STALE && self.voices.len() < MAX_VOICES {
                        self.voices.push(Voice {
                            id,
                            clip,
                            pos: 0,
                            gain,
                            fade: None,
                        });
                    }
                }
                Cmd::Preview(p) => {
                    if !self
                        .preview
                        .as_ref()
                        .is_some_and(|old| Arc::ptr_eq(old, &p))
                    {
                        self.heard = [0.0; MAX_TRACKS];
                    }
                    p.playing.store(true, Relaxed);
                    self.preview = Some(p);
                }
                Cmd::Stop(id) => self.fade_where(|v| v.id == id),
                Cmd::StopAll => self.fade_where(|_| true),
            }
        }
        if let Some(p) = &self.preview {
            self.from = p.pos.load(Relaxed);
            self.at = self.from;
        }
    }

    fn fade_where(&mut self, pick: impl Fn(&Voice) -> bool) {
        for v in self
            .voices
            .iter_mut()
            .filter(|v| v.fade.is_none() && pick(v))
        {
            v.fade = Some(Self::FADE);
        }
    }

    fn next_frame(&mut self) -> [f32; 2] {
        let mut out = [0.0; 2];
        for v in &mut self.voices {
            let Some(frame) = v.clip.get(v.pos..v.pos + 2) else {
                continue;
            };
            let mut g = v.gain;
            if let Some(left) = &mut v.fade {
                g *= *left as f32 / Self::FADE as f32;
                *left = left.saturating_sub(1);
            }
            out[0] += frame[0] * g;
            out[1] += frame[1] * g;
            v.pos += 2;
        }
        if let Some(p) = &self.preview {
            let level = if p.playing.load(Relaxed) {
                p.level.get()
            } else {
                0.0
            };
            for ((track, volume), heard) in p.tracks.iter().zip(&p.volumes).zip(&mut self.heard) {
                *heard += (volume.get() * level - *heard) * 0.005; // about 4 ms
                if let Some(frame) = track.get(self.at * 2..self.at * 2 + 2) {
                    out[0] += frame[0] * *heard;
                    out[1] += frame[1] * *heard;
                }
            }
            self.at += 1;
        }
        out
    }

    fn end_block(&mut self) {
        // The app keeps its own handle to every clip, so this never frees audio data here.
        self.voices
            .retain(|v| v.pos + 2 <= v.clip.len() && v.fade != Some(0));
        if let Some(p) = &self.preview {
            // Added, not stored: the window may have moved the position meanwhile.
            p.pos.fetch_add(self.at - self.from, Relaxed);
            let ended = self.at >= p.frames();
            if ended {
                p.playing.store(false, Relaxed);
            }
            let silent = self.heard.iter().all(|h| *h < 0.0001);
            if ended || (silent && !p.playing.load(Relaxed)) {
                self.preview = None; // the editor holds on to it, so nothing is freed here
            }
        }
    }
}

/// The three audio paths, for the system side to run.
pub struct Parts {
    pub voice: VoiceIn,
    pub mic: MicOut,
    pub monitor: MonitorOut,
}

/// Your real microphone: equaliser, boost and effect, on the way to both outputs.
pub struct VoiceIn {
    shared: Arc<Shared>,
    fx: VoiceFx,
    tone: MicTone,
    energy: f32,
    to_mic: Producer<f32>,
    to_self: Producer<f32>,
}

impl VoiceIn {
    pub fn process(&mut self, samples: impl ExactSizeIterator<Item = f32>) {
        let s = &self.shared;
        let effect = Effect::from_index(s.effect.load(Relaxed));
        let gain = if s.muted.load(Relaxed) {
            0.0
        } else {
            s.voice_gain.get()
        };
        let hear_self = s.hear_self.load(Relaxed);
        let eq = std::array::from_fn(|i| s.eq[i].get());
        self.tone.begin_block(eq, s.boost.get(), samples.len());
        let mut peak = 0.0f32;
        for x in samples {
            let (before_boost, x) = self.tone.process(x);
            self.energy += (before_boost * before_boost - self.energy) * 0.0005; // about 40 ms
            let y = self.fx.process(x, effect) * gain;
            peak = peak.max(y.abs());
            let _ = self.to_mic.push(y); // full ring: nobody is listening
            if hear_self {
                let _ = self.to_self.push(y);
            }
        }
        s.mic_level.set(self.energy.sqrt());
        s.voice_peak.set(peak.max(s.voice_peak.get() * 0.85));
    }
}

/// Something that makes stereo sound whenever a device asks for it.
pub trait Output: Send {
    fn fill(&mut self, frames: usize, out: &mut dyn FnMut([f32; 2]));
    /// Nothing to be heard, now or waiting.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn idle(&self) -> bool;
}

/// What others hear: your voice and the sounds.
pub struct MicOut {
    shared: Arc<Shared>,
    mixer: Mixer,
    voice: Consumer<f32>,
    duck: f32,
    level: f32,
}

impl Output for MicOut {
    fn fill(&mut self, frames: usize, out: &mut dyn FnMut([f32; 2])) {
        self.mixer.begin_block();
        let sounds = self.shared.others_gain.get();
        let from = self.duck;
        self.duck = dsp::duck_gain(self.level, self.shared.duck.get(), from, frames);
        trim_backlog(&mut self.voice, frames);
        let mut peak = 0.0f32;
        for i in 0..frames {
            let [l, r] = self.mixer.next_frame().map(|x| x * sounds);
            peak = peak.max(l.abs()).max(r.abs());
            // Glide between duck values, or each block edge would click.
            let g = from + (self.duck - from) * i as f32 / frames as f32;
            let v = self.voice.pop().unwrap_or(0.0) * g;
            out([dsp::soft_clip(l + v), dsp::soft_clip(r + v)]);
        }
        self.level = peak.min(1.0);
        self.mixer.end_block();
    }
    fn idle(&self) -> bool {
        false // it carries your voice for as long as somebody listens
    }
}

/// What you hear: the sounds, and yourself if you want.
pub struct MonitorOut {
    shared: Arc<Shared>,
    mixer: Mixer,
    voice: Consumer<f32>,
}

impl Output for MonitorOut {
    fn fill(&mut self, frames: usize, out: &mut dyn FnMut([f32; 2])) {
        self.mixer.begin_block();
        let gain = self.shared.monitor_gain.get();
        trim_backlog(&mut self.voice, frames);
        for _ in 0..frames {
            let [l, r] = self.mixer.next_frame().map(|x| x * gain);
            let v = self.voice.pop().unwrap_or(0.0);
            out([dsp::soft_clip(l + v), dsp::soft_clip(r + v)]);
        }
        self.mixer.end_block();
    }
    fn idle(&self) -> bool {
        let m = &self.mixer;
        m.voices.is_empty()
            && m.preview.is_none()
            && m.cmds.is_empty()
            && !self.shared.hear_self.load(Relaxed)
    }
}

/// Drops audio that piled up while this output was behind, keeping latency bounded.
fn trim_backlog(ring: &mut Consumer<f32>, block: usize) {
    let waiting = ring.slots();
    if waiting > MAX_BACKLOG + block
        && let Ok(chunk) = ring.read_chunk(waiting - block)
    {
        chunk.commit_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer() -> (Producer<Cmd>, Mixer) {
        let (tx, rx) = RingBuffer::new(8);
        (tx, Mixer::new(rx))
    }

    fn block(m: &mut Mixer, frames: usize) -> Vec<f32> {
        m.begin_block();
        let out = (0..frames).map(|_| m.next_frame()[0]).collect();
        m.end_block();
        out
    }

    #[test]
    fn a_sound_starts_over_or_plays_on_top_of_itself() {
        for (overlap, voices) in [(false, 1), (true, 2)] {
            let (mut tx, mut m) = mixer();
            for _ in 0..2 {
                let play = Cmd::Play {
                    id: 1,
                    clip: Arc::new(vec![0.1; 20_000]),
                    gain: 1.0,
                    overlap,
                    at: Instant::now(),
                };
                tx.push(play).ok().unwrap();
                block(&mut m, 960);
            }
            assert_eq!(m.voices.len(), voices);
        }
    }

    #[test]
    fn preview_tracks_follow_their_volumes_live() {
        let (mut tx, mut m) = mixer();
        let p = Arc::new(Preview::new(
            vec![vec![0.5; 40_000], vec![0.25; 40_000]],
            1.0,
        ));
        p.volumes[0].set(1.0);
        tx.push(Cmd::Preview(p.clone())).ok().unwrap();
        let first = block(&mut m, 4800);
        assert!(first[0] < 0.01, "starts softly");
        assert!((first[4799] - 0.5).abs() < 0.001);
        assert!((p.position() - 0.1).abs() < 0.001);
        // Switch to only the second track.
        p.volumes[0].set(0.0);
        p.volumes[1].set(2.0);
        assert!((block(&mut m, 4800)[4799] - 0.5).abs() < 0.001);
        p.playing.store(false, Relaxed);
        assert!(block(&mut m, 4800)[4799].abs() < 0.001);
        assert!(m.preview.is_none());
    }

    #[test]
    fn preview_ends_and_can_start_again_from_anywhere() {
        let (mut tx, mut m) = mixer();
        let p = Arc::new(Preview::new(vec![vec![0.5; 9600]], 1.0));
        p.volumes[0].set(1.0);
        tx.push(Cmd::Preview(p.clone())).ok().unwrap();
        block(&mut m, 4800);
        assert!(!p.playing.load(Relaxed) && m.preview.is_none());
        p.seek(0.05);
        tx.push(Cmd::Preview(p.clone())).ok().unwrap();
        block(&mut m, 480);
        assert!(p.playing.load(Relaxed));
        assert!((p.position() - 0.06).abs() < 0.001);
    }
}
