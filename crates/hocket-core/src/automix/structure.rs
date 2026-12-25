//! Bounded, sample-rate independent features for planning. The neural voice
//! detector has ~3 s resolution. Keep 100 ms dynamics as well so a short
//! pickup, bass exit or exposed word doesn't get averaged into the chorus.
use crate::api::{AnalysisRecord, BandEnvelope, Ending, Ms, VocalCurve};
#[cfg(feature = "automix-analysis")]
use crate::api::{Phrase, Section};

pub const HOP: Ms = 100;
const FLOOR: i32 = -80;
#[cfg(feature = "automix-analysis")]
const MAX_PHRASES: usize = 512;

#[derive(Clone, Copy, Default)]
struct Frame {
    bass: i32,
    mid: i32,
    air: i32,
    width: i32,
}

impl Frame {
    fn level(self) -> i32 {
        self.bass.max(self.mid).max(self.air)
    }
}

/// Two cascaded one-poles separate the low end from the rest. Keep the
/// stereo difference for distinguishing centred and diffuse vocal energy.
pub struct Meter {
    rate: u32,
    n: u32,
    phase: u32,
    low: f32,
    bass: f32,
    smooth: f32,
    alpha: f32,
    beta: f32,
    power: [f64; 4],
    frames: Vec<Frame>,
}

impl Meter {
    pub fn new(rate: u32) -> Self {
        let rate = rate.max(1);
        let pole = |hz: f32| 1.0 - (-std::f32::consts::TAU * hz / rate as f32).exp();
        Self {
            rate,
            n: 0,
            phase: 0,
            low: 0.,
            bass: 0.,
            smooth: 0.,
            alpha: pole(155.),
            beta: pole(3500.),
            power: [0.; 4],
            frames: Vec::new(),
        }
    }

    pub fn push(&mut self, pcm: &[f32], channels: usize) {
        for frame in pcm.chunks_exact(channels.max(1)) {
            let l = frame[0];
            let r = frame.get(1).copied().unwrap_or(l);
            let x = (l + r) * 0.5;
            self.low += self.alpha * (x - self.low);
            self.bass += self.alpha * (self.low - self.bass);
            self.smooth += self.beta * (x - self.smooth);
            let mid = self.smooth - self.low;
            let air = x - self.smooth;
            let side = (l - r) * 0.5;
            self.power[0] += f64::from(self.bass * self.bass);
            self.power[1] += f64::from(mid * mid);
            self.power[2] += f64::from(air * air);
            self.power[3] += f64::from(side * side);
            self.n += 1;
            self.phase += 10;
            if self.phase >= self.rate {
                self.phase -= self.rate;
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        if self.n == 0 {
            return;
        }
        let [bass, mid, air, side] = self.power.map(|p| {
            (10. * (p / f64::from(self.n)).log10())
                .round()
                .clamp(-80., 6.) as i32
        });
        self.frames.push(Frame {
            bass,
            mid,
            air,
            width: side - mid,
        });
        self.n = 0;
        self.power = [0.; 4];
    }

    /// Only persist the edge envelopes and one summary per musical phrase.
    #[cfg(feature = "automix-analysis")]
    pub fn finish(mut self, r: &mut AnalysisRecord) {
        self.flush();
        let start = self.frames.len().saturating_sub(600);
        r.head_bands = envelope(&self.frames[..self.frames.len().min(600)], 0);
        r.tail_bands = envelope(&self.frames[start..], start as Ms * HOP);
        describe(r, &self.frames);
    }
}

fn envelope(frames: &[Frame], start_ms: Ms) -> BandEnvelope {
    let mut b = BandEnvelope {
        start_ms,
        ..Default::default()
    };
    for f in frames {
        b.bass.push(f.bass);
        b.mid.push(f.mid);
        b.air.push(f.air);
        b.width.push(f.width);
    }
    b
}

pub fn edge(pcm: &[f32], channels: usize, rate: u32, start: Ms) -> BandEnvelope {
    let mut meter = Meter::new(rate);
    meter.push(pcm, channels);
    meter.flush();
    envelope(&meter.frames, start)
}

impl BandEnvelope {
    fn frame(&self, time: Ms) -> Option<Frame> {
        let i = (time.checked_sub(self.start_ms)? / HOP) as usize;
        Some(Frame {
            bass: *self.bass.get(i)?,
            mid: *self.mid.get(i)?,
            air: *self.air.get(i)?,
            width: *self.width.get(i)?,
        })
    }

    pub fn bands(&self, time: Ms) -> Option<[i32; 3]> {
        self.frame(time).map(|f| [f.bass, f.mid, f.air])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VoiceRole {
    Quiet,
    Chop,
    Background,
    Lead,
    Speech,
    Sustained,
}

impl VoiceRole {
    pub fn weight(self) -> f32 {
        match self {
            Self::Quiet => 0.,
            Self::Chop => 0.3,
            Self::Background => 0.45,
            Self::Lead | Self::Speech | Self::Sustained => 1.,
        }
    }
}

/// These are masking-risk estimates, not isolated stems or transcriptions.
pub fn voice_role(b: &BandEnvelope, v: &VocalCurve, t: Ms) -> VoiceRole {
    let Some(i) = t
        .checked_sub(v.start_ms)
        .and_then(|d| d.checked_div(v.hop_ms))
    else {
        return VoiceRole::Quiet;
    };
    let confidence = v.voice.get(i as usize).copied().unwrap_or_default();
    if confidence < 0.5 {
        return VoiceRole::Quiet;
    }
    let Some(f) = b.frame(t) else {
        return VoiceRole::Lead;
    };
    if f.mid < -44 {
        return VoiceRole::Quiet;
    }
    let mut run = 1;
    let mut quiet_bass = f.bass < f.mid - 12;
    let mut range = (f.mid, f.mid);
    for step in [-(HOP as i32), HOP as i32] {
        for n in 1..=5 {
            let Some(other) = t.checked_add_signed(step * n).and_then(|p| b.frame(p)) else {
                break;
            };
            if other.mid < (f.mid - 12).max(-44) {
                break;
            }
            run += 1;
            range = (range.0.min(other.mid), range.1.max(other.mid));
            quiet_bass &= other.bass < other.mid - 12;
        }
    }
    if run <= 3 && confidence < 0.85 {
        VoiceRole::Chop
    } else if f.width > -5 && confidence < 0.8 {
        VoiceRole::Background
    } else if quiet_bass && run >= 5 && range.1 - range.0 <= 4 {
        VoiceRole::Sustained
    } else if quiet_bass && f.width < -10 && range.1 - range.0 >= 7 {
        VoiceRole::Speech
    } else {
        VoiceRole::Lead
    }
}

/// Locate the last substantial sound independently of encoder padding,
/// residual noise and a quiet reverb tail. Playback still keeps that tail.
pub fn ending(r: &AnalysisRecord) -> Ending {
    let b = &r.tail_bands;
    let end = r.audible_end_ms;
    let recent = |i: u32| end.checked_sub(i * HOP + 50).and_then(|t| b.frame(t));
    let peak = (0..100)
        .filter_map(recent)
        .map(Frame::level)
        .max()
        .unwrap_or(FLOOR);
    if peak < -45 {
        return Ending::Ambient;
    }
    let threshold = (peak - 22).max(-50);
    let Some(last) = (0..60).find(|&i| recent(i).is_some_and(|f| f.level() >= threshold)) else {
        return Ending::Fade;
    };
    let t = end.saturating_sub(last * HOP + 50);
    let tail = |i| recent(last + i);
    let voice = (0..8)
        .filter(|&i| voice_role(b, &r.tail_vocals, t.saturating_sub(i * HOP)).weight() >= 0.9)
        .count();
    let exposed = (0..8)
        .filter_map(tail)
        .filter(|f| f.mid > threshold && f.bass < f.mid - 12)
        .count();
    let bass_before = (8..50).filter_map(tail).any(|f| f.bass > peak - 9);
    // A faint vocal wash under a dying reverb is a fade, not a solo tag.
    let clear = (0..5)
        .filter_map(recent)
        .any(|f| f.mid >= (peak - 15).max(-32));
    if clear && voice >= 3 && exposed >= 3 && bass_before {
        return Ending::Vocal;
    }
    let hot = (0..4).filter_map(tail).any(|f| f.level() >= peak - 8);
    if last <= 2 && hot {
        return Ending::Stop;
    }
    // A final accent separated from what precedes it and followed by decay.
    for i in 1..25 {
        if tail(i).is_some_and(|f| f.level() >= peak - 6)
            && (i + 1..=i + 3)
                .filter_map(tail)
                .all(|f| f.level() < peak - 13)
            && (0..i).filter_map(tail).all(|f| f.level() < peak - 8)
        {
            return Ending::Hit;
        }
    }
    if last >= 12 || (0..10).filter_map(tail).all(|f| f.level() < peak - 12) {
        Ending::Fade
    } else if !bass_before {
        Ending::Ambient
    } else {
        Ending::Outro
    }
}

#[cfg(feature = "automix-analysis")]
fn describe(r: &mut AnalysisRecord, frames: &[Frame]) {
    r.ending = ending(r);
    let at = |ms: Ms| ((ms / HOP) as usize).min(frames.len());
    // Each bar's fingerprint combines instrumentation and dynamics with
    // the relative energy of its four quarters. Use a noise floor relative
    // to the track so mastered level doesn't determine the labels.
    let reference = r.integrated_lufs.unwrap_or(-14.) as i32;
    let fingerprint = |samples: &[Frame]| {
        let mut sums = [0; 8];
        for (i, f) in samples.iter().enumerate() {
            let db = |x: i32| (x - reference).clamp(-35, 16);
            sums[0] += db(f.bass);
            sums[1] += db(f.mid);
            sums[2] += db(f.air);
            sums[3] += db(f.level());
            sums[4 + i * 4 / samples.len()] += 4 * db(f.level());
        }
        sums.map(|s| s / samples.len().max(1) as i32)
    };
    if frames.is_empty() {
        return;
    }
    let avg = fingerprint(frames);
    // Measured bass and brightness plus pulse rate, independent of playback gain.
    let tempo = r.bpm.unwrap_or(110.).clamp(70., 170.) as i32;
    r.energy = Some((117 + avg[0] * 2 + avg[2] * 2 + (tempo - 110) / 3).clamp(0, 100) as u32);
    if r.downbeats_ms.len() < 5 || r.beat_confidence < 0.5 {
        return;
    }
    let bars: Vec<_> = r
        .downbeats_ms
        .windows(2)
        .take(4 * MAX_PHRASES)
        .map(|w| fingerprint(&frames[at(w[0]).min(at(w[1]))..at(w[1])]))
        .collect();
    let distance =
        |a: &[i32; 8], b: &[i32; 8]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<i32>();
    // Pick the four-bar phase with the strongest recurring changes. Recover
    // locally at unusually strong boundaries such as an extra pickup bar.
    let novelty: Vec<_> = std::iter::once(0)
        .chain(bars.windows(2).map(|w| distance(&w[0], &w[1])))
        .collect();
    let phase = (0..4)
        .max_by_key(|&i| {
            (
                novelty
                    .iter()
                    .skip(i)
                    .step_by(4)
                    .map(|x| (*x).min(100))
                    .sum::<i32>(),
                4 - i,
            )
        })
        .unwrap();
    let mut starts = vec![0];
    for (i, &change) in novelty.iter().enumerate().skip(1) {
        if (i % 4 == phase || change >= 100) && i - starts[starts.len() - 1] >= 2 {
            starts.push(i);
        }
    }
    let mut phrases = Vec::new();
    for (n, &i) in starts.iter().take(MAX_PHRASES).enumerate() {
        let j = starts.get(n + 1).copied().unwrap_or(bars.len());
        let mean = |k: usize| bars[i..j].iter().map(|x| x[k]).sum::<i32>() / (j - i) as i32;
        let level = mean(3);
        // A repeated high-energy pattern a non-adjacent phrase away.
        let repeats = j - i >= 3
            && starts.iter().any(|&k| {
                k.abs_diff(i) >= 8
                    && k + 3 <= bars.len()
                    && (0..3)
                        .map(|m| distance(&bars[i + m], &bars[k + m]))
                        .sum::<i32>()
                        <= 30
            });
        let role = if i == 0 {
            Section::Intro
        } else if mean(0) - bars[i - 1][0] >= 8 && level >= avg[3] {
            Section::Drop
        } else if bars[j - 1][3] - bars[i][3] >= 5 && j - i >= 3 {
            Section::Build
        } else if n + 1 == starts.len() && level <= avg[3] - 3 {
            Section::Outro
        } else if level < avg[3] - 4 || mean(0) < avg[0] - 7 {
            Section::Breakdown
        } else if repeats && level >= avg[3] {
            Section::Chorus
        } else {
            Section::Verse
        };
        phrases.push(Phrase {
            start_ms: r.downbeats_ms[i],
            role,
        });
    }
    r.phrases = phrases;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_ignore_decoder_chunking() {
        let pcm: Vec<_> = (0..44_100).map(|n| (n as f32 * 0.01).sin() * 0.4).collect();
        let mut m = Meter::new(44_100);
        for s in pcm.chunks(317) {
            m.push(s, 1);
        }
        m.flush();
        let b = edge(&pcm, 1, 44_100, 0);
        assert_eq!(b, envelope(&m.frames, 0));
        assert_eq!(b.mid.len(), 10);
        assert!(b.bass[1] > b.air[1] + 20);
    }

    #[test]
    fn exposed_voice_after_bass_exit_is_not_a_fade() {
        let mut r = AnalysisRecord {
            audible_end_ms: 10_000,
            ..Default::default()
        };
        r.tail_vocals = VocalCurve {
            start_ms: 9000,
            hop_ms: HOP,
            voice: vec![0.95; 10],
        };
        let mut frames = vec![
            Frame {
                bass: -10,
                mid: -15,
                air: -24,
                width: -14
            };
            100
        ];
        for f in &mut frames[90..] {
            f.bass = -49;
        }
        r.tail_bands = envelope(&frames, 0);
        assert_eq!(ending(&r), Ending::Vocal);
        assert_eq!(
            voice_role(&r.tail_bands, &r.tail_vocals, 9600),
            VoiceRole::Sustained
        );
        r.tail_vocals = Default::default();
        assert_eq!(ending(&r), Ending::Stop);
        for (i, f) in frames[60..].iter_mut().enumerate() {
            f.mid -= i as i32;
            f.bass -= i as i32;
            f.air -= i as i32;
        }
        // The singing detector holds its result over a whole patch.
        // A quiet decay must not turn into a protected vocal.
        r.tail_vocals = VocalCurve {
            start_ms: 7000,
            hop_ms: HOP,
            voice: vec![0.95; 30],
        };
        r.tail_bands = envelope(&frames, 0);
        assert_eq!(ending(&r), Ending::Fade);
    }

    #[test]
    fn separated_last_accent_is_protected() {
        let mut frames = vec![
            Frame {
                bass: -40,
                mid: -40,
                air: -44,
                width: -10
            };
            100
        ];
        frames[91].bass = -8;
        frames[92].bass = -22;
        frames[93].bass = -26;
        let r = AnalysisRecord {
            audible_end_ms: 10_000,
            tail_bands: envelope(&frames, 0),
            ..Default::default()
        };
        assert_eq!(ending(&r), Ending::Hit);
    }

    #[cfg(feature = "automix-analysis")]
    #[test]
    fn phrases_find_recurrent_loud_sections_and_bass_returns() {
        let mut r = AnalysisRecord {
            downbeats_ms: (0..=24).map(|i| i * 2000).collect(),
            beat_confidence: 0.95,
            integrated_lufs: Some(-12.),
            ..Default::default()
        };
        let frames: Vec<_> = (0..480)
            .map(|i| {
                let quiet = i / 80 % 2 == 0;
                Frame {
                    bass: if quiet { -38 } else { -12 },
                    mid: if quiet { -25 } else { -12 },
                    air: -25,
                    width: -10,
                }
            })
            .collect();
        describe(&mut r, &frames);
        assert_eq!(r.phrases[0].role, Section::Intro);
        assert!(r
            .phrases
            .iter()
            .any(|p| p.start_ms == 8000 && p.role == Section::Drop));
        assert!(r.phrases.iter().any(|p| p.role == Section::Breakdown));
    }
}
