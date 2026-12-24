//! Voice effects and mixing maths. No PipeWire in here, so everything is unit-testable.

pub const RATE: usize = 48_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    None,
    Deep,
    Chipmunk,
    Monster,
    Robot,
    Radio,
    Echo,
    Cave,
}

impl Effect {
    pub const ALL: [(Effect, &'static str); 8] = [
        (Effect::None, "Clean"),
        (Effect::Deep, "Deep"),
        (Effect::Chipmunk, "Chipmunk"),
        (Effect::Monster, "Monster"),
        (Effect::Robot, "Robot"),
        (Effect::Radio, "Radio"),
        (Effect::Echo, "Echo"),
        (Effect::Cave, "Cave"),
    ];

    pub fn from_index(i: u32) -> Effect {
        Self::ALL.get(i as usize).map_or(Effect::None, |e| e.0)
    }
}

/// Two read heads sweep through a short delay line at the new speed, half a window
/// apart. Each head is silent at the moment it jumps, so the jump is inaudible.
struct PitchShifter {
    buf: Vec<f32>,
    write: usize,
    phase: f32,
}

impl PitchShifter {
    const WINDOW: f32 = 1920.0; // 40 ms

    fn new() -> Self {
        Self {
            buf: vec![0.0; 4096],
            write: 0,
            phase: 0.0,
        }
    }

    fn read(&self, delay: f32) -> f32 {
        let n = self.buf.len();
        let pos = self.write as f32 + n as f32 - delay;
        let i = pos as usize;
        let frac = pos - i as f32;
        self.buf[i % n] * (1.0 - frac) + self.buf[(i + 1) % n] * frac
    }

    fn process(&mut self, x: f32, ratio: f32) -> f32 {
        self.buf[self.write] = x;
        self.phase = (self.phase + (1.0 - ratio) / Self::WINDOW).rem_euclid(1.0);
        let other = (self.phase + 0.5).fract();
        let gain = |p: f32| (std::f32::consts::PI * p).sin().powi(2);
        let out = self.read(self.phase * Self::WINDOW + 1.0) * gain(self.phase)
            + self.read(other * Self::WINDOW + 1.0) * gain(other);
        self.write = (self.write + 1) % self.buf.len();
        out
    }
}

/// One-pole filters: `lp` tracks the lows, input minus `lp` leaves the highs.
#[derive(Default)]
struct OnePole(f32);

impl OnePole {
    fn low(&mut self, x: f32, hz: f32) -> f32 {
        let a = 1.0 - (-std::f32::consts::TAU * hz / RATE as f32).exp();
        self.0 += a * (x - self.0);
        self.0
    }
    fn high(&mut self, x: f32, hz: f32) -> f32 {
        x - self.low(x, hz)
    }
}

struct Delay {
    buf: Vec<f32>,
    pos: usize,
}

impl Delay {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len],
            pos: 0,
        }
    }
    /// Feedback comb: returns the delayed signal and feeds it back.
    fn comb(&mut self, x: f32, feedback: f32) -> f32 {
        let out = self.buf[self.pos];
        self.buf[self.pos] = x + out * feedback;
        self.pos = (self.pos + 1) % self.buf.len();
        out
    }
}

pub struct VoiceFx {
    current: Effect,
    pitch: PitchShifter,
    ring_phase: f32,
    filters: [OnePole; 4],
    echo: Delay,
    combs: [Delay; 4],
}

impl VoiceFx {
    pub fn new() -> Self {
        Self {
            current: Effect::None,
            pitch: PitchShifter::new(),
            ring_phase: 0.0,
            filters: Default::default(),
            echo: Delay::new(RATE * 28 / 100),
            // Lengths share no common factor, so the echoes never line up into a ring.
            combs: [1557, 1617, 1491, 1422].map(|n| Delay::new(n * 2)),
        }
    }

    /// Clears old tails without allocating: this runs on the real-time thread.
    fn reset(&mut self) {
        self.pitch.buf.fill(0.0);
        self.echo.buf.fill(0.0);
        self.combs.iter_mut().for_each(|c| c.buf.fill(0.0));
        self.filters = Default::default();
    }

    pub fn process(&mut self, x: f32, effect: Effect) -> f32 {
        if effect != self.current {
            self.reset();
            self.current = effect;
        }
        match effect {
            Effect::None => x,
            Effect::Deep => self.pitch.process(x, 0.78),
            Effect::Chipmunk => self.pitch.process(x, 1.6),
            Effect::Monster => {
                let low = self.pitch.process(x, 0.6);
                (low * 2.5).tanh() * 0.7
            }
            Effect::Robot => {
                self.ring_phase = (self.ring_phase + 55.0 / RATE as f32).fract();
                let carrier = (self.ring_phase * std::f32::consts::TAU).sin();
                let ringed = x * carrier * 1.6;
                ringed + self.combs[3].comb(ringed, 0.35) * 0.4
            }
            Effect::Radio => {
                let [a, b, c, d] = &mut self.filters;
                let band = b.high(a.high(x, 500.0), 500.0);
                let band = d.low(c.low(band, 2800.0), 2800.0);
                (band * 6.0).tanh() * 0.5
            }
            Effect::Echo => x + self.echo.comb(x, 0.42) * 0.55,
            Effect::Cave => {
                let wet: f32 = self.combs.iter_mut().map(|c| c.comb(x, 0.8)).sum();
                x * 0.75 + self.filters[0].low(wet, 3500.0) * 0.22
            }
        }
    }
}

/// The equaliser's bands: name and frequency. The outer two are shelves.
pub const EQ_BANDS: [(&str, f32); 5] = [
    ("Bass", 110.0),
    ("Warmth", 280.0),
    ("Body", 1000.0),
    ("Clarity", 3500.0),
    ("Air", 9000.0),
];
pub const EQ_RANGE: f32 = 12.0; // dB either way
pub const MAX_BOOST: f32 = 30.0; // dB

/// Ready-made curves, in dB per band.
pub const EQ_PRESETS: [(&str, [f32; 5]); 4] = [
    ("Flat", [0.0; 5]),
    ("Clear", [-6.0, -3.0, 0.0, 4.0, 3.0]),
    ("Warm", [3.0, 2.0, 0.0, 1.0, -2.0]),
    ("Bright", [-4.0, -1.0, 1.0, 5.0, 6.0]),
];

pub fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// Second-order filter, coefficients from the RBJ audio EQ cookbook.
#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn tune(&mut self, band: usize, db: f32) {
        let a = 10.0f32.powf(db / 40.0);
        let (sin, cos) = (std::f32::consts::TAU * EQ_BANDS[band].1 / RATE as f32).sin_cos();
        let (b, d) = if band == 0 || band == EQ_BANDS.len() - 1 {
            // A high shelf is a low shelf mirrored in frequency: flip cos and the odd terms.
            let m = if band == 0 { 1.0 } else { -1.0 };
            let (cos, slope) = (
                cos * m,
                2.0 * a.sqrt() * sin * std::f32::consts::FRAC_1_SQRT_2,
            );
            let (p, q) = (a + 1.0, a - 1.0);
            (
                [
                    a * (p - q * cos + slope),
                    2.0 * a * (q - p * cos) * m,
                    a * (p - q * cos - slope),
                ],
                [
                    p + q * cos + slope,
                    -2.0 * (q + p * cos) * m,
                    p + q * cos - slope,
                ],
            )
        } else {
            let alpha = sin / (2.0 * 0.9);
            (
                [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
                [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
            )
        };
        self.b = b.map(|x| x / d[0]);
        self.a = [d[1] / d[0], d[2] / d[0]];
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Holds peaks at `CEILING`. The signal is delayed slightly, so the gain is already down
/// when a peak arrives and loud syllables do not crackle.
struct Limiter {
    ahead: [f32; Self::AHEAD],
    pos: usize,
    peak: f32,
    gain: f32,
}

impl Limiter {
    const AHEAD: usize = 96; // 2 ms
    const CEILING: f32 = 0.8;

    fn process(&mut self, x: f32) -> f32 {
        self.peak = x.abs().max(self.peak * 0.99985); // falls back over about 150 ms
        let wanted = (Self::CEILING / self.peak.max(Self::CEILING)).min(1.0);
        // Moving down has to finish within the delay; five time constants gets it to 99%.
        let speed = if wanted < self.gain { 0.052 } else { 0.001 };
        self.gain += (wanted - self.gain) * speed;
        let out = std::mem::replace(&mut self.ahead[self.pos], x);
        self.pos = (self.pos + 1) % Self::AHEAD;
        out * self.gain
    }
}

/// Makes the microphone itself sound right, before any effect: equaliser, boost, limiter.
pub struct MicTone {
    eq: [f32; 5],
    bands: [Biquad; 5],
    boost: f32,
    boost_step: f32,
    limiter: Limiter,
}

impl MicTone {
    pub fn new() -> Self {
        let mut bands = [Biquad::default(); 5];
        for (i, band) in bands.iter_mut().enumerate() {
            band.tune(i, 0.0);
        }
        Self {
            eq: [0.0; 5],
            bands,
            boost: 1.0,
            boost_step: 0.0,
            limiter: Limiter {
                ahead: [0.0; Limiter::AHEAD],
                pos: 0,
                peak: 0.0,
                gain: 1.0,
            },
        }
    }

    /// Glides towards new settings, so dragging a slider does not click.
    pub fn begin_block(&mut self, eq: [f32; 5], boost_db: f32, frames: usize) {
        for (i, target) in eq.into_iter().enumerate() {
            let gap = target - self.eq[i];
            if gap != 0.0 {
                self.eq[i] = if gap.abs() < 0.1 {
                    target
                } else {
                    self.eq[i] + gap * 0.3
                };
                self.bands[i].tune(i, self.eq[i]);
            }
        }
        self.boost_step = (db_to_gain(boost_db) - self.boost) / frames.max(1) as f32;
    }

    /// Returns the equalised voice before the boost (for measuring) and the finished one.
    pub fn process(&mut self, x: f32) -> (f32, f32) {
        let shaped = self.bands.iter_mut().fold(x, |x, band| band.process(x));
        self.boost += self.boost_step;
        (shaped, self.limiter.process(shaped * self.boost))
    }
}

/// Works out the boost from loudness readings taken while someone talks normally.
/// `None` when nothing stood out from the background, so there was no voice to go by.
pub fn boost_for(readings: &[f32]) -> Option<f32> {
    const TARGET: f32 = 0.126; // -18 dBFS, a normal level for a voice track
    let mut sorted = readings.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |share: usize| sorted.get(sorted.len() * share / 100).copied();
    let (background, voice) = (at(10)?, at(75)?);
    if voice < 0.0004 || voice < background * 2.0 {
        return None;
    }
    Some(
        (20.0 * (TARGET / voice).log10())
            .clamp(0.0, MAX_BOOST)
            .round(),
    )
}

/// Transparent below 0.8, then bends smoothly so a loud mix never clips harshly.
pub fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        x.signum() * (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh())
    }
}

/// Voice "ducking": how loud your voice should be while a sound is playing.
///
/// `sound` is the current loudness of the sounds and `amount` how far the voice steps back,
/// both 0.0 to 1.0. `previous` is what this returned for the block before, `frames` ago.
/// It steps back quickly and returns slowly, so it does not flutter between two words.
pub fn duck_gain(sound: f32, amount: f32, previous: f32, frames: usize) -> f32 {
    let target = if sound > 0.01 { 1.0 - amount } else { 1.0 };
    let seconds = if target < previous { 0.03 } else { 0.35 };
    let step = 1.0 - (-(frames as f32) / (seconds * RATE as f32)).exp();
    (previous + (target - previous) * step).clamp(0.0, 1.0)
}

/// Fades the first and last few milliseconds where audio was cut, which would click.
pub fn soften_cuts(samples: &mut [f32], start: bool, end: bool) {
    const FRAMES: usize = RATE / 200; // 5 ms
    let fade = |i: usize, frame: &mut [f32]| {
        let g = i as f32 / FRAMES as f32;
        frame.iter_mut().for_each(|x| *x *= g);
    };
    if start {
        let frames = samples.as_chunks_mut::<2>().0.iter_mut().take(FRAMES);
        frames.enumerate().for_each(|(i, f)| fade(i, f));
    }
    if end {
        let frames = samples.as_chunks_mut::<2>().0.iter_mut().rev().take(FRAMES);
        frames.enumerate().for_each(|(i, f)| fade(i, f));
    }
}

/// Adds tracks together. Returns the sound, and the gain that makes it as loud as the
/// others *and* respects the volumes: turning the only audible track up still makes it
/// louder, which evening out the finished mix would undo.
pub fn mix(tracks: &[Vec<f32>], volumes: &[f32]) -> (Vec<f32>, f32) {
    let top = volumes.iter().fold(0.0f32, |m, v| m.max(*v));
    let mut out = vec![0.0; tracks.iter().map(Vec::len).max().unwrap_or(0)];
    for (track, volume) in tracks.iter().zip(volumes).filter(|t| *t.1 > 0.0) {
        for (o, x) in out.iter_mut().zip(track) {
            *o += x * volume / top;
        }
    }
    let level = normalise_gain(&out) * top;
    (out, level)
}

/// Gain that brings a clip to a common loudness without letting its peak clip.
pub fn normalise_gain(samples: &[f32]) -> f32 {
    const TARGET_RMS: f32 = 0.14; // about -17 dBFS
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    // Ignore silence, or a short clip with a long tail would be boosted far too much.
    let (sum, n) = samples
        .iter()
        .filter(|s| s.abs() > 0.003)
        .fold((0.0f64, 0u64), |(s, n), x| (s + (*x as f64).powi(2), n + 1));
    if n == 0 || peak == 0.0 {
        return 1.0;
    }
    let rms = (sum / n as f64).sqrt() as f32;
    (TARGET_RMS / rms).min(0.95 / peak).min(8.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_volumes_change_the_balance_and_the_loudness() {
        let tracks = [vec![0.2; 4000], vec![-0.1; 2000]];
        let heard = |volumes: [f32; 2]| {
            let (clip, level) = mix(&tracks, &volumes);
            (clip[0] * level, clip[3000] * level)
        };
        // Alone, a track ends up at the common loudness, scaled by its volume.
        let (full, _) = heard([0.0, 1.0]);
        assert!((full.abs() - 0.14).abs() < 0.001);
        assert!((heard([0.0, 0.5]).0 / full - 0.5).abs() < 0.001);
        // Where only the first plays, the second makes no difference to the balance.
        let (both, alone) = heard([1.0, 1.0]);
        assert!((both / alone - 0.5).abs() < 0.001);
        let (clip, level) = mix(&tracks, &[0.0, 0.0]);
        assert!(clip.len() == 4000 && level == 0.0);
    }

    #[test]
    fn cuts_start_and_end_silent() {
        let mut s = vec![0.5; 4800];
        soften_cuts(&mut s, true, false);
        assert!(s[0] == 0.0 && s[2400] == 0.5 && s[4799] == 0.5);
        soften_cuts(&mut s, false, true);
        assert!(s[4799] == 0.0 && s[2400] == 0.5);
        soften_cuts(&mut [], true, true);
    }

    fn sine(hz: f32, secs: f32) -> Vec<f32> {
        (0..(RATE as f32 * secs) as usize)
            .map(|i| (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * 0.5)
            .collect()
    }

    /// Strength of one frequency in a signal (Goertzel).
    fn power_at(s: &[f32], hz: f32) -> f32 {
        let w = std::f32::consts::TAU * hz / RATE as f32;
        let (re, im) = s
            .iter()
            .enumerate()
            .fold((0.0f64, 0.0f64), |(r, i), (n, x)| {
                let p = w as f64 * n as f64;
                (r + *x as f64 * p.cos(), i + *x as f64 * p.sin())
            });
        ((re * re + im * im).sqrt() / s.len() as f64) as f32
    }

    /// Energy near a frequency: the grain window spreads a tone into close sidebands.
    fn band(s: &[f32], centre: f32) -> f32 {
        (-60..=60)
            .step_by(2)
            .map(|d| power_at(s, centre + d as f32).powi(2))
            .sum()
    }

    fn run(effect: Effect, input: &[f32]) -> Vec<f32> {
        let mut fx = VoiceFx::new();
        input.iter().map(|x| fx.process(*x, effect)).collect()
    }

    #[test]
    fn clean_is_untouched() {
        let s = sine(300.0, 0.1);
        assert_eq!(run(Effect::None, &s), s);
    }

    #[test]
    fn pitch_effects_move_the_tone() {
        let s = sine(500.0, 1.0);
        for (fx, ratio) in [
            (Effect::Deep, 0.78),
            (Effect::Chipmunk, 1.6),
            (Effect::Monster, 0.6),
        ] {
            let out = &run(fx, &s)[RATE / 4..];
            let (moved, original) = (band(out, 500.0 * ratio), band(out, 500.0));
            assert!(
                moved > original * 5.0,
                "{fx:?}: moved {moved} vs original {original}"
            );
        }
    }

    #[test]
    fn echo_repeats_after_the_delay() {
        let mut s = vec![0.0; RATE];
        s[0] = 1.0;
        let out = run(Effect::Echo, &s);
        assert!(out[RATE * 28 / 100].abs() > 0.4);
    }

    #[test]
    fn radio_removes_bass() {
        let low = run(Effect::Radio, &sine(80.0, 0.5));
        let mid = run(Effect::Radio, &sine(1200.0, 0.5));
        assert!(power_at(&mid, 1200.0) > power_at(&low, 80.0) * 3.0);
    }

    #[test]
    fn every_effect_is_stable_and_audible() {
        let s = sine(220.0, 3.0);
        for (fx, name) in Effect::ALL {
            let out = run(fx, &s);
            let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(out.iter().all(|x| x.is_finite()), "{name} not finite");
            assert!((0.05..3.0).contains(&peak), "{name} peak {peak}");
        }
    }

    fn tone(eq: [f32; 5], boost_db: f32, input: &[f32]) -> Vec<f32> {
        let mut t = MicTone::new();
        let mut out = vec![];
        for block in input.chunks(480) {
            t.begin_block(eq, boost_db, block.len());
            out.extend(block.iter().map(|x| t.process(*x).1));
        }
        out
    }

    #[test]
    fn flat_and_unboosted_only_delays() {
        let s = sine(300.0, 0.2);
        let out = tone([0.0; 5], 0.0, &s);
        for (a, b) in out[96..].iter().zip(&s) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
    }

    #[test]
    fn each_band_moves_its_own_frequency() {
        for (i, (name, hz)) in EQ_BANDS.into_iter().enumerate() {
            for db in [-12.0, 12.0] {
                let mut eq = [0.0; 5];
                eq[i] = db;
                // Shelves reach their full gain beyond the corner, not at it.
                let probe = [40.0, hz, hz, hz, 18_000.0][i];
                let quiet = |hz| sine(hz, 0.5).iter().map(|x| x * 0.1).collect::<Vec<_>>();
                let gain = |hz| {
                    let s = quiet(hz);
                    let out = tone(eq, 0.0, &s);
                    20.0 * (power_at(&out[4800..], hz) / power_at(&s[4800..], hz)).log10()
                };
                assert!((gain(probe) - db).abs() < 1.5, "{name}: {} dB", gain(probe));
                let far = if i < 2 { 8000.0 } else { 60.0 };
                assert!(gain(far).abs() < 1.0, "{name} leaks {} dB", gain(far));
            }
        }
    }

    #[test]
    fn boost_is_exact_when_quiet_and_never_clips_when_loud() {
        let quiet: Vec<f32> = sine(300.0, 0.5).iter().map(|x| x * 0.02).collect();
        let out = tone([0.0; 5], 20.0, &quiet);
        let gain = power_at(&out[4800..], 300.0) / power_at(&quiet[4800..], 300.0);
        assert!((gain - 10.0).abs() < 0.2, "{gain}");
        // From silence straight into shouting at full boost.
        let mut burst = vec![0.0; 4800];
        burst.extend(sine(300.0, 0.5));
        let peak = tone([12.0; 5], MAX_BOOST, &burst)
            .iter()
            .fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak < 1.0, "peak {peak}");
    }

    #[test]
    fn automatic_boost_needs_a_voice() {
        let talk = |voice: f32| -> Vec<f32> {
            (0..125)
                .map(|i| if i % 5 < 2 { 0.0005 } else { voice })
                .collect()
        };
        assert_eq!(boost_for(&talk(0.0126)), Some(20.0));
        assert_eq!(boost_for(&talk(0.3)), Some(0.0));
        assert_eq!(boost_for(&[0.002; 125]), None, "steady hum");
        assert_eq!(boost_for(&[0.0; 125]), None);
        assert_eq!(boost_for(&[]), None);
    }

    #[test]
    fn soft_clip_is_clean_then_bounded() {
        assert_eq!(soft_clip(0.5), 0.5);
        assert!(soft_clip(10.0) <= 1.0 && soft_clip(-10.0) >= -1.0);
        assert!(soft_clip(0.95) > soft_clip(0.85));
    }

    #[test]
    fn loudness_is_evened_out_without_clipping() {
        let quiet: Vec<f32> = sine(400.0, 0.5).iter().map(|x| x * 0.1).collect();
        let loud = sine(400.0, 0.5);
        let rms = |s: &[f32], g: f32| {
            (s.iter().map(|x| (x * g).powi(2)).sum::<f32>() / s.len() as f32).sqrt()
        };
        let (a, b) = (
            rms(&quiet, normalise_gain(&quiet)),
            rms(&loud, normalise_gain(&loud)),
        );
        assert!((a - b).abs() < 0.02, "{a} vs {b}");
        assert_eq!(normalise_gain(&[0.0; 100]), 1.0);
    }

    #[test]
    fn the_voice_steps_back_for_a_sound_and_returns() {
        let after = |sound, amount, from, blocks| {
            (0..blocks).fold(from, |g, _| duck_gain(sound, amount, g, 480))
        };
        assert_eq!(after(0.5, 0.0, 1.0, 100), 1.0, "off means off");
        assert!(
            (after(0.5, 0.6, 1.0, 20) - 0.4).abs() < 0.01,
            "down within 0.2 s"
        );
        assert!(after(0.0, 0.6, 0.4, 5) < 0.6, "does not jump back up");
        assert!(after(0.0, 0.6, 0.4, 200) > 0.99, "back to full after 2 s");
        assert_eq!(
            after(1.0, 1.0, 1.0, 1000).max(0.001),
            0.001,
            "can go silent"
        );
    }
}
