//! Windows side: one stream from your real mic, one into the virtual cable that other apps
//! record from, and one to your headphones. All three go through WASAPI in shared mode.
//!
//! Windows only lets drivers make a microphone, so the cable is VB-CABLE: what is played
//! into its "CABLE Input" comes out of its "CABLE Output", which looks like a microphone.

use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CreateEventW, GetCurrentProcessId, SetEvent, WaitForSingleObject,
};
use windows::core::{Interface, Result, w};

use super::devices::{self, Flow};
use crate::dsp::RATE;
use crate::engine::{Control, Output, Parts, Shared, VoiceIn};
use crate::{Msg, post};

/// How often to look for apps that listen, and for new devices.
const LOOK: Duration = Duration::from_millis(300);
const LOOK_FOR_DEVICES: Duration = Duration::from_secs(2);
/// How long to leave a device alone that did not work.
const RETRY: Duration = Duration::from_secs(2);
/// An output with nothing to play stops after this. A running one keeps the computer awake.
const DOZE: Duration = Duration::from_secs(3);
const BUFFER: i64 = 200_000; // 20 ms, in units of 100 ns
const FLAGS: u32 = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

pub struct Audio {
    control: Sender<Control>,
    thread: thread::JoinHandle<()>,
}

impl Audio {
    pub fn start(shared: Arc<Shared>, parts: Parts, mic: Option<String>) -> Audio {
        let (control, commands) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("audio".into())
            .spawn(move || run(&shared, parts, mic, &commands))
            .expect("spawn audio thread");
        Audio { control, thread }
    }
    pub fn stopped(&self) -> bool {
        self.thread.is_finished()
    }
    pub fn send(&self, control: Control) {
        let _ = self.control.send(control);
    }
}

/// Keeps every stream on the device it belongs to, for as long as it is needed.
fn run(shared: &Shared, parts: Parts, mut mic: Option<String>, commands: &Receiver<Control>) {
    let mut voice = Line::new(Job::Listen(Box::new(parts.voice)));
    let mut cable = Line::new(Job::Play(Box::new(parts.mic)));
    let mut monitor = Line::new(Job::Play(Box::new(parts.monitor)));
    let (mut looked, mut listed) = (None::<Instant>, None::<Instant>);
    let due = |last: Option<Instant>, every| last.is_none_or(|t| t.elapsed() >= every);
    let mut found = Found::default();
    loop {
        if due(listed, LOOK_FOR_DEVICES) {
            listed = Some(Instant::now());
            found = Found::now();
            shared.failed.store(found.cable_in.is_none(), Relaxed);
        }
        if due(looked, LOOK) {
            looked = Some(Instant::now());
            let in_use = shared.always_on.load(Relaxed)
                || found.cable_out.as_deref().is_some_and(somebody_listens);
            if shared.in_use.swap(in_use, Relaxed) && !in_use {
                shared.voice_peak.set(0.0);
            }
        }
        let in_use = shared.in_use.load(Relaxed);
        cable.keep_on(found.cable_in.as_deref().filter(|_| in_use));
        monitor.keep_on(found.headphones.as_deref());
        let wanted = mic.as_ref().filter(|m| found.mics.contains(m));
        voice.keep_on(wanted.map(String::as_str).filter(|_| shared.needs_mic()));
        match commands.recv_timeout(LOOK) {
            Ok(Control::Mic(target)) => mic = target,
            Ok(Control::Sound) => monitor.wake(),
            Ok(Control::MicNeedChanged) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The devices that matter, by their ids.
#[derive(Default)]
struct Found {
    mics: Vec<String>,
    cable_in: Option<String>,
    cable_out: Option<String>,
    headphones: Option<String>,
}

impl Found {
    fn now() -> Found {
        let (outputs, inputs) = (devices::all(Flow::Output), devices::all(Flow::Input));
        // Installing the cable often makes it the default output. Your sounds would then go
        // to everyone else a second time, and not to you.
        let default = devices::default(Flow::Output);
        let real = |id: &String| {
            let device = outputs.iter().find(|d| d.0 == *id);
            device.is_some_and(|d| !devices::is_cable(&d.1))
        };
        let first_real = || outputs.iter().find(|d| !devices::is_cable(&d.1));
        Found {
            cable_in: devices::cable(&outputs, "CABLE Input"),
            cable_out: devices::cable(&inputs, "CABLE Output"),
            headphones: default
                .filter(real)
                .or_else(|| first_real().map(|d| d.0.clone())),
            mics: inputs.into_iter().map(|d| d.0).collect(),
        }
    }
}

/// Whether any other app is recording from this device. If Windows does not say, assume so:
/// a mic that is open too long is better than one that stays silent.
fn somebody_listens(id: &str) -> bool {
    let look = || -> Result<bool> {
        // SAFETY: plain COM calls on interfaces that live until the end of this block.
        unsafe {
            let sessions: IAudioSessionManager2 = devices::open(id)?.Activate(CLSCTX_ALL, None)?;
            let sessions = sessions.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                let session = sessions.GetSession(i)?;
                if session.GetState()? == AudioSessionStateActive
                    && session.cast::<IAudioSessionControl2>()?.GetProcessId()?
                        != GetCurrentProcessId()
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    };
    look().unwrap_or(true)
}

/// What a stream does with its device.
enum Job {
    Listen(Box<VoiceIn>),
    Play(Box<dyn Output>),
}

/// One stream that follows its device: it can move to another one, or pause without any.
struct Line {
    job: Option<Job>,
    running: Option<Running>,
    retry: Option<Instant>,
}

struct Running {
    device: String,
    signal: Arc<Signal>,
    thread: thread::JoinHandle<Job>,
}

impl Line {
    fn new(job: Job) -> Line {
        Line {
            job: Some(job),
            running: None,
            retry: None,
        }
    }

    fn keep_on(&mut self, device: Option<&str>) {
        let ended = |r: &mut Running| r.thread.is_finished();
        if let Some(old) = self
            .running
            .take_if(|r| Some(r.device.as_str()) != device || ended(r))
        {
            if old.thread.is_finished() {
                self.retry = Some(Instant::now() + RETRY);
            }
            old.signal.stop.store(true, Relaxed);
            old.signal.wake.set();
            // Nothing is left to run if the thread panicked; the other streams go on.
            self.job = old.thread.join().ok();
        }
        let Some(device) = device.filter(|_| self.running.is_none()) else {
            return;
        };
        if self.retry.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let Some(job) = self.job.take() else { return };
        self.retry = None;
        let Ok(wake) = Event::new() else {
            self.job = Some(job);
            return;
        };
        let signal = Arc::new(Signal {
            wake,
            stop: AtomicBool::new(false),
        });
        let (id, s) = (device.to_owned(), signal.clone());
        self.running = Some(Running {
            device: device.to_owned(),
            signal,
            thread: thread::spawn(move || stream(&id, job, &s)),
        });
    }

    fn wake(&self) {
        if let Some(r) = &self.running {
            r.signal.wake.set();
        }
    }
}

struct Signal {
    wake: Event,
    stop: AtomicBool,
}

/// A Windows event that resets itself after waking one waiter.
struct Event(HANDLE);

// SAFETY: event handles may be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new() -> Result<Event> {
        // SAFETY: no pointers are passed.
        unsafe { CreateEventW(None, false, false, None) }.map(Event)
    }
    fn set(&self) {
        // SAFETY: the handle is ours and open.
        let _ = unsafe { SetEvent(self.0) };
    }
    fn wait(&self, longest: Duration) {
        // SAFETY: the handle is ours and open.
        unsafe { WaitForSingleObject(self.0, longest.as_millis() as u32) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is ours, and nobody can use it any more.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Runs a stream until it is told to stop or its device goes away, then gives the job back.
fn stream(device: &str, mut job: Job, signal: &Signal) -> Job {
    let mut task = 0;
    // SAFETY: the name is a constant and the pointer is valid during the call.
    let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) };
    let ended = match &mut job {
        Job::Listen(voice) => listen(device, voice, signal),
        Job::Play(output) => play(device, output.as_mut(), signal),
    };
    if let Err(e) = ended {
        eprintln!("a sound device stopped: {e}");
        if e.code() == E_ACCESSDENIED && matches!(job, Job::Listen(_)) {
            post(Msg::Notice(
                "Windows does not let apps use the microphone. Allow it in Settings, \
                Privacy & security, Microphone."
                    .into(),
            ));
        }
    }
    job
}

/// 32-bit float at 48 kHz. Windows converts to whatever the device really uses.
fn format(channels: u16) -> WAVEFORMATEX {
    let frame = channels * size_of::<f32>() as u16;
    WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: channels,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * u32::from(frame),
        nBlockAlign: frame,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

fn open(device: &str, channels: u16) -> Result<(Event, IAudioClient)> {
    // SAFETY: the format lives through the call, and the event outlives the client: both
    // callers take them in this order, and Rust drops the last one first.
    unsafe {
        let client: IAudioClient = devices::open(device)?.Activate(CLSCTX_ALL, None)?;
        let format = format(channels);
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, FLAGS, BUFFER, 0, &format, None)?;
        let ready = Event::new()?;
        client.SetEventHandle(ready.0)?;
        Ok((ready, client))
    }
}

fn listen(device: &str, voice: &mut VoiceIn, signal: &Signal) -> Result<()> {
    let (ready, client) = open(device, 1)?;
    // SAFETY: Windows keeps each buffer valid until it is released, and it holds `frames`
    // samples of the format asked for.
    unsafe {
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        while !signal.stop.load(Relaxed) {
            ready.wait(Duration::from_millis(200));
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    voice.process((0..frames).map(|_| 0.0));
                } else {
                    let samples = slice::from_raw_parts(data.cast::<f32>(), frames as usize);
                    voice.process(samples.iter().copied());
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
        client.Stop()
    }
}

fn play(device: &str, output: &mut dyn Output, signal: &Signal) -> Result<()> {
    let (ready, client) = open(device, 2)?;
    // SAFETY: Windows hands out room for `frames` stereo frames of the format asked for,
    // valid until it is released.
    unsafe {
        let render: IAudioRenderClient = client.GetService()?;
        // Windows makes other sounds quieter during calls. This one is part of the call.
        if let Ok(session) = client.GetService::<IAudioSessionControl>()
            && let Ok(session) = session.cast::<IAudioSessionControl2>()
        {
            let _ = session.SetDuckingPreference(true);
        }
        let size = client.GetBufferSize()?;
        let mut running = false;
        let mut busy = Instant::now();
        while !signal.stop.load(Relaxed) {
            // Also how a sleeping stream finds out that its device is gone.
            let frames = size - client.GetCurrentPadding()?;
            if !output.idle() {
                busy = Instant::now();
            }
            if busy.elapsed() > DOZE {
                if running {
                    client.Stop()?;
                    client.Reset()?;
                    running = false;
                }
                signal.wake.wait(Duration::from_secs(1));
                continue;
            }
            if frames > 0 {
                let room = render.GetBuffer(frames)?.cast::<[f32; 2]>();
                let room = slice::from_raw_parts_mut(room, frames as usize);
                let mut slots = room.iter_mut();
                output.fill(frames as usize, &mut |frame| {
                    if let Some(slot) = slots.next() {
                        *slot = frame;
                    }
                });
                render.ReleaseBuffer(frames, 0)?;
            }
            if !running {
                client.Start()?;
                running = true;
            }
            ready.wait(Duration::from_millis(200));
        }
        client.Stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silence;
    impl Output for Silence {
        fn fill(&mut self, _: usize, _: &mut dyn FnMut([f32; 2])) {}
        fn idle(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_line_keeps_its_job_while_there_is_no_device() {
        let mut line = Line::new(Job::Play(Box::new(Silence)));
        line.keep_on(None);
        assert!(line.job.is_some());
        // This one cannot be opened, so the job comes back, and waits before the next try.
        line.keep_on(Some("no such device"));
        assert!(line.running.is_some());
        while !line.running.as_ref().unwrap().thread.is_finished() {
            thread::sleep(Duration::from_millis(5));
        }
        line.keep_on(Some("no such device"));
        assert!(line.job.is_some() && line.running.is_none());
    }
}
