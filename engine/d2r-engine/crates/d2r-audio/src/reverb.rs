//! The `reverb` node of a channel: room reflections and late reverberation by the I3DL2 properties that
//! soundenviron.txt gives per area. The game plays them through its middleware's room effect; levels, times and the
//! handling of bad values follow it, the echo network itself is our own.
use crate::tables::{EaxReverb, EAX2_RANGES};

/// Delay lines of the late part, ms at full density. No common divisors, so no pitch rings out.
const LINES_MS: [f32; 8] = [18.7, 22.3, 26.9, 30.1, 33.7, 38.9, 42.3, 46.1];
/// Early echoes: place between the first reflection and the late part, for the left and the right side.
const TAPS: [[f32; 4]; 2] = [[0.0, 0.31, 0.58, 0.83], [0.07, 0.23, 0.67, 0.91]];
const ALLPASS_MS: [f32; 2] = [4.3, 7.9];
/// Longest reflection and reverb delay together, and the allpasses' own.
const MAX_PREDELAY_S: f32 = 0.41;
const HF_REFERENCE: f32 = 5000.0;

/// The game sets an area's preset first and then each column's value, and a value outside its property's range is
/// refused, so the preset's stays (game exe 0x141573680, 0x14083d8b0). The presets are the public ones of EAX 2.0 as
/// (room HF, decay time, decay HF ratio, reflections, their delay, reverb, its delay, diffusion %, density %).
/// The game starts a preset at room level -1000.
const PRESETS: [[f32; 9]; 26] = [
    [-100., 1.49, 0.83, -2602., 0.007, 200., 0.011, 100., 100.],
    [-6000., 0.17, 0.1, -1204., 0.001, 207., 0.002, 100., 100.],
    [-454., 0.4, 0.83, -1646., 0.002, 53., 0.003, 100., 100.],
    [-1200., 1.49, 0.54, -370., 0.007, 1030., 0.011, 100., 60.],
    [-6000., 0.5, 0.1, -1376., 0.003, -1104., 0.004, 100., 100.],
    [-300., 2.31, 0.64, -711., 0.012, 83., 0.017, 100., 100.],
    [-476., 4.32, 0.59, -789., 0.02, -289., 0.03, 100., 100.],
    [-500., 3.92, 0.7, -1230., 0.02, -2., 0.029, 100., 100.],
    [0., 2.91, 1.3, -602., 0.015, -302., 0.022, 100., 100.],
    [-698., 7.24, 0.33, -1166., 0.02, 16., 0.03, 100., 100.],
    [-1000., 10.05, 0.23, -602., 0.02, 198., 0.03, 100., 100.],
    [-4000., 0.3, 0.1, -1831., 0.002, -1630., 0.03, 100., 100.],
    [-300., 1.49, 0.59, -1219., 0.007, 441., 0.011, 100., 100.],
    [-237., 2.7, 0.79, -1214., 0.013, 395., 0.02, 100., 100.],
    [-270., 1.49, 0.86, -1204., 0.007, -4., 0.011, 100., 100.],
    [-3300., 1.49, 0.54, -2560., 0.162, -229., 0.088, 79., 100.],
    [-800., 1.49, 0.67, -2273., 0.007, -1691., 0.011, 50., 100.],
    [-2500., 1.49, 0.21, -2780., 0.3, -1434., 0.1, 27., 100.],
    [-1000., 1.49, 0.83, -10000., 0.061, 500., 0.025, 100., 100.],
    [-2000., 1.49, 0.5, -2466., 0.179, -1926., 0.1, 21., 100.],
    [0., 1.65, 1.5, -1363., 0.008, -1153., 0.012, 100., 100.],
    [-1000., 2.81, 0.14, 429., 0.014, 1023., 0.021, 80., 60.],
    [-4000., 1.49, 0.1, -449., 0.007, 1700., 0.011, 100., 100.],
    [0., 8.39, 1.39, -115., 0.002, 985., 0.03, 100., 100.],
    [-400., 17.23, 0.56, -1713., 0.02, -613., 0.03, 100., 100.],
    [-151., 7.56, 0.91, -626., 0.007, 774., 0.03, 100., 100.],
];

/// What the room does to a sound, from a descriptor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub early_gain: f32,
    pub late_gain: f32,
    /// Level at [`HF_REFERENCE`] of what enters the room.
    pub hf_gain: f32,
    pub early_delay: f32,
    /// From the first reflection to the late part.
    pub late_delay: f32,
    pub decay: f32,
    /// Decay time at [`HF_REFERENCE`] / `decay`.
    pub decay_hf: f32,
    pub diffusion: f32,
    pub density: f32,
}

impl Room {
    pub fn new(d: &EaxReverb) -> Self {
        let preset = &PRESETS[usize::try_from(d.environ).ok().filter(|e| *e < PRESETS.len()).unwrap_or(0)];
        let values = d.values();
        // `values` starts with Environ and Room Vol, which the presets leave out.
        let pick = |i: usize| {
            let ((_, lo, hi), v) = (EAX2_RANGES[i], values[i]);
            let kept = if i == 1 { -1000.0 } else { preset[i - 2] };
            if v < lo - 1e-6 || v > hi + 1e-6 { kept } else { v as f32 }
        };
        let gain = |millibels: f32| 10f32.powf(millibels / 2000.0);
        let room = pick(1);
        Room {
            early_gain: gain(room + pick(5)),
            late_gain: gain(room + pick(7)),
            hf_gain: gain(pick(2)),
            early_delay: pick(6),
            late_delay: pick(8),
            decay: pick(3),
            decay_hf: pick(4),
            diffusion: preset[7] / 100.0,
            density: preset[8] / 100.0,
        }
    }
    fn silent(&self) -> bool {
        self.early_gain.max(self.late_gain) < 1e-4
    }
}

struct Delay {
    buf: Vec<f32>,
    at: usize,
}
impl Delay {
    fn new(seconds: f32, rate: f32) -> Self {
        Delay { buf: vec![0.0; (seconds * rate) as usize + 2], at: 0 }
    }
    /// The sample written `back` pushes ago (1: the last one).
    fn read(&self, back: usize) -> f32 {
        self.buf[(self.at + self.buf.len() - back.clamp(1, self.buf.len())) % self.buf.len()]
    }
    fn push(&mut self, v: f32) {
        self.buf[self.at] = v;
        self.at = (self.at + 1) % self.buf.len();
    }
}

/// Coefficient of the one-pole lowpass (1 at 0 Hz) whose level at [`HF_REFERENCE`] is `gain`.
fn lowpass(gain: f32, rate: f32) -> f32 {
    if gain >= 0.999 {
        return 0.0;
    }
    let g = gain.max(0.001).powi(2);
    let c = (std::f32::consts::TAU * HF_REFERENCE / rate).cos();
    (1.0 - g * c - (2.0 * g * (1.0 - c) - g * g * (1.0 - c * c)).sqrt()) / (1.0 - g)
}

#[derive(Clone, Copy, Default)]
struct Line {
    len: usize,
    gain: f32,
    damp: f32,
    low: f32,
}

pub struct Reverb {
    rate: f32,
    room: Room,
    input: Delay,
    input_damp: f32,
    input_low: f32,
    taps: [[usize; 4]; 2],
    late_at: usize,
    allpass: [Delay; 2],
    lines: [Delay; 8],
    line: [Line; 8],
    late_gain: f32,
    /// Frames until the echoes of the last heard input are gone.
    tail: usize,
}

impl Reverb {
    pub fn new(room: Room, rate: u32) -> Self {
        let rate = rate.max(8000) as f32;
        let mut r = Reverb {
            rate,
            room,
            input: Delay::new(MAX_PREDELAY_S, rate),
            input_damp: 0.0,
            input_low: 0.0,
            taps: Default::default(),
            late_at: 1,
            allpass: ALLPASS_MS.map(|ms| Delay::new(ms / 1000.0, rate)),
            lines: LINES_MS.map(|ms| Delay::new(ms / 1000.0, rate)),
            line: Default::default(),
            late_gain: 0.0,
            tail: 0,
        };
        r.set(room);
        r
    }

    /// Another area: what already echoes goes on in the new room.
    pub fn set(&mut self, room: Room) {
        let frames = |s: f32| (s * self.rate) as usize + 1;
        self.room = room;
        self.input_damp = lowpass(room.hf_gain, self.rate);
        self.taps = TAPS.map(|side| side.map(|t| frames(room.early_delay + t * room.late_delay)));
        self.late_at = frames(room.early_delay + room.late_delay);
        let mut kept = 0.0;
        for (line, ms) in self.line.iter_mut().zip(LINES_MS) {
            let seconds = ms / 1000.0 * (0.5 + 0.5 * room.density);
            // -60 dB after the decay time, at 0 Hz and at the reference.
            let after = |time: f32| 10f32.powf(-3.0 * seconds / time.max(0.01));
            line.len = frames(seconds) - 1;
            line.gain = after(room.decay);
            let high = after(room.decay * room.decay_hf) / line.gain;
            line.damp = if high <= 1.0 {
                lowpass(high, self.rate)
            } else {
                // High tones last longer; below 1 a round, or it would never end.
                let high = high.min(0.995 / line.gain);
                (1.0 - high) / (1.0 + high)
            };
            kept += line.gain * line.gain / 8.0;
        }
        // The echoes of one impulse carry together kept / (1 - kept) of its energy; the level means all of them.
        self.late_gain = room.late_gain * ((1.0 - kept) / kept).sqrt();
    }

    /// Adds the room to `buf`.
    pub fn process(&mut self, buf: &mut [[f32; 2]]) {
        if buf.iter().any(|s| s[0] != 0.0 || s[1] != 0.0) {
            self.tail = ((MAX_PREDELAY_S + self.room.decay * self.room.decay_hf.max(1.0) * 1.5) * self.rate) as usize;
        }
        if self.tail == 0 || self.room.silent() {
            return;
        }
        self.tail = self.tail.saturating_sub(buf.len());
        for s in buf {
            let x = (s[0] + s[1]) * 0.5;
            self.input_low = x + self.input_damp * (self.input_low - x);
            self.input.push(self.input_low);
            let mut wet = self.taps.map(|side| side.iter().map(|t| self.input.read(*t)).sum::<f32>() * 0.5 * self.room.early_gain);

            let mut v = self.input.read(self.late_at);
            let k = 0.6 * self.room.diffusion;
            for a in &mut self.allpass {
                let old = a.read(a.buf.len());
                let w = v - k * old;
                a.push(w);
                v = old + k * w;
            }
            let mut out = [0.0; 8];
            for ((o, d), l) in out.iter_mut().zip(&self.lines).zip(&mut self.line) {
                let y = d.read(l.len);
                l.low = y + l.damp * (l.low - y);
                *o = l.low * l.gain;
            }
            // Householder matrix: every line feeds all, and no energy is lost.
            let mixed = out.iter().sum::<f32>() * 0.25;
            for ((i, d), o) in self.lines.iter_mut().enumerate().zip(out) {
                let entry = if i % 4 < 2 { v } else { -v };
                d.push(o - mixed + entry / 8f32.sqrt());
            }
            wet[0] += self.late_gain * (out[0] - out[1] + out[2] - out[3] + out[4] - out[5] + out[6] - out[7]);
            wet[1] += self.late_gain * (out[0] + out[1] - out[2] - out[3] - out[4] - out[5] + out[6] + out[7]);
            s[0] += wet[0];
            s[1] += wet[1];
        }
        if self.tail == 0 {
            self.clear();
        }
    }

    /// A long silence leaves numbers too small for the processor to handle quickly.
    fn clear(&mut self) {
        self.input_low = 0.0;
        self.line.iter_mut().for_each(|l| l.low = 0.0);
        for d in self.allpass.iter_mut().chain(&mut self.lines).chain([&mut self.input]) {
            d.buf.fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn cave() -> EaxReverb {
        EaxReverb { environ: 8, room: -1000, room_hf: 0, decay_time: 1.0, decay_hf: 0.5, reflect: -1000, reflect_delay: 0.02, reverb: 0, rev_delay: 0.03 }
    }
    /// What the room adds to one click, per side.
    fn echo(d: &EaxReverb, seconds: f32) -> Vec<[f32; 2]> {
        let mut r = Reverb::new(Room::new(d), RATE);
        let mut buf = vec![[0.0; 2]; (seconds * RATE as f32) as usize];
        buf[0] = [1.0; 2];
        buf.chunks_mut(480).for_each(|b| r.process(b));
        buf[0] = [0.0; 2];
        buf
    }
    fn energy(b: &[[f32; 2]]) -> f32 {
        b.iter().map(|s| (s[0] * s[0] + s[1] * s[1]) / 2.0).sum()
    }
    fn at(seconds: f32) -> usize {
        (seconds * RATE as f32) as usize
    }
    fn decibels(ratio: f32) -> f32 {
        10.0 * ratio.log10()
    }

    #[test]
    fn echoes_come_at_their_time_with_their_level_and_fade_in_the_decay_time() {
        let e = echo(&EaxReverb { decay_hf: 1.0, ..cave() }, 3.0);
        assert_eq!(energy(&e[..at(0.019)]), 0.0, "nothing before the first reflection");
        let early = decibels(energy(&e[at(0.02)..at(0.049)]));
        assert!((early + 20.0).abs() < 1.0, "room -10 dB and reflections -10 dB: {early}");
        let late = decibels(energy(&e[at(0.05)..]));
        assert!((late + 10.0).abs() < 1.0, "room -10 dB and reverb 0 dB: {late}");
        let fall = decibels(energy(&e[at(0.7)..at(0.9)]) / energy(&e[at(0.2)..at(0.4)]));
        assert!((fall + 30.0).abs() < 4.0, "-60 dB a second: {fall}");
    }

    #[test]
    fn high_tones_fade_faster_or_slower_by_the_ratio() {
        // The difference of neighbours keeps the high tones.
        let share = |ratio: f32| {
            let e = echo(&EaxReverb { decay_hf: ratio, ..cave() }, 1.0);
            let part = &e[at(0.4)..at(0.6)];
            let high: Vec<[f32; 2]> = part.windows(2).map(|w| [w[1][0] - w[0][0], w[1][1] - w[0][1]]).collect();
            energy(&high) / energy(part)
        };
        assert!(share(0.3) < share(1.0) * 0.2 && share(1.0) < share(1.4));
        let long = echo(&EaxReverb { decay_hf: 2.0, decay_time: 0.3, ..cave() }, 6.0);
        assert!(energy(&long[at(5.0)..]) < 1e-9, "it ends");
    }

    #[test]
    fn a_refused_value_leaves_the_presets_and_the_silent_room_adds_nothing() {
        let hangar = EaxReverb { environ: 10, decay_time: 0.0, ..cave() };
        assert_eq!(Room::new(&hangar).decay, 10.05);
        assert_eq!(Room::new(&EaxReverb { environ: 17, ..cave() }).diffusion, 0.27);
        assert_eq!(energy(&echo(&EaxReverb { room: -10000, ..cave() }, 0.5)), 0.0);
    }
}
