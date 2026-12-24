//! PipeWire side: one capture stream (your real mic), one stream that *is* the virtual
//! mic, and one playback stream so you hear the sounds yourself.
//!
//! The `process` callbacks run on a real-time thread: no locks, no allocation, no I/O.
//! They talk to the rest of the app only through atomics and lock-free ring buffers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::properties::properties;
use pw::spa::{self, pod::Pod};
use pw::stream::{Stream, StreamBox, StreamFlags, StreamRc};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::dsp::{self, Effect, MicTone, RATE, VoiceFx};
use crate::store::MAX_TRACKS;

pub const NODE_NAME: &str = "materialboard_mic";
pub const NODE_LABEL: &str = "MaterialBoard Mic";

const FRAME: usize = 2 * size_of::<f32>();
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
            failed: AtomicBool::new(false),
            duck: AtomicF32::new(0.0),
        }
    }
    /// The real mic is only open while something needs it.
    fn needs_mic(&self) -> bool {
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

enum Control {
    Mic(Option<String>),
    MicNeedChanged,
}

pub struct Engine {
    pub shared: Arc<Shared>,
    to_mic: Producer<Cmd>,
    to_monitor: Producer<Cmd>,
    control: pw::channel::Sender<Control>,
    thread: thread::JoinHandle<()>,
}

impl Engine {
    /// Runs until PipeWire goes away; `shared` then says so, and a new one can be started.
    pub fn start(shared: Arc<Shared>, mic: Option<String>) -> Engine {
        let (to_mic, mic_cmds) = RingBuffer::new(64);
        let (to_monitor, monitor_cmds) = RingBuffer::new(64);
        let (control, control_rx) = pw::channel::channel();
        let s = shared.clone();
        let thread = thread::Builder::new()
            .name("pipewire".into())
            .spawn(move || {
                if let Err(e) = run(s.clone(), mic, mic_cmds, monitor_cmds, control_rx) {
                    eprintln!("audio engine stopped: {e}");
                }
                s.failed.store(true, Relaxed);
                s.in_use.store(false, Relaxed);
                s.voice_peak.set(0.0);
            })
            .expect("spawn audio thread");
        Engine {
            shared,
            to_mic,
            to_monitor,
            control,
            thread,
        }
    }

    pub fn stopped(&self) -> bool {
        self.thread.is_finished()
    }

    fn send(&mut self, cmd: Cmd) {
        // A full queue means 64 unplayed commands: dropping one is the right outcome.
        let _ = self.to_mic.push(cmd.clone());
        let _ = self.to_monitor.push(cmd);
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
    }
    pub fn stop(&mut self, id: u32) {
        self.send(Cmd::Stop(id));
    }
    pub fn stop_all(&mut self) {
        self.send(Cmd::StopAll);
    }
    pub fn set_mic(&self, node_name: Option<String>) {
        let _ = self.control.send(Control::Mic(node_name));
    }
    pub fn set_hear_self(&self, on: bool) {
        self.shared.hear_self.store(on, Relaxed);
        let _ = self.control.send(Control::MicNeedChanged);
    }
    pub fn set_measuring(&self, on: bool) {
        self.shared.measuring.store(on, Relaxed);
        let _ = self.control.send(Control::MicNeedChanged);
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

/// Runs `fill` for each output frame PipeWire asked for.
fn write_block(stream: &Stream, mut fill: impl FnMut(usize, &mut dyn FnMut([f32; 2]))) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let wanted = buffer.requested() as usize;
    let Some(data) = buffer.datas_mut().first_mut() else {
        return;
    };
    let mut frames = 0;
    if let Some(bytes) = data.data() {
        let room = bytes.len() / FRAME;
        frames = if wanted == 0 { room } else { wanted.min(room) };
        let mut slots = bytes.as_chunks_mut::<FRAME>().0.iter_mut().take(frames);
        fill(frames, &mut |[l, r]| {
            if let Some(slot) = slots.next() {
                slot[..4].copy_from_slice(&l.to_le_bytes());
                slot[4..].copy_from_slice(&r.to_le_bytes());
            }
        });
    }
    let chunk = data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.stride_mut() = FRAME as _;
    *chunk.size_mut() = (frames * FRAME) as _;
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

fn format_pod(channels: u32) -> Vec<u8> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(RATE as u32);
    info.set_channels(channels);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    if channels == 1 {
        position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    } else {
        position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    }
    info.set_position(position);
    spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: spa::param::ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        }),
    )
    .expect("a fixed audio format always serialises")
    .0
    .into_inner()
}

fn pod(bytes: &[u8]) -> &Pod {
    Pod::from_bytes(bytes).expect("valid format pod")
}

fn run(
    shared: Arc<Shared>,
    mic: Option<String>,
    mic_cmds: Consumer<Cmd>,
    monitor_cmds: Consumer<Cmd>,
    control: pw::channel::Receiver<Control>,
) -> Result<(), pw::Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;

    let (mut voice_tx, mut voice_rx) = RingBuffer::<f32>::new(RATE / 2);
    let (mut self_tx, mut self_rx) = RingBuffer::<f32>::new(RATE / 2);
    let flags = StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS;
    let (mono, stereo) = (format_pod(1), format_pod(2));

    // --- your real microphone ---------------------------------------------------------
    let capture = StreamRc::new(
        core.clone(),
        "MaterialBoard input",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Communication",
            *pw::keys::NODE_NAME => "materialboard_input",
            *pw::keys::NODE_LATENCY => "480/48000",
            // If the chosen mic is unplugged, wait for it. Falling back to the default
            // could pick our own virtual mic and record ourselves in a loop.
            "node.dont-fallback" => "true",
            "node.linger" => "true",
        },
    )?;
    let s = shared.clone();
    let mut fx = VoiceFx::new();
    let mut tone = MicTone::new();
    let mut energy = 0.0f32;
    let _capture_listener = capture
        .add_local_listener_with_user_data(())
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let Some(data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
            let Some(bytes) = data.data() else { return };
            let Some(bytes) = bytes.get(offset..offset + size) else {
                return;
            };
            let effect = Effect::from_index(s.effect.load(Relaxed));
            let gain = if s.muted.load(Relaxed) {
                0.0
            } else {
                s.voice_gain.get()
            };
            let hear_self = s.hear_self.load(Relaxed);
            let eq = std::array::from_fn(|i| s.eq[i].get());
            tone.begin_block(eq, s.boost.get(), size / 4);
            let mut peak = 0.0f32;
            for b in bytes.as_chunks::<4>().0 {
                let x = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                let (before_boost, x) = tone.process(x);
                energy += (before_boost * before_boost - energy) * 0.0005; // about 40 ms
                let y = fx.process(x, effect) * gain;
                peak = peak.max(y.abs());
                let _ = voice_tx.push(y); // full ring: nobody is listening
                if hear_self {
                    let _ = self_tx.push(y);
                }
            }
            s.mic_level.set(energy.sqrt());
            s.voice_peak.set(peak.max(s.voice_peak.get() * 0.85));
        })
        .register()?;

    // --- the virtual microphone -------------------------------------------------------
    let source = StreamRc::new(
        core.clone(),
        NODE_LABEL,
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CLASS => "Audio/Source",
            *pw::keys::NODE_NAME => NODE_NAME,
            *pw::keys::NODE_DESCRIPTION => NODE_LABEL,
            *pw::keys::NODE_LATENCY => "480/48000",
            *pw::keys::NODE_VIRTUAL => "true",
            // Never let the system pick this as the default mic on its own.
            "priority.session" => "1",
            "priority.driver" => "1",
        },
    )?;
    let s = shared.clone();
    let mut mixer = Mixer::new(mic_cmds);
    let (mut duck, mut level) = (1.0f32, 0.0f32);
    let _source_listener = source
        .add_local_listener_with_user_data(())
        .process(move |stream, _| {
            mixer.begin_block();
            let sounds = s.others_gain.get();
            let mut peak = 0.0f32;
            write_block(stream, |frames, out| {
                let from = duck;
                duck = dsp::duck_gain(level, s.duck.get(), from, frames);
                trim_backlog(&mut voice_rx, frames);
                for i in 0..frames {
                    let [l, r] = mixer.next_frame().map(|x| x * sounds);
                    peak = peak.max(l.abs()).max(r.abs());
                    // Glide between duck values, or each block edge would click.
                    let g = from + (duck - from) * i as f32 / frames as f32;
                    let v = voice_rx.pop().unwrap_or(0.0) * g;
                    out([dsp::soft_clip(l + v), dsp::soft_clip(r + v)]);
                }
            });
            level = peak.min(1.0);
            mixer.end_block();
        })
        .register()?;

    // --- your headphones --------------------------------------------------------------
    let monitor = StreamBox::new(
        &core,
        "MaterialBoard",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Playback",
            *pw::keys::MEDIA_ROLE => "Game",
            *pw::keys::NODE_NAME => "materialboard_monitor",
            *pw::keys::NODE_DESCRIPTION => "MaterialBoard",
            *pw::keys::NODE_LATENCY => "480/48000",
        },
    )?;
    let s = shared.clone();
    let mut mixer = Mixer::new(monitor_cmds);
    let _monitor_listener = monitor
        .add_local_listener_with_user_data(())
        .process(move |stream, _| {
            mixer.begin_block();
            let gain = s.monitor_gain.get();
            write_block(stream, |frames, out| {
                trim_backlog(&mut self_rx, frames);
                for _ in 0..frames {
                    let [l, r] = mixer.next_frame().map(|x| x * gain);
                    let v = self_rx.pop().unwrap_or(0.0);
                    out([dsp::soft_clip(l + v), dsp::soft_clip(r + v)]);
                }
            });
            mixer.end_block();
        })
        .register()?;

    let connect_mic = {
        let capture = capture.clone();
        move |target: Option<String>, active: bool| -> Result<(), pw::Error> {
            let _ = capture.disconnect();
            let Some(target) = target else { return Ok(()) };
            let props = properties! { *pw::keys::TARGET_OBJECT => target };
            // SAFETY: both pointers are valid for the call, and PipeWire copies the values.
            unsafe {
                pw::sys::pw_stream_update_properties(
                    capture.as_raw_ptr(),
                    props.dict().as_raw_ptr(),
                );
            }
            let start = if active {
                StreamFlags::empty()
            } else {
                StreamFlags::INACTIVE
            };
            capture.connect(
                spa::utils::Direction::Input,
                None,
                flags | StreamFlags::AUTOCONNECT | start,
                &mut [pod(&mono)],
            )
        }
    };

    connect_mic(mic, false)?;
    source.connect(
        spa::utils::Direction::Output,
        None,
        flags | StreamFlags::INACTIVE,
        &mut [pod(&stereo)],
    )?;
    monitor.connect(
        spa::utils::Direction::Output,
        None,
        flags | StreamFlags::AUTOCONNECT,
        &mut [pod(&stereo)],
    )?;

    let s = shared.clone();
    let _control = control.attach(mainloop.loop_(), {
        let capture = capture.clone();
        move |msg| match msg {
            Control::Mic(target) => {
                if let Err(e) = connect_mic(target, s.needs_mic()) {
                    eprintln!("could not switch microphone: {e}");
                }
            }
            Control::MicNeedChanged => {
                let _ = capture.set_active(s.needs_mic());
            }
        }
    });

    // Open the real mic only while an app is connected to the virtual one. The stream's own
    // state cannot tell us: PipeWire keeps it running after the last listener has left.
    let registry = core.get_registry_rc()?;
    let links = Rc::new(RefCell::new(HashMap::<u32, u32>::new())); // link id -> source node
    let update = Rc::new({
        let (links, s) = (links.clone(), shared.clone());
        move || {
            let live = links
                .borrow()
                .values()
                .any(|node| *node == source.node_id());
            if s.in_use.swap(live, Relaxed) == live {
                return;
            }
            let _ = source.set_active(live);
            let _ = capture.set_active(s.needs_mic());
            if !live {
                s.voice_peak.set(0.0);
            }
        }
    });
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (links, update) = (links.clone(), update.clone());
            move |object| {
                let from = object
                    .props
                    .and_then(|p| p.get(*pw::keys::LINK_OUTPUT_NODE));
                if let Some(node) = from.and_then(|n| n.parse().ok()) {
                    links.borrow_mut().insert(object.id, node);
                    update();
                }
            }
        })
        .global_remove(move |id| {
            if links.borrow_mut().remove(&id).is_some() {
                update();
            }
        })
        .register();

    // If PipeWire itself goes away, leave the loop so the app can say so.
    let _core_listener = core
        .add_listener_local()
        .error({
            let mainloop = mainloop.clone();
            move |id, _, res, message| {
                if id == pw::core::PW_ID_CORE && res == -libc::EPIPE {
                    eprintln!("lost PipeWire: {message}");
                    mainloop.quit();
                }
            }
        })
        .register();

    shared.failed.store(false, Relaxed);
    mainloop.run();
    Ok(())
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
