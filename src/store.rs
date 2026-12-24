//! The sound library on disk, and reading audio and video files through ffmpeg.

use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, io, thread};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::dsp;

pub const APP_ID: &str = "net.local.materialboard";

#[derive(Serialize, Deserialize, Clone)]
pub struct Sound {
    pub id: u32,
    pub name: String,
    /// File name inside the app's own sounds folder.
    pub file: String,
    pub gain: f32,
    #[serde(default)]
    pub edit: Edit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

/// Where a sound from the internet came from, and whom to credit for it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Source {
    pub url: String,
    pub credit: String,
}

/// What to play from a file. The file itself always keeps every track at full length.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Edit {
    pub tracks: Vec<Track>,
    /// Seconds into the file. No end means "to the end".
    pub start: f32,
    pub end: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Track {
    pub name: String,
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
}

impl Track {
    fn new(name: &str) -> Track {
        Track {
            name: name.into(),
            volume: 1.0,
            muted: starts_muted(name),
        }
    }
}

impl Edit {
    pub fn volumes(&self) -> Vec<f32> {
        self.tracks
            .iter()
            .map(|t| if t.muted { 0.0 } else { t.volume })
            .collect()
    }
}

/// Whether a track is off when a video is first added. You can switch it on in the editor.
///
/// `name` is what the recorder called it, such as "System Audio" or "Microphone".
fn starts_muted(name: &str) -> bool {
    // TODO(human): decide which tracks should start switched off, if any.
    let _ = name;
    false
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub sounds: Vec<Sound>,
    pub next_id: u32,
    pub mic: Option<String>,
    /// Equaliser bands and boost for the microphone, in dB.
    pub eq: [f32; 5],
    pub boost: f32,
    pub voice_gain: f32,
    pub others_gain: f32,
    pub monitor_gain: f32,
    pub effect: u32,
    pub hotkeys: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sounds: vec![],
            next_id: 1,
            mic: None,
            eq: [0.0; 5],
            boost: 0.0,
            voice_gain: 1.0,
            others_gain: 0.8,
            monitor_gain: 0.5,
            effect: 0,
            hotkeys: false,
        }
    }
}

pub fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).expect("HOME is set")
}

fn base(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(fallback), PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    base("XDG_CONFIG_HOME", ".config")
}

pub fn cache_dir() -> PathBuf {
    base("XDG_CACHE_HOME", ".cache").join("materialboard")
}

fn config_file() -> PathBuf {
    config_dir().join("materialboard/config.json")
}

pub fn sounds_dir() -> PathBuf {
    base("XDG_DATA_HOME", ".local/share").join("materialboard/sounds")
}

impl Config {
    pub fn load() -> Config {
        let path = config_file();
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Config::default(),
            Err(e) => {
                eprintln!("cannot read {}: {e}", path.display());
                return Config::default();
            }
        };
        let mut config: Config = serde_json::from_str(&text).unwrap_or_else(|e| {
            // Keep the damaged file: overwriting it would lose the whole library.
            let aside = path.with_extension("json.broken");
            eprintln!(
                "settings are damaged ({e}), keeping them as {}",
                aside.display()
            );
            let _ = fs::rename(&path, aside);
            Config::default()
        });
        // Sounds added before tracks existed only ever used the first one.
        for sound in &mut config.sounds {
            if sound.edit.tracks.is_empty() {
                sound.edit.tracks.push(Track::new("Sound"));
            }
        }
        config
    }

    pub fn save(&self) -> Result<()> {
        let path = config_file();
        fs::create_dir_all(path.parent().context("config path has a parent")?)?;
        // Write beside it, then swap in, so a crash cannot leave half a file.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

/// The longest piece of a file that can be one sound: 115 MB of memory.
pub const MAX_SECONDS: f32 = 300.0;
pub const MAX_TRACKS: usize = 16;
/// Resolution of the editor's waveform.
pub const PEAKS_PER_SECOND: usize = 100;

fn run(command: &mut Command) -> Result<Vec<u8>> {
    let out = command
        .stdin(Stdio::null())
        .output()
        .context("ffmpeg is not installed")?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        // The reason comes last, after the file's whole path.
        let line = why.lines().last().unwrap_or("the file can't be read");
        bail!("{}", line.rsplit(": ").next().unwrap_or(line));
    }
    Ok(out.stdout)
}

/// The audio tracks in a file, all switched to their starting volume, and its length.
pub fn probe(path: &Path) -> Result<(Edit, f32)> {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        streams: Vec<Stream>,
        #[serde(default)]
        format: Format,
    }
    #[derive(Deserialize)]
    struct Stream {
        #[serde(default)]
        tags: Tags,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Tags {
        title: String,
        handler_name: String,
        language: String,
    }
    #[derive(Deserialize, Default)]
    struct Format {
        #[serde(default)]
        duration: String,
    }
    let json = run(Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a", "-of", "json"])
        .args(["-show_entries", "format=duration:stream=index:stream_tags"])
        .arg(path))?;
    let found: Probe = serde_json::from_slice(&json)?;
    if found.streams.is_empty() {
        bail!("there is no sound in this file");
    }
    let tracks = found
        .streams
        .iter()
        .take(MAX_TRACKS)
        .enumerate()
        .map(|(i, s)| {
            Track::new(&track_name(
                i,
                &s.tags.title,
                &s.tags.handler_name,
                &s.tags.language,
            ))
        })
        .collect();
    let edit = Edit {
        tracks,
        ..Edit::default()
    };
    Ok((edit, found.format.duration.parse().unwrap_or(0.0)))
}

/// Recorders put a useful name in the title or the handler; converters put boilerplate there.
fn track_name(index: usize, title: &str, handler: &str, language: &str) -> String {
    let boilerplate = ["handle", "media"];
    let useful = |s: &str| {
        let lower = s.to_lowercase();
        !lower.trim().is_empty() && !boilerplate.iter().any(|b| lower.contains(b))
    };
    if !title.trim().is_empty() {
        title.trim().into()
    } else if useful(handler) {
        handler.trim().into()
    } else if !matches!(language, "" | "und") {
        format!("Track {} ({language})", index + 1)
    } else {
        format!("Track {}", index + 1)
    }
}

/// Writes only the audio tracks of a file, however many there are, to `to`.
pub fn extract(from: &Path, to: &Path) -> Result<()> {
    let tracks = probe(from)?.0.tracks.len();
    let convert = |codec: &str| -> Result<()> {
        run(Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(from)
            .args(["-map", "0:a", "-map_metadata", "-1", "-map_chapters", "-1"])
            .args(["-c:a", codec, "-f", "matroska"])
            .arg(to))?;
        // Some files claim to have copied fine but cannot be read back.
        let (copied, _) = probe(to)?;
        if copied.tracks.len() != tracks {
            bail!("some audio tracks were lost");
        }
        decode_track(to, 0, 0.0, 1.0).map(drop)
    };
    // Copying keeps the original quality. FLAC, also lossless, is for what cannot be copied.
    convert("copy")
        .or_else(|_| convert("flac"))
        .inspect_err(|_| {
            let _ = fs::remove_file(to);
        })
}

/// ffmpeg reading one track from `start`. Silence is added where a track starts late or
/// has holes, so tracks stay in step with each other.
fn track_reader(path: &Path, track: usize, start: f32, rate: usize) -> Command {
    let mut c = Command::new("ffmpeg");
    c.args([
        "-nostdin",
        "-v",
        "error",
        "-ss",
        &format!("{start:.3}"),
        "-i",
    ])
    .arg(path)
    .args(["-map", &format!("0:a:{track}"), "-af"])
    .arg(format!("aresample={rate}:async=1:first_pts=0"))
    .args(["-ac", "2", "-f", "f32le"]);
    c
}

fn floats(bytes: &[u8]) -> impl Iterator<Item = f32> {
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// One track as interleaved stereo at 48 kHz.
fn decode_track(path: &Path, track: usize, start: f32, seconds: f32) -> Result<Vec<f32>> {
    let raw = run(track_reader(path, track, start, dsp::RATE).args([
        "-t",
        &format!("{seconds:.3}"),
        "-",
    ]))?;
    Ok(floats(&raw).collect())
}

/// Runs `job` for every track at the same time.
fn each_track<T: Send>(count: usize, job: impl Fn(usize) -> Result<T> + Sync) -> Result<Vec<T>> {
    thread::scope(|s| {
        let job = &job;
        let running: Vec<_> = (0..count).map(|i| s.spawn(move || job(i))).collect();
        running
            .into_iter()
            .map(|t| t.join().expect("reading a track does not panic"))
            .collect()
    })
}

/// The chosen part of every track, separately.
pub fn decode_tracks(path: &Path, edit: &Edit) -> Result<Vec<Vec<f32>>> {
    let seconds = edit
        .end
        .map_or(MAX_SECONDS, |e| (e - edit.start).clamp(0.0, MAX_SECONDS));
    let mut tracks = each_track(edit.tracks.len(), |i| {
        decode_track(path, i, edit.start, seconds)
    })?;
    if tracks.iter().all(Vec::is_empty) {
        bail!("there is no sound in this part");
    }
    for t in &mut tracks {
        dsp::soften_cuts(t, edit.start > 0.0, edit.end.is_some());
    }
    Ok(tracks)
}

/// Loudness over the whole file for drawing it, one list per track.
/// Reads as a stream, so an hour-long video does not fill the memory.
pub fn peaks(path: &Path, tracks: usize) -> Result<Vec<Vec<f32>>> {
    const RATE: usize = 8_000;
    each_track(tracks, |i| {
        let mut child = track_reader(path, i, 0.0, RATE)
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut out = BufReader::new(child.stdout.take().context("ffmpeg has an output")?);
        let mut peaks = vec![];
        let mut block = vec![];
        loop {
            block.clear();
            let size = RATE / PEAKS_PER_SECOND * 2 * size_of::<f32>();
            if out.by_ref().take(size as u64).read_to_end(&mut block)? == 0 {
                break;
            }
            peaks.push(floats(&block).fold(0.0f32, |m, x| m.max(x.abs())));
        }
        child.wait()?;
        Ok(peaks)
    })
}

/// Bar heights (0..1) for the little waveform on each tile.
pub fn waveform(samples: &[f32], bars: usize) -> Vec<f32> {
    let step = samples.len().div_ceil(bars).max(1);
    let peaks: Vec<f32> = samples
        .chunks(step)
        .map(|c| c.iter().fold(0.0f32, |m, s| m.max(s.abs())))
        .collect();
    let top = peaks.iter().fold(0.001f32, |m, p| m.max(*p));
    peaks.iter().map(|p| (p / top).max(0.08)).collect()
}

/// (node name, label) of every real microphone.
pub fn microphones() -> Vec<(String, String)> {
    #[derive(Deserialize)]
    struct Source {
        name: String,
        description: String,
        #[serde(default)]
        monitor_source: String,
    }
    let Ok(out) = Command::new("pactl")
        .args(["-f", "json", "list", "sources"])
        .output()
    else {
        return vec![];
    };
    let all: Vec<Source> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    all.into_iter()
        .filter(|s| {
            s.monitor_source.is_empty()
                && !s.name.ends_with(".monitor")
                && s.name != crate::engine::NODE_NAME
        })
        .map(|s| (s.name, s.description))
        .collect()
}

/// The node apps record from when they do not ask for a particular mic.
pub fn system_microphone() -> Option<String> {
    let out = Command::new("pactl")
        .arg("get-default-source")
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub fn set_system_microphone(node: &str) -> Result<()> {
    let out = Command::new("pactl")
        .args(["set-default-source", node])
        .output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// The mic to use when none was chosen: the system default, unless that is our own.
pub fn default_microphone(mics: &[(String, String)]) -> Option<String> {
    let name = system_microphone()?;
    mics.iter()
        .find(|m| m.0 == name)
        .or(mics.first())
        .map(|m| m.0.clone())
}

fn autostart_file() -> PathBuf {
    config_dir().join(format!("autostart/{APP_ID}.desktop"))
}

pub fn autostart_enabled() -> bool {
    autostart_file().exists()
}

pub fn set_autostart(on: bool) -> Result<()> {
    let path = autostart_file();
    if !on {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(path.parent().context("autostart path has a parent")?)?;
    let exe = env::current_exe()?;
    fs::write(
        path,
        format!(
            "[Desktop Entry]\nType=Application\nName=MaterialBoard\nExec=\"{}\" --hidden\nIcon={APP_ID}\n",
            exe.display()
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_files_still_load() {
        let c: Config = serde_json::from_str(r#"{"sounds":[],"mic":"x"}"#).unwrap();
        assert_eq!(c.mic.as_deref(), Some("x"));
        assert_eq!(c.next_id, 1);
        let old = r#"{"id":1,"name":"a","file":"1.ogg","gain":1.0}"#;
        let sound: Sound = serde_json::from_str(old).unwrap();
        assert_eq!(sound.edit, Edit::default());
    }

    #[test]
    fn waveform_has_the_right_shape() {
        let mut s = vec![0.0; 4800];
        s[4000] = 0.5;
        let w = waveform(&s, 36);
        assert!(w.len() <= 36);
        assert_eq!(w.iter().filter(|x| **x == 1.0).count(), 1);
        assert!(waveform(&[], 36).is_empty());
    }

    #[test]
    fn a_file_that_is_not_audio_is_rejected() {
        assert!(probe(Path::new("Cargo.toml")).is_err());
    }

    #[test]
    fn tracks_get_readable_names() {
        assert_eq!(track_name(1, "", "Microphone", "und"), "Microphone");
        assert_eq!(track_name(0, "Game", "SoundHandler", ""), "Game");
        assert_eq!(track_name(0, "", "SoundHandler", "und"), "Track 1");
        assert_eq!(
            track_name(1, "", "Core Media Audio", "jpn"),
            "Track 2 (jpn)"
        );
    }

    /// A video with a 440 Hz track, and a 2 kHz track that only starts after a second.
    fn test_video(dir: &Path, container: &str, codec: &str) -> PathBuf {
        let path = dir.join(format!("video-{codec}.{container}"));
        run(Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y"])
            .args(["-f", "lavfi", "-i", "color=size=64x64:rate=10:duration=3"])
            .args(["-f", "lavfi", "-i", "sine=440:duration=3"])
            .args([
                "-itsoffset",
                "1",
                "-f",
                "lavfi",
                "-i",
                "sine=2000:duration=2",
            ])
            .args(["-map", "0", "-map", "1", "-map", "2", "-c:a", codec])
            .args(["-metadata:s:a:1", "handler_name=Microphone"])
            .arg(&path))
        .unwrap();
        path
    }

    fn loud(s: &[f32], from: f32, to: f32) -> f32 {
        let at = |t: f32| (t * dsp::RATE as f32) as usize * 2;
        s[at(from)..at(to)]
            .iter()
            .fold(0.0f32, |m, x| m.max(x.abs()))
    }

    #[test]
    fn a_video_becomes_audio_with_its_tracks_in_step() {
        let dir = env::temp_dir().join(format!("materialboard-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (container, codec) in [("mp4", "aac"), ("mkv", "libopus"), ("mov", "pcm_s16le")] {
            let video = test_video(&dir, container, codec);
            let audio = dir.join(format!("{codec}.mka"));
            let (mut edit, seconds) = probe(&video).unwrap();
            assert_eq!(edit.tracks.len(), 2, "{codec}");
            assert!((seconds - 3.0).abs() < 0.1, "{codec}: {seconds}");
            extract(&video, &audio).unwrap();
            let kinds = run(Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_type",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&audio))
            .unwrap();
            assert_eq!(String::from_utf8_lossy(&kinds).trim(), "audio\naudio");

            let t = decode_tracks(&audio, &edit).unwrap();
            assert!(loud(&t[0], 0.1, 0.9) > 0.05, "{codec}");
            assert!(
                loud(&t[1], 0.1, 0.9) < 0.01,
                "{codec}: late track came early"
            );
            assert!(loud(&t[1], 1.1, 1.9) > 0.05, "{codec}");

            // The same moment has to come out when starting in the middle.
            (edit.start, edit.end) = (0.5, Some(1.5));
            let t = decode_tracks(&audio, &edit).unwrap();
            assert!(
                (t[0].len() as f32 / 2.0 / dsp::RATE as f32 - 1.0).abs() < 0.01,
                "{codec}"
            );
            assert!(
                loud(&t[1], 0.0, 0.45) < 0.01,
                "{codec}: late track came early"
            );
            assert!(loud(&t[1], 0.55, 0.9) > 0.05, "{codec}");

            let p = peaks(&audio, 2).unwrap();
            assert!(
                (p[0].len() as f32 / PEAKS_PER_SECOND as f32 - 3.0).abs() < 0.1,
                "{codec}"
            );
            assert!(p[1][20] < 0.01 && p[1][200] > 0.05, "{codec}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
