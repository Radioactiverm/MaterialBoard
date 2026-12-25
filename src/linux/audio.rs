//! PipeWire side: one capture stream (your real mic), one stream that *is* the virtual
//! mic, and one playback stream so you hear the sounds yourself.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread;

use pipewire as pw;
use pw::properties::properties;
use pw::spa::{self, pod::Pod};
use pw::stream::{Stream, StreamBox, StreamFlags, StreamRc};

use super::{MIC_LABEL as NODE_LABEL, MIC_NODE as NODE_NAME};
use crate::dsp::RATE;
use crate::engine::{Control, Output, Parts, Shared};

const FRAME: usize = 2 * size_of::<f32>();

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

pub struct Audio {
    control: pw::channel::Sender<Control>,
    thread: thread::JoinHandle<()>,
}

impl Audio {
    pub fn start(shared: Arc<Shared>, parts: Parts, mic: Option<String>) -> Audio {
        let (control, control_rx) = pw::channel::channel();
        let thread = thread::Builder::new()
            .name("pipewire".into())
            .spawn(move || {
                if let Err(e) = run(shared.clone(), parts, mic, control_rx) {
                    eprintln!("audio engine stopped: {e}");
                }
                shared.failed.store(true, Relaxed);
                shared.in_use.store(false, Relaxed);
                shared.voice_peak.set(0.0);
            })
            .expect("spawn audio thread");
        Audio { control, thread }
    }
    pub fn stopped(&self) -> bool {
        self.thread.is_finished()
    }
    pub fn send(&self, control: Control) {
        // PipeWire calls the outputs all the time, so they never need waking.
        if !matches!(control, Control::Sound) {
            let _ = self.control.send(control);
        }
    }
}

fn run(
    shared: Arc<Shared>,
    parts: Parts,
    mic: Option<String>,
    control: pw::channel::Receiver<Control>,
) -> Result<(), pw::Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;

    let Parts {
        mut voice,
        mic: mut mic_out,
        mut monitor,
    } = parts;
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
            let samples = bytes.as_chunks::<4>().0.iter();
            voice.process(samples.map(|b| f32::from_le_bytes(*b)));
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
    let _source_listener = source
        .add_local_listener_with_user_data(())
        .process(move |stream, _| write_block(stream, |frames, out| mic_out.fill(frames, out)))
        .register()?;

    // --- your headphones --------------------------------------------------------------
    let monitor_stream = StreamBox::new(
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
    let _monitor_listener = monitor_stream
        .add_local_listener_with_user_data(())
        .process(move |stream, _| write_block(stream, |frames, out| monitor.fill(frames, out)))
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
    monitor_stream.connect(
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
            Control::Sound => {}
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
