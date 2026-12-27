//! The DSP of a transition. Pure: PCM in, PCM out.
//!
//! - [`render_tail`]: A's audio from `tail_start_ms`, time-stretched by the
//!   plan's tempo ramp, through the high-shelf and low-shelf automation and
//!   the outgoing fade. Rendered ahead of time, in one go.
//! - [`IncomingShaper`]: B's side, applied block by block as B plays: the
//!   incoming fade, `incoming_gain_db` and the mirrored bass swap.
//!
//! The backend sums the two and runs the existing limiter. Everything is
//! computed per absolute frame (filter coefficients move every
//! [`AUTOMATION_BLOCK`] frames of the absolute timeline), so the output
//! doesn't depend on how a caller slices its blocks.

use crate::api::{FadeCurve, MixEffect, ShelfMove, TransitionKind, TransitionPlan};
use crate::audio::dsp::biquad::{Biquad, BiquadKind, Coefficients};

use super::stretch::stretch;

/// Filter coefficients are recomputed every this many frames.
pub const AUTOMATION_BLOCK: usize = 32;
/// Shelf filter Q (RBJ); 1/√2 gives a smooth, non-resonant shelf.
const SHELF_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// Gain of `curve` at overlap progress `p` (clamped to 0..=1). `incoming`
/// selects the rising side.
pub fn fade_gain(curve: FadeCurve, p: f64, incoming: bool) -> f64 {
    let p = if p.is_finite() {
        p.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let x = if incoming { p } else { 1.0 - p };
    match curve {
        FadeCurve::Linear => x,
        // sin keeps the endpoints exact (sin 0 = 0, sin π/2 = 1).
        FadeCurve::EqualPower | FadeCurve::Handoff => (x * std::f64::consts::FRAC_PI_2).sin(),
    }
}

/// Both decks follow the same angle, so the power of an equal-power
/// transition stays constant even through a fast change of lead.
#[derive(Debug, Clone, Copy)]
struct Handoff {
    start: f64,
    end: f64,
    before: f64,
    after: f64,
    late_entry: bool,
    entrance: Option<Entrance>,
    cuts: Option<(f64, f64)>,
}

/// Fractions of the overlap before the lead changes. Both decks follow
/// the same envelope, including when B briefly retreats.
#[derive(Debug, Clone, Copy)]
enum Entrance {
    Layer { cue: f64 },
    LongLayer { cue: f64, retreat: f64 },
    Tease { cue: f64, retreat: f64 },
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

impl Entrance {
    fn new(p: &TransitionPlan, lead: f64) -> Option<Self> {
        if !matches!(p.kind, TransitionKind::Blend | TransitionKind::TempoBlend) {
            return None;
        }
        let offset = |ms: u32| {
            let t = ms.checked_sub(p.incoming_at_ms)? as f64;
            (t > 0. && t < lead).then_some(t / lead)
        };
        match p.effect? {
            MixEffect::Layer { cue } => Some(Self::Layer { cue: offset(cue)? }),
            MixEffect::LongLayer { cue, retreat } if retreat > cue => Some(Self::LongLayer {
                cue: offset(cue)?,
                retreat: offset(retreat)?,
            }),
            MixEffect::Tease { cue, retreat } if retreat > cue => Some(Self::Tease {
                cue: offset(cue)?,
                retreat: offset(retreat)?,
            }),
            _ => None,
        }
    }

    fn progress(self, x: f64) -> f64 {
        match self {
            Self::Layer { cue } => {
                // Reach roughly -10 dB by the first useful bar. Keep
                // moving forward gently until the existing handoff.
                0.72 * smooth(x / cue) + 0.28 * x
            }
            Self::LongLayer { cue, retreat } => {
                let edge = ((retreat - cue) / 8.).min(cue);
                let hold = smooth((x - cue + edge) / edge) * smooth((retreat - x) / edge);
                x + (1.25 - x) * hold
            }
            Self::Tease { cue, retreat } => {
                let beat = (retreat - cue) / 4.;
                if x < cue {
                    let rise = beat.min(cue);
                    0.12 * x / cue + 0.88 * smooth((x - cue + rise) / rise)
                } else if x < retreat {
                    1. - 0.84 * smooth((x - retreat + beat) / beat)
                } else {
                    0.16 + 0.84 * smooth((x - retreat) / (1. - retreat))
                }
            }
        }
    }
}

impl Handoff {
    fn new(p: &TransitionPlan, curve: FadeCurve) -> Option<Self> {
        let length = p.tail_len_ms.saturating_sub(p.incoming_at_ms) as f64;
        let hand = p.handover_ms.saturating_sub(p.incoming_at_ms) as f64;
        if hand < 100. || length - hand < 100. {
            return None;
        }
        if curve == FadeCurve::EqualPower
            && matches!(p.kind, TransitionKind::Blend | TransitionKind::TempoBlend)
            && (hand - length / 2.).abs() > 1.
        {
            // Stretch each half of the gradual fade to meet at the vocal
            // cue. Keep at least a fifth of the overlap on either side.
            let cue = (hand / length).clamp(0.2, 0.8);
            return Some(Self {
                start: cue,
                end: cue,
                before: 0.5,
                after: 0.5,
                late_entry: false,
                entrance: None,
                cuts: None,
            });
        }
        if curve != FadeCurve::Handoff {
            return None;
        }
        // Introduce the rhythm underneath the outgoing track, exchange the
        // lead on the selected downbeat, then leave room for a filtered tail.
        // The bass can change on a kick without switching the whole mix in
        // the same 70 ms. Leave some of the outgoing syllable after the cue.
        let (width, lead, before, after) = match p.kind {
            // The bass can move in a beat. Moving the whole mix that fast
            // leaves a hole when the outgoing track has already receded.
            TransitionKind::Blend | TransitionKind::TempoBlend => (2200., 0.60, 0.31, 0.78),
            TransitionKind::DropSwap => (1400., 0.68, 0.31, 0.83),
            TransitionKind::Echo => (220., 0.85, 0.18, 0.66),
            TransitionKind::Fade | TransitionKind::Cut => return None,
        };
        let mut width = f64::min(
            width,
            (hand * 0.8 / lead).min((length - hand) * 0.9 / (1. - lead)),
        );
        if let Some(MixEffect::Tease { retreat, .. }) = p.effect {
            // Leave space to return from the pullback before the lead
            // changes. A wider handoff can otherwise crowd out the return.
            let room = p.handover_ms.saturating_sub(retreat);
            if room >= 700 {
                width = width.min((room - 400) as f64 / lead);
            }
        }
        let cuts = match p.effect {
            Some(MixEffect::BeatCut { cue, beat })
                if cue >= p.incoming_at_ms
                    && (250..=850).contains(&beat)
                    && p.handover_ms.saturating_sub(cue) >= 4 * beat =>
            {
                Some((
                    (cue - p.incoming_at_ms) as f64 / length,
                    beat as f64 / length,
                ))
            }
            _ => None,
        };
        Some(Self {
            start: (hand - width * lead) / length,
            end: (hand + width * (1. - lead)) / length,
            before,
            after,
            late_entry: p.kind == TransitionKind::DropSwap,
            entrance: Entrance::new(p, hand - width * lead),
            cuts,
        })
    }

    fn progress(self, p: f64) -> f64 {
        let base = if p < self.start {
            let x = p / self.start;
            self.before
                * match self.entrance {
                    Some(entrance) => entrance.progress(x),
                    None if self.late_entry => x * x,
                    None => x,
                }
        } else if p >= self.end {
            self.after + (1. - self.after) * (p - self.end) / (1. - self.end)
        } else {
            let x = (p - self.start) / (self.end - self.start);
            self.before + (self.after - self.before) * smooth(x)
        };
        let Some((cue, beat)) = self.cuts else {
            return base;
        };
        let phase = (p - cue) / beat;
        if !(0.0..3.0).contains(&phase) {
            return base;
        }
        // One equal-power angle for both decks. Ease each switch over
        // 1/16 beat, then return to the regular curve for the last beat.
        let switch = |n: f64| smooth((phase - n) * 16.);
        let target = 0.65 - 0.56 * (switch(1.) - switch(2.));
        base + (target - base) * switch(0.) * (1. - switch(3. - 1. / 16.))
    }
}

/// A rhythmic cut plays the quiet pickup at its recorded level under A.
/// Only de-click the outer edges, without crossfading away A's last beat.
#[derive(Debug, Clone, Copy)]
enum Fader {
    Pickup { scale: f64 },
    Fade(FadeCurve, Option<Handoff>),
}

impl Fader {
    fn new(plan: &TransitionPlan, curve: FadeCurve) -> Self {
        if plan.kind == TransitionKind::Cut && curve == FadeCurve::Handoff {
            let overlap = plan.tail_len_ms.saturating_sub(plan.incoming_at_ms);
            return Self::Pickup {
                scale: (f64::from(overlap) / 12.).max(1.),
            };
        }
        Self::Fade(curve, Handoff::new(plan, curve))
    }

    fn gain(self, p: f64, incoming: bool) -> f64 {
        match self {
            Self::Pickup { scale } => {
                let edge = if incoming { p } else { 1. - p };
                fade_gain(FadeCurve::EqualPower, edge * scale, true)
            }
            Self::Fade(curve, handoff) => {
                fade_gain(curve, handoff.map_or(p, |h| h.progress(p)), incoming)
            }
        }
    }
}

/// Fader gains before the shared trim. The planner samples the very same
/// envelope the renderer uses, including a DJ introduction or pullback.
pub(super) fn fader_gains(plan: &TransitionPlan, progress: f64) -> (f64, f64) {
    (
        Fader::new(plan, plan.out_curve).gain(progress, false),
        Fader::new(plan, plan.in_curve).gain(progress, true)
            * 10f64.powf(plan.incoming_gain_db as f64 * (1. - progress) / 20.),
    )
}

/// Precompute linear gain once. No allocation or level detection happens
/// inside the sample loop, and both decks read the same output timeline.
#[derive(Debug, Clone)]
struct Trim(Vec<f32>);

impl Trim {
    fn new(plan: &TransitionPlan) -> Self {
        let db = plan.level_trim_db.as_deref().unwrap_or_default();
        Self(
            db.iter()
                .map(|&v| {
                    if v.is_finite() {
                        10f32.powf(v.clamp(-6., 0.) / 20.)
                    } else {
                        1.
                    }
                })
                .collect(),
        )
    }

    fn at(&self, progress: f64) -> f32 {
        if self.0.len() < 2 || !(0.0..1.0).contains(&progress) {
            return 1.;
        }
        let x = progress * (self.0.len() - 1) as f64;
        let i = (x as usize).min(self.0.len() - 2);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (x - i as f64) as f32
    }
}

/// Replay a beat and two half beats directly from the stretched tail.
/// All channels use the same source frames. Short dry crossfades at each
/// splice suppress clicks and leave the downbeat itself untouched.
fn beat_roll(out: &mut [f32], cue: u32, beat: u32, channels: usize, rate: u32) {
    let start = ms_to_frames(cue as f64, rate);
    let width = ms_to_frames(beat as f64, rate);
    let frames = out.len() / channels;
    if width < 4 || start < width || frames.saturating_sub(start) / 2 < width {
        return;
    }
    let ramp = ms_to_frames(6., rate).clamp(1, width / 4);
    for (offset, len) in [
        (0, width),
        (width, width / 2),
        (width + width / 2, width - width / 2),
    ] {
        for i in 0..len {
            let wet = smooth(i.min(len - 1 - i) as f64 / ramp as f64) as f32;
            let src = (start - width + i) * channels;
            let dst = (start + offset + i) * channels;
            for ch in 0..channels {
                out[dst + ch] += wet * (out[src + ch] - out[dst + ch]);
            }
        }
    }
}

/// A two-bar echo throw. Cross into a one-beat feedback loop just before
/// the exchange, then let the captured beat decay under the next track.
/// Do this before the shelves so the repeats lose bass and top end too.
fn echo_throw(out: &mut [f32], plan: &TransitionPlan, channels: usize, rate: u32) {
    let frames = out.len() / channels;
    let at = ms_to_frames(plan.incoming_at_ms as f64, rate).min(frames);
    let delay = (frames - at) / 8;
    if delay == 0 {
        return;
    }
    let hand = ms_to_frames(plan.handover_ms as f64, rate).clamp(at + delay, frames);
    let ramp = (delay / 4).max(1);
    // Start with dry audio on the first frame that has a delayed sample.
    let first = at + delay;
    let rise = hand.saturating_sub(first).max(1) as f32;
    for i in first..frames {
        let mix = (i.saturating_sub(hand - ramp) as f32 / ramp as f32).min(1.);
        let lead = 0.22 * (i - first) as f32 / rise;
        let feedback = lead + (0.74 - lead) * mix;
        let dry = (1. - lead) * (1. - mix);
        for c in 0..channels {
            let n = i * channels + c;
            out[n] = dry * out[n] + feedback * out[n - delay * channels];
        }
    }
    if plan.effect == Some(MixEffect::PingPong) && channels == 2 {
        // After the throw the loop is fully wet. Pan only those repeats
        // outside the feedback path so each tap decays at the same rate.
        // Adding opposite amounts of the mid signal preserves the mono sum.
        let slew = ms_to_frames(24., rate).clamp(1, delay);
        let (stereo, _) = out[hand * 2..].as_chunks_mut::<2>();
        for (i, frame) in stereo.iter_mut().enumerate() {
            let tap = i / delay;
            let x = smooth((i % delay) as f64 / slew as f64) as f32;
            let pan = if tap == 0 {
                x
            } else if tap.is_multiple_of(2) {
                2. * x - 1.
            } else {
                1. - 2. * x
            };
            let side = (frame[0] + frame[1]) * 0.32 * pan;
            frame[0] += side;
            frame[1] -= side;
        }
    }
}

/// Frames in `ms` at `rate`.
pub fn ms_to_frames(ms: f64, rate: u32) -> usize {
    (ms.max(0.0) * rate as f64 / 1000.0).round() as usize
}

/// One shelving filter whose gain follows a [`ShelfMove`].
#[derive(Debug, Clone)]
struct ShelfAutomation {
    kind: BiquadKind,
    mv: ShelfMove,
    /// Run the move backwards (B's side of a bass swap).
    mirrored: bool,
    rate: f64,
    filter: Biquad,
}

impl ShelfAutomation {
    fn new(kind: BiquadKind, mv: ShelfMove, mirrored: bool, channels: usize, rate: u32) -> Self {
        let rate = rate as f64;
        let mut s = Self {
            kind,
            mv,
            mirrored,
            rate,
            filter: Biquad::identity(channels),
        };
        s.set_gain(s.gain_db_at(0.0));
        s
    }

    /// Gain in dB at output time `t_ms` (from the tail start).
    fn gain_db_at(&self, t_ms: f64) -> f64 {
        let (from, to) = if self.mirrored {
            (self.mv.to_db as f64, self.mv.from_db as f64)
        } else {
            (self.mv.from_db as f64, self.mv.to_db as f64)
        };
        let start = self.mv.start_ms as f64;
        let len = self.mv.len_ms as f64;
        if t_ms <= start {
            from
        } else if len <= 0.0 || t_ms >= start + len {
            to
        } else {
            from + (to - from) * (t_ms - start) / len
        }
    }

    fn end_ms(&self) -> f64 {
        self.mv.start_ms as f64 + self.mv.len_ms as f64
    }

    fn set_gain(&mut self, db: f64) {
        let c = if db == 0.0 {
            Coefficients::IDENTITY
        } else {
            Coefficients::design(self.kind, self.rate, self.mv.freq_hz as f64, SHELF_Q, db)
        };
        self.filter.set_coefficients(c);
    }

    /// Process `frames` (interleaved) whose first frame is absolute frame
    /// `first` of a timeline that starts at output time `origin_ms`.
    fn process(&mut self, frames: &mut [f32], channels: usize, first: usize, origin_ms: f64) {
        for (j, frame) in frames.chunks_exact_mut(channels).enumerate() {
            let f = first + j;
            if f.is_multiple_of(AUTOMATION_BLOCK) {
                let t = origin_ms + f as f64 * 1000.0 / self.rate;
                self.set_gain(self.gain_db_at(t));
            }
            for (c, s) in frame.iter_mut().enumerate() {
                *s = self.filter.tick(c, *s as f64) as f32;
            }
        }
    }
}

fn sane_rate(rate: u32) -> u32 {
    if rate == 0 {
        48_000
    } else {
        rate
    }
}

/// Render the outgoing tail. `pcm` is A from `tail_start_ms` (interleaved,
/// at `rate`, already through the device's DSP chain except volume); it
/// should hold at least `tail_source_ms`, and anything missing plays as
/// silence. Returns exactly `tail_len_ms` of audio at `rate`.
pub fn render_tail(plan: &TransitionPlan, pcm: &[f32], channels: usize, rate: u32) -> Vec<f32> {
    let channels = channels.max(1);
    let rate = sane_rate(rate);
    let out_frames = ms_to_frames(plan.tail_len_ms as f64, rate);
    let mut out = stretch(pcm, channels, rate, plan.tempo.as_ref(), out_frames);

    if plan.kind == TransitionKind::Echo {
        echo_throw(&mut out, plan, channels, rate);
    } else if let Some(MixEffect::BeatRoll { cue, beat }) = plan.effect {
        beat_roll(&mut out, cue, beat, channels, rate);
    }
    if let Some(mv) = plan.high_cut {
        ShelfAutomation::new(BiquadKind::HighShelf, mv, false, channels, rate)
            .process(&mut out, channels, 0, 0.0);
    }
    if let Some(mv) = plan.bass_swap {
        ShelfAutomation::new(BiquadKind::LowShelf, mv, false, channels, rate)
            .process(&mut out, channels, 0, 0.0);
    }

    let fader = Fader::new(plan, plan.out_curve);
    let trim = Trim::new(plan);
    let start = plan.incoming_at_ms.min(plan.tail_len_ms) as f64;
    let len = plan.tail_len_ms as f64 - start;
    for (f, frame) in out.chunks_exact_mut(channels).enumerate() {
        let t = f as f64 * 1000.0 / rate as f64;
        if t < start {
            continue;
        }
        let p = if len > 0.0 { (t - start) / len } else { 1.0 };
        let g = fader.gain(p, false) as f32 * trim.at(p);
        for s in frame {
            *s *= g;
        }
    }
    out
}

/// B's side of a transition, applied in place to B's frames from its first
/// played sample on. Stateful; feed it consecutive blocks of any size.
#[derive(Debug, Clone)]
pub struct IncomingShaper {
    channels: usize,
    rate: u32,
    fader: Fader,
    trim: Trim,
    /// Output time (from the tail start) of B's first frame.
    origin_ms: f64,
    overlap_ms: f64,
    gain_db: f64,
    bass: Option<ShelfAutomation>,
    /// Frames processed so far.
    frame: usize,
}

impl IncomingShaper {
    pub fn new(plan: &TransitionPlan, channels: usize, rate: u32) -> Self {
        let channels = channels.max(1);
        let rate = sane_rate(rate);
        let origin_ms = plan.incoming_at_ms.min(plan.tail_len_ms) as f64;
        let bass = plan.bass_swap.map(|mv| {
            let mut s = ShelfAutomation::new(BiquadKind::LowShelf, mv, true, channels, rate);
            s.set_gain(s.gain_db_at(origin_ms));
            s
        });
        let gain_db = if plan.incoming_gain_db.is_finite() {
            (plan.incoming_gain_db as f64).clamp(-24.0, 12.0)
        } else {
            0.0
        };
        Self {
            channels,
            rate,
            fader: Fader::new(plan, plan.in_curve),
            trim: Trim::new(plan),
            origin_ms,
            overlap_ms: plan.tail_len_ms as f64 - origin_ms,
            gain_db,
            bass,
            frame: 0,
        }
    }

    fn elapsed_ms(&self, frame: usize) -> f64 {
        frame as f64 * 1000.0 / self.rate as f64
    }

    /// The overlap and every automation are over: B passes through untouched.
    pub fn is_done(&self) -> bool {
        let t = self.origin_ms + self.elapsed_ms(self.frame);
        t >= self.origin_ms + self.overlap_ms && self.bass.as_ref().is_none_or(|b| t >= b.end_ms())
    }

    /// Shape one block of B (interleaved, `channels` per frame).
    pub fn process(&mut self, samples: &mut [f32]) {
        if self.is_done() {
            self.frame += samples.len() / self.channels;
            return;
        }
        let first = self.frame;
        if let Some(b) = self.bass.as_mut() {
            // ShelfAutomation counts frames on its own timeline: B's frame 0 is at origin_ms.
            b.process(samples, self.channels, first, self.origin_ms);
        }
        for (j, frame) in samples.chunks_exact_mut(self.channels).enumerate() {
            let t = self.elapsed_ms(first + j);
            if t >= self.overlap_ms {
                break;
            }
            let p = if self.overlap_ms > 0.0 {
                t / self.overlap_ms
            } else {
                1.0
            };
            let mut g = self.fader.gain(p, true);
            if self.gain_db != 0.0 {
                g *= 10f64.powf(self.gain_db * (1.0 - p) / 20.0);
            }
            let g = g as f32 * self.trim.at(p);
            for s in frame {
                *s *= g;
            }
        }
        self.frame += samples.len() / self.channels;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{TempoRamp, TransitionKind};

    const RATE: u32 = 44_100;

    fn plan() -> TransitionPlan {
        TransitionPlan {
            kind: TransitionKind::TempoBlend,
            tail_start_ms: 100_000,
            tail_source_ms: 0,
            tail_len_ms: 12_000,
            incoming_at_ms: 4_000,
            incoming_from_ms: 0,
            handover_ms: 8_000,
            out_curve: FadeCurve::Handoff,
            in_curve: FadeCurve::Handoff,
            effect: None,
            tempo: Some(TempoRamp {
                ratio_end: 1.03,
                ramp_ms: 4_000,
            }),
            bass_swap: Some(ShelfMove {
                freq_hz: 100.0,
                from_db: 0.0,
                to_db: -26.0,
                start_ms: 7_500,
                len_ms: 1_000,
            }),
            high_cut: Some(ShelfMove {
                freq_hz: 6_000.0,
                from_db: 0.0,
                to_db: -9.0,
                start_ms: 8_000,
                len_ms: 4_000,
            }),
            incoming_gain_db: -2.0,
            level_trim_db: None,
        }
    }

    #[test]
    fn pickup_cut_holds_both_decks_except_for_edge_declicks() {
        let p = TransitionPlan {
            kind: TransitionKind::Cut,
            tempo: None,
            bass_swap: None,
            high_cut: None,
            incoming_gain_db: 0.,
            tail_source_ms: 2000,
            tail_len_ms: 2000,
            incoming_at_ms: 500,
            handover_ms: 1800,
            ..plan()
        };
        let a = render_tail(&p, &vec![1.; RATE as usize * 2], 1, RATE);
        let mut b = vec![1.; RATE as usize * 2];
        let mut shaper = IncomingShaper::new(&p, 1, RATE);
        for block in b.chunks_mut(257) {
            shaper.process(block);
        }
        assert_eq!(fader_gains(&p, 0.5), (1., 1.));
        assert_eq!(a[RATE as usize], 1.);
        assert!(*a.last().unwrap() < 0.01);
        assert_eq!(b[0], 0.);
        assert_eq!(b[RATE as usize / 10], 1.);
        assert!(shaper.is_done());
    }

    /// Stereo noise-ish signal: a few sines including bass.
    fn music(ms: u32) -> Vec<f32> {
        let frames = ms_to_frames(ms as f64, RATE);
        (0..frames)
            .flat_map(|i| {
                let t = i as f64 / RATE as f64;
                let s = 0.3 * (2.0 * std::f64::consts::PI * 60.0 * t).sin()
                    + 0.2 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()
                    + 0.1 * (2.0 * std::f64::consts::PI * 8_000.0 * t).sin();
                [s as f32, s as f32]
            })
            .collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    #[test]
    fn fade_curves() {
        for c in [FadeCurve::EqualPower, FadeCurve::Linear] {
            assert_eq!(fade_gain(c, 0.0, false), 1.0);
            assert_eq!(fade_gain(c, 1.0, false), 0.0);
            assert_eq!(fade_gain(c, 0.0, true), 0.0);
            assert_eq!(fade_gain(c, 1.0, true), 1.0);
        }
        let a = fade_gain(FadeCurve::EqualPower, 0.5, false);
        let b = fade_gain(FadeCurve::EqualPower, 0.5, true);
        assert!((a * a + b * b - 1.0).abs() < 1e-12, "constant power");
        assert_eq!(fade_gain(FadeCurve::Linear, 0.25, true), 0.25);
    }

    #[test]
    fn tail_has_planned_length_and_fades_out() {
        let p = plan();
        let pcm = music(14_000);
        let out = render_tail(&p, &pcm, 2, RATE);
        assert_eq!(out.len(), ms_to_frames(12_000.0, RATE) * 2);
        assert!(out.iter().all(|s| s.is_finite()));
        // Before the overlap it's still loud; the last 10 ms is (nearly) silent.
        let early = rms(&out[..ms_to_frames(1_000.0, RATE) * 2]);
        let last = rms(&out[out.len() - ms_to_frames(10.0, RATE) * 2..]);
        assert!(early > 0.2, "{early}");
        assert!(last < 0.002, "{last}");
        // The very start is A untouched (no stretch yet, shelves at 0 dB, before the overlap).
        assert_eq!(&out[..64], &pcm[..64]);
    }

    #[test]
    fn short_or_empty_input_is_padded() {
        let p = plan();
        let out = render_tail(&p, &music(500), 2, RATE);
        assert_eq!(out.len(), ms_to_frames(12_000.0, RATE) * 2);
        assert!(out[out.len() / 2..].iter().all(|&s| s == 0.0));
        let out = render_tail(&p, &[], 2, RATE);
        assert_eq!(out.len(), ms_to_frames(12_000.0, RATE) * 2);
        let mut zero = p.clone();
        zero.tail_len_ms = 0;
        zero.incoming_at_ms = 0;
        assert!(render_tail(&zero, &music(500), 2, RATE).is_empty());
    }

    #[test]
    fn bass_swap_cuts_the_outgoing_bass() {
        let mut p = plan();
        p.tempo = None;
        p.high_cut = None;
        p.out_curve = FadeCurve::Linear;
        p.incoming_at_ms = 11_000; // fade only in the last second
                                   // Pure 60 Hz in: after the swap the tail's level drops by ~26 dB.
        let frames = ms_to_frames(13_000.0, RATE);
        let pcm: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let s = (0.5 * (2.0 * std::f64::consts::PI * 60.0 * i as f64 / RATE as f64).sin())
                    as f32;
                [s, s]
            })
            .collect();
        let out = render_tail(&p, &pcm, 2, RATE);
        let seg = |a: f64, b: f64| rms(&out[ms_to_frames(a, RATE) * 2..ms_to_frames(b, RATE) * 2]);
        let before = seg(6_000.0, 7_000.0);
        let after = seg(9_500.0, 10_500.0);
        let drop_db = 20.0 * (after / before).log10();
        assert!(drop_db < -20.0, "drop {drop_db} dB");
    }

    fn shaped(p: &TransitionPlan, input: &[f32], block_frames: usize) -> Vec<f32> {
        let mut s = IncomingShaper::new(p, 2, RATE);
        let mut out = input.to_vec();
        for chunk in out.chunks_mut(block_frames * 2) {
            s.process(chunk);
        }
        out
    }

    #[test]
    fn shared_trim_attenuates_both_decks_on_the_same_output_frame() {
        let mut p = plan();
        p.tempo = None;
        p.tail_source_ms = p.tail_len_ms;
        p.bass_swap = None;
        p.high_cut = None;
        p.incoming_gain_db = 0.;
        p.level_trim_db = Some(vec![0., -4., 0.]);
        let out = render_tail(&p, &vec![1.; 12000], 1, 1000);
        let mut incoming = vec![1.; 8100];
        let mut shaper = IncomingShaper::new(&p, 1, 1000);
        for block in incoming.chunks_mut(73) {
            shaper.process(block);
        }
        let (a, b) = fader_gains(&p, 0.5);
        let trim = 10f64.powf(-4. / 20.);
        assert!((out[8000] as f64 - a * trim).abs() < 1e-6);
        assert!((incoming[4000] as f64 - b * trim).abs() < 1e-6);
        assert_eq!(out[4000], 1.);
        assert_eq!(incoming[8000], 1.);
        let input = music(8500);
        assert_eq!(shaped(&p, &input, 71), shaped(&p, &input, 4096));
    }

    #[test]
    fn shaper_is_block_size_independent() {
        let p = plan();
        let b = music(10_000);
        let reference = shaped(&p, &b, 1);
        for block in [7, 32, 37, 512, 4_096, 100_000] {
            assert_eq!(shaped(&p, &b, block), reference, "block {block}");
        }
        assert!(reference.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn shaper_fades_in_and_then_passes_through() {
        let p = plan();
        let b = music(12_000);
        let out = shaped(&p, &b, 256);
        // Starts silent, and after the overlap (8 s of B) and the swap it is B unchanged.
        assert!(rms(&out[..ms_to_frames(5.0, RATE) * 2]) < 1e-3);
        let tail_from = ms_to_frames(9_000.0, RATE) * 2;
        assert_eq!(&out[tail_from..], &b[tail_from..]);
        // Its bass is cut before the swap (B's side mirrors A's: −26 dB until 7.5 s).
        let mut s = IncomingShaper::new(&p, 2, RATE);
        assert!(!s.is_done());
        let mut buf = b.clone();
        s.process(&mut buf);
        assert!(s.is_done());
    }

    #[test]
    fn overlap_sums_to_roughly_constant_power() {
        // Uncorrelated noise on both sides, plain equal-power fade, no EQ.
        let mut p = plan();
        p.tempo = None;
        p.bass_swap = None;
        p.high_cut = None;
        p.incoming_gain_db = 0.0;
        let mut seed = 1u32;
        let mut noise = |n: usize| -> Vec<f32> {
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
                })
                .collect()
        };
        let a = noise(ms_to_frames(12_000.0, RATE) * 2);
        let b = noise(ms_to_frames(8_000.0, RATE) * 2);
        let tail = render_tail(&p, &a, 2, RATE);
        let inc = shaped(&p, &b, 1_024);
        let off = ms_to_frames(4_000.0, RATE) * 2;
        let mix: Vec<f32> = tail[off..].iter().zip(&inc).map(|(x, y)| x + y).collect();
        let base = rms(&a);
        for k in 0..8 {
            let w = &mix[ms_to_frames(k as f64 * 1_000.0, RATE) * 2
                ..ms_to_frames(k as f64 * 1_000.0 + 1_000.0, RATE) * 2];
            let db = 20.0 * (rms(w) / base).log10();
            assert!(db.abs() < 1.0, "second {k}: {db} dB");
        }
    }

    #[test]
    fn echo_uses_one_beat_and_stays_inside_the_tail() {
        let mut p = plan();
        p.kind = TransitionKind::Echo;
        p.tempo = None;
        p.incoming_at_ms = 0;
        p.handover_ms = 2000;
        p.tail_len_ms = 4000;
        p.tail_source_ms = 4000;
        p.high_cut = None;
        p.bass_swap = None;
        let mut click = vec![0.; RATE as usize * 4];
        click[0] = 1.;
        let offset = RATE as usize / 100;
        click[offset] = 1.;
        let tail = render_tail(&p, &click, 1, RATE);
        assert_eq!(tail.len(), click.len());
        let first = RATE as usize / 2;
        assert!(tail[offset + 1..first + offset].iter().all(|v| *v == 0.));
        assert!(tail[first + offset] > 0.);
        assert!(tail.iter().all(|v| v.is_finite() && v.abs() <= 1.));
    }

    #[test]
    fn echo_releases_a_real_beat_instead_of_leaking_the_next_one() {
        let mut p = plan();
        p.kind = TransitionKind::Echo;
        p.tempo = None;
        p.incoming_at_ms = 0;
        p.handover_ms = 2000;
        p.tail_len_ms = 4000;
        p.tail_source_ms = 4000;
        p.high_cut = None;
        p.bass_swap = None;
        let mut pcm = vec![0.; 4000 * 2];
        pcm[1500 * 2] = 1.;
        pcm[2010 * 2 + 1] = 1.;
        let tail = render_tail(&p, &pcm, 2, 1000);
        assert!(tail[2000 * 2] > 0.2);
        assert!(tail[2500 * 2] > 0.1 && tail[2500 * 2] < tail[2000 * 2]);
        assert!(tail.iter().skip(1).step_by(2).all(|x| *x == 0.));
    }

    #[test]
    fn roll_repeats_the_hit_in_time_without_touching_the_drop_or_other_channel() {
        let mut pcm = vec![0.; 3000 * 2];
        pcm[600 * 2] = 1.;
        pcm[2000 * 2 + 1] = 0.7;
        beat_roll(&mut pcm, 1000, 500, 2, 1000);
        for i in [600, 1100, 1600, 1850] {
            assert_eq!(pcm[i * 2], 1.);
        }
        assert_eq!(pcm[2000 * 2 + 1], 0.7);
        assert_eq!(pcm.iter().filter(|s| **s != 0.).count(), 5);
        let snapshot = pcm.clone();
        beat_roll(&mut pcm, 100, 400, 2, 1000);
        beat_roll(&mut pcm, 2800, 400, 2, 1000);
        assert_eq!(pcm, snapshot);
    }

    #[test]
    fn cuts_and_sustained_layers_keep_power_and_rejoin_the_original_handoff() {
        let mut p = plan();
        p.incoming_gain_db = 0.;
        let baseline = fader_gains(&p, 0.5);
        let audio = music(8500);
        for effect in [
            MixEffect::BeatCut {
                cue: 6000,
                beat: 500,
            },
            MixEffect::LongLayer {
                cue: 4500,
                retreat: 6500,
            },
        ] {
            p.effect = Some(effect);
            let gains = |ms: u32| fader_gains(&p, ms as f64 / 8000.);
            if matches!(effect, MixEffect::BeatCut { .. }) {
                assert!(gains(2250).1 > 0.8 && gains(2750).1 < 0.2 && gains(3250).1 > 0.8);
            } else {
                assert!(gains(550).1 > 0.5 && gains(2000).1 > 0.5);
            }
            for ms in 0..8000 {
                let (a, b) = gains(ms);
                assert!((a * a + b * b - 1.).abs() < 1e-6);
                assert!((b - gains(ms + 1).1).abs() < 0.05);
            }
            assert_eq!(gains(4000), baseline);
            assert_eq!(shaped(&p, &audio, 67), shaped(&p, &audio, 2048));
        }
    }

    #[test]
    fn entrance_lifts_the_first_bar_but_preserves_the_handoff_and_power() {
        let mut p = plan();
        let original = Handoff::new(&p, p.in_curve).unwrap();
        for effect in [
            MixEffect::Layer { cue: 5000 },
            MixEffect::Tease {
                cue: 5000,
                retreat: 6500,
            },
        ] {
            p.effect = Some(effect);
            let changed = Handoff::new(&p, p.in_curve).unwrap();
            assert!(changed.progress(0.125) > 2. * original.progress(0.125));
            assert_eq!(changed.progress(0.), 0.);
            assert!((changed.progress(0.5) - original.progress(0.5)).abs() <= f64::EPSILON);
            assert_eq!(changed.progress(1.), 1.);
            if matches!(effect, MixEffect::Tease { .. }) {
                assert!(changed.progress(0.3125) < changed.progress(0.125) / 4.);
            }
            let mut previous = 0.;
            for i in 0..=8000 {
                let x = changed.progress(i as f64 / 8000.);
                assert!((x - previous).abs() < 0.002);
                let a = fade_gain(p.out_curve, x, false);
                let b = fade_gain(p.in_curve, x, true);
                assert!((a * a + b * b - 1.).abs() < 1e-6);
                previous = x;
            }
            let audio = music(5000);
            assert_eq!(shaped(&p, &audio, 71), shaped(&p, &audio, 2048));
        }
        p.effect = Some(MixEffect::Tease {
            cue: 3000,
            retreat: 2000,
        });
        assert!(Handoff::new(&p, p.in_curve).unwrap().entrance.is_none());
    }

    #[test]
    fn stereo_echo_alternates_after_the_throw_and_preserves_the_mono_sum() {
        let mut p = plan();
        p.kind = TransitionKind::Echo;
        p.incoming_at_ms = 0;
        p.handover_ms = 2000;
        p.tail_len_ms = 4000;
        let mut pcm = vec![0.; 8000];
        pcm[3200] = 0.4;
        pcm[3201] = 0.4;
        let mut ordinary = pcm.clone();
        echo_throw(&mut ordinary, &p, 2, 1000);
        p.effect = Some(MixEffect::PingPong);
        echo_throw(&mut pcm, &p, 2, 1000);
        assert_eq!(ordinary[..4000], pcm[..4000]);
        assert!(pcm[4200] > pcm[4201] && pcm[5200] < pcm[5201] && pcm[6200] > pcm[6201]);
        for (a, b) in pcm.chunks_exact(2).zip(ordinary.chunks_exact(2)) {
            assert!((a[0] + a[1] - b[0] - b[1]).abs() < 1e-6);
        }
        let mut mono = vec![0.3; 4000];
        let mut reference = mono.clone();
        echo_throw(&mut mono, &p, 1, 1000);
        p.effect = None;
        echo_throw(&mut reference, &p, 1, 1000);
        assert_eq!(mono, reference);
    }

    #[test]
    fn equal_power_blends_keep_the_original_full_length_fade() {
        let mut p = plan();
        p.in_curve = FadeCurve::EqualPower;
        p.out_curve = FadeCurve::EqualPower;
        p.tempo = None;
        p.high_cut = None;
        p.bass_swap = None;
        p.incoming_gain_db = 0.;
        let input = vec![1.; 12_000];
        let a = render_tail(&p, &input, 1, 1000);
        let mut b = input.clone();
        IncomingShaper::new(&p, 1, 1000).process(&mut b);
        for t in (0..8000).step_by(100) {
            let progress = t as f64 / 8000.;
            assert_eq!(
                a[t + 4000],
                fade_gain(FadeCurve::EqualPower, progress, false) as f32
            );
            assert_eq!(
                b[t],
                fade_gain(FadeCurve::EqualPower, progress, true) as f32
            );
        }
    }

    #[test]
    fn an_early_vocal_moves_the_gradual_fade_without_a_jump() {
        let mut p = plan();
        p.handover_ms = 6000;
        let h = Handoff::new(&p, FadeCurve::EqualPower).unwrap();
        assert_eq!(h.progress(0.), 0.);
        assert_eq!(h.progress(0.125), 0.25);
        assert_eq!(h.progress(0.25), 0.5);
        assert_eq!(h.progress(0.625), 0.75);
        assert_eq!(h.progress(1.), 1.);
        p.kind = TransitionKind::Fade;
        assert!(Handoff::new(&p, FadeCurve::EqualPower).is_none());
    }

    #[test]
    fn drop_swap_changes_lead_at_the_cue_and_plain_fades_stay_plain() {
        let mut p = plan();
        p.kind = TransitionKind::DropSwap;
        let h = Handoff::new(&p, p.out_curve).unwrap();
        assert!(h.progress(0.25) < 0.15);
        assert!(h.progress(0.45) > 0.35 && h.progress(0.45) < 0.60);
        assert!(h.progress(0.50) > 0.65 && h.progress(0.50) < 0.80);
        for n in 0..=100 {
            let at = h.progress(n as f64 / 100.);
            let a = fade_gain(p.out_curve, at, false);
            let b = fade_gain(p.in_curve, at, true);
            assert!((a * a + b * b - 1.).abs() < 1e-6);
        }
        p.kind = TransitionKind::Fade;
        assert!(Handoff::new(&p, p.out_curve).is_none());
    }
}
