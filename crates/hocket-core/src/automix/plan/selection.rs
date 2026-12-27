//! Compare a bounded set of transitions using the analysis records alone.
//! The audio thread never has to decode or audition a candidate.
use super::*;
use crate::api::{Ending, MixEffect, Section};
use crate::automix::structure::{voice_role, HOP};

#[derive(Clone, Debug, serde::Serialize)]
pub struct Candidate {
    pub plan: TransitionPlan,
    pub score: f32,
    pub reason: &'static str,
    pub voice_conflict_ms: Ms,
    pub cut_ms: Ms,
    pub skipped_ms: Ms,
    pub phrase_match: bool,
}

fn protected(a: &AnalysisRecord) -> bool {
    matches!(a.ending, Ending::Hit | Ending::Vocal)
}

fn matched(p: &TransitionPlan) -> bool {
    matches!(
        p.kind,
        TransitionKind::Blend | TransitionKind::TempoBlend | TransitionKind::DropSwap
    )
}

fn allows_effects(style: MixStyle) -> bool {
    matches!(style, MixStyle::Seamless | MixStyle::Dj)
}

fn boundary(r: &AnalysisRecord, t: Ms) -> bool {
    r.phrases.iter().any(|p| p.start_ms.abs_diff(t) <= 80)
}

/// Leave a small de-click at the join. Use existing silence to coast to
/// the next bar (or beat) when it fits. Never synthesise missing padding.
fn cut(input: &PlanInput<'_>, a: &AnalysisRecord, grid: Option<&Grid>) -> TransitionPlan {
    let end = input.a.audible_end();
    let mut join = end;
    if let Some(g) = grid {
        if let Some(&d) = a.downbeats_ms.iter().rev().find(|&&d| d <= end) {
            let bar = g.bar_ms.round() as Ms;
            let beat = bar / g.beats_per_bar.max(1);
            for step in [bar, beat] {
                if step == 0 || end - d > bar.saturating_mul(2) {
                    continue;
                }
                let next = d.saturating_add((end - d).div_ceil(step).saturating_mul(step));
                if next - end <= 750 && next.saturating_add(12) <= input.a.duration_ms {
                    join = next;
                    break;
                }
            }
        }
    }
    let start = input
        .fixed_tail_start_ms
        .unwrap_or_else(|| end.saturating_sub(850))
        .min(input.a.duration_ms);
    let overlap = fit_overlap(input, 12);
    let len = join
        .saturating_add(overlap)
        .min(input.a.duration_ms)
        .saturating_sub(start);
    let mut p = fade_at(input, start, len);
    p.incoming_at_ms = len.saturating_sub(overlap);
    p.handover_ms = p.incoming_at_ms + (len - p.incoming_at_ms) / 2;
    p.kind = TransitionKind::Cut;
    p
}

fn relative_loudness(r: &AnalysisRecord, curve: &LoudnessCurve, t: Ms) -> Option<f32> {
    let local = crate::automix::loudness::curve_at(curve, t)?;
    Some((local - r.integrated_lufs?).clamp(-18., 8.))
}

/// Keep the first sung phrase on B in front, even if A has a later echo
/// or ad-lib. Look for continuous activity above the room/reverb floor.
#[derive(Default)]
struct VocalWindow {
    run_a: Ms,
    run_b: Ms,
    end_a: Option<Ms>,
    start_b: Option<Ms>,
}

impl VocalWindow {
    fn observe(&mut self, t: Ms, outgoing: bool, incoming: bool) {
        if self.start_b.is_some() {
            return;
        }
        self.run_a = if outgoing { self.run_a + HOP } else { 0 };
        self.run_b = if incoming { self.run_b + HOP } else { 0 };
        if self.run_a >= 300 {
            self.end_a = Some(t + HOP);
        }
        if self.run_b >= 300 {
            self.start_b = Some(t + HOP - self.run_b);
        }
    }

    fn cue(&self, p: &TransitionPlan, downbeats: &[Ms]) -> Option<Ms> {
        let hand = p.handover_ms;
        let lo = self
            .end_a
            .unwrap_or(p.incoming_at_ms)
            .max(p.incoming_at_ms + 300);
        let hi = self
            .start_b
            .unwrap_or(p.tail_len_ms)
            .min(p.tail_len_ms.saturating_sub(300));
        // Keep small pickups on beat. Where both lines meet within a
        // syllable, centre the change of lead between them.
        if lo > hi || (hand.saturating_add(1000) >= lo && hand <= hi.saturating_add(300)) {
            return None;
        }
        if hi - lo < 400 {
            return Some(lo + (hi - lo) / 2);
        }
        let safe = lo + 100..=hi - 200;
        let beat = downbeats
            .iter()
            .filter_map(|d| {
                p.incoming_at_ms
                    .checked_add(d.checked_sub(p.incoming_from_ms)?)
            })
            .filter(|t| safe.contains(t))
            .min_by_key(|t| t.abs_diff(hand));
        Some(beat.unwrap_or_else(|| hand.clamp(*safe.start(), *safe.end())))
    }
}

fn score(
    input: &PlanInput<'_>,
    performance: MixStyle,
    a: &AnalysisRecord,
    b: &AnalysisRecord,
    mut p: TransitionPlan,
) -> Candidate {
    let style = input.settings.style;
    let length = p.tail_len_ms - p.incoming_at_ms;
    let cut_ms = cut_from_a(&p, input.a.audible_end());
    let skipped_ms = p.incoming_from_ms.saturating_sub(input.b.audible_start());
    let source_at = move |t: Ms| {
        p.tail_start_ms
            .saturating_add(source_ms(p.tempo.as_ref(), t as f64).round() as Ms)
    };
    let start = source_at(p.incoming_at_ms);
    let phrase_match = boundary(a, start) && boundary(b, p.incoming_from_ms);
    let result = |plan, score, reason, voice_conflict_ms| Candidate {
        plan,
        score,
        reason,
        voice_conflict_ms,
        cut_ms,
        skipped_ms,
        phrase_match,
    };
    if p.kind == TransitionKind::Cut {
        let reason = match a.ending {
            Ending::Vocal => "Preserve the exposed closing vocal",
            Ending::Hit => "Let the final hit decay",
            Ending::Stop => "Keep the abrupt ending on the beat",
            _ => "Keep the two phrases separate",
        };
        return result(
            p,
            if protected(a) {
                100.
            } else if a.ending == Ending::Stop {
                5.
            } else if style == MixStyle::Natural {
                3.2
            } else {
                1.5
            },
            reason,
            0,
        );
    }
    let blend = matched(&p);
    let echo = p.kind == TransitionKind::Echo;
    let shaped = (blend || echo) && allows_effects(style);
    let mut risk = 0.;
    let mut bass_both = 0;
    let mut mids_both = 0;
    let mut air_both = 0;
    let mut bass_entry = None;
    let mut bass_a = 0;
    let mut bass_b = 0;
    let mut last_voice = None;
    let mut first_voice = None;
    let mut vocals = VocalWindow::default();
    let mut samples = 0;
    for t in (p.incoming_at_ms..p.tail_len_ms).step_by(HOP as usize) {
        let at = source_at(t);
        let bt = p.incoming_position_at(t);
        let va = voice_role(&a.tail_bands, &a.tail_vocals, at).weight();
        let vb = voice_role(&b.head_bands, &b.head_vocals, bt).weight();
        if va >= 0.9 {
            last_voice = Some(t);
        }
        if vb >= 0.9 {
            first_voice.get_or_insert(t);
        }
        risk += va * vb;
        if let (Some(x), Some(y)) = (a.tail_bands.bands(at), b.head_bands.bands(bt)) {
            vocals.observe(
                t,
                x[1] >= -35 && voiced(&a.tail_vocals, at),
                y[1] >= -35 && voiced(&b.head_vocals, bt),
            );
            samples += 1;
            let active = |v: [i32; 3]| v[0] > -42 && v[0] >= v[1] - 8;
            bass_a += i32::from(active(x));
            if active(y) {
                bass_b += 1;
                bass_entry.get_or_insert(t);
                bass_both += i32::from(active(x));
            }
            mids_both += i32::from(x[1] > -24 && y[1] > -24);
            air_both += i32::from(x[2] > -36 && y[2] > -36);
        }
    }
    let conflict = (risk * HOP as f32).round() as Ms;
    let span = VoiceSpan {
        a_last: last_voice,
        b_first: first_voice,
    };
    let mut reason = if blend {
        "Blend on matching beats"
    } else {
        "Crossfade through the quieter passage"
    };
    let mut value = if blend && shaped {
        9.
    } else if blend {
        7.
    } else {
        4.8
    };
    if phrase_match {
        value += 2.;
        reason = "Align two phrase boundaries";
    }
    if blend {
        if span.is_clean() {
            let h = clean_handover(&p, span, &b.downbeats_ms);
            move_handover(&mut p, h);
            if last_voice.is_some() && first_voice.is_some() {
                reason = "Hand over between vocal phrases";
            }
        } else if !shaped || conflict > 300 {
            shape_clash(&mut p);
        }
        // The midpoint comes from the aligned bars. The end may include
        // extra reverb, so reward only the aligned part of the blend.
        let aligned = length.min(2 * (p.handover_ms - p.incoming_at_ms));
        value += (aligned as f32 / 8000.).min(2.5)
            * match style {
                MixStyle::Dj => 2.2,
                MixStyle::Seamless => 1.5,
                MixStyle::Natural | MixStyle::Subtle => 0.85,
            };
        value -= 20. * p.tempo.map_or(0., |t| (t.ratio_end - 1.).abs());
    }
    // Don't wait for the last seconds of reverb before bringing B in.
    // A natural decay may need several seconds of overlap even in Natural.
    let fading = matches!(a.ending, Ending::Fade | Ending::Ambient);
    if fading {
        let entry = relative_loudness(a, &a.tail, start).unwrap_or(0.);
        value += if shaped {
            1.5 - (entry + 1.).abs() * 0.16
        } else {
            1.5 - (entry + 4.).abs() * 0.32
        };
        if entry < -12. {
            value -= 4.;
        }
    }
    if let Some(phrase) = a.phrases.iter().rev().find(|s| s.start_ms <= start) {
        match phrase.role {
            Section::Build => value -= 3.,
            Section::Chorus if !phrase_match => value -= 1.,
            Section::Outro | Section::Breakdown if conflict == 0 => value += 1.,
            _ => {}
        }
    }
    if harmony(a, b) == Harmony::Clash {
        value -= (length as f32 / 2000.).min(if echo { 1. } else { 5. });
    }
    value -= (conflict as f32 / 450.).min(12.);
    value -= (cut_ms as f32 + skipped_ms as f32)
        / match style {
            MixStyle::Dj if shaped => 6500.,
            MixStyle::Seamless if shaped => 3800.,
            MixStyle::Dj => 3400.,
            _ => 1500.,
        };
    if style == MixStyle::Natural {
        value += 2.5 - length as f32 / if fading { 2300. } else { 1300. };
        if p.tempo.is_some() {
            value -= 3.;
        }
    }
    if blend && (shaped || style == MixStyle::Subtle) && conflict <= 300 {
        if let Some(h) = vocals.cue(&p, &b.downbeats_ms) {
            move_handover(&mut p, h);
            reason = "Give the opening vocal room";
        }
    }
    if blend && shaped && conflict <= 300 {
        if let Some(h) = dynamics::lead(&p, a, b) {
            move_handover(&mut p, h);
            reason = "Bring up the new track as the old one fades";
        }
    }
    if let (Some(x), Some(y)) = (
        relative_loudness(a, &a.tail, source_at(p.handover_ms)),
        relative_loudness(b, &b.head, p.incoming_position_at(p.handover_ms)),
    ) {
        value -= (x - y).abs().min(12.) * 0.13;
        // Don't undo ReplayGain, boost noise in quiet intros or amplify peaks.
        if length >= 1500 {
            p.incoming_gain_db = ((x - y) * 0.35).clamp(-3., 0.);
        }
    }
    if samples > 0 && length >= 1500 {
        let collision = bass_both as f32 / samples as f32;
        value -= collision * if blend { 0.6 } else { 1.8 };
        if collision < 0.05 && !(shaped && bass_a * 12 >= samples && bass_b * 12 >= samples) {
            p.bass_swap = None;
        } else {
            let entry = bass_entry.unwrap_or(p.incoming_at_ms);
            let end = p
                .bass_swap
                .map_or(p.handover_ms, |s| s.start_ms + s.len_ms)
                .max(entry)
                .min(p.tail_len_ms);
            let len = p
                .bass_swap
                .map_or(700, |s| s.len_ms)
                .min(end - p.incoming_at_ms);
            p.bass_swap = Some(ShelfMove {
                freq_hz: BASS_SWAP_HZ,
                from_db: 0.,
                to_db: -8. - 14. * collision,
                start_ms: end - len,
                len_ms: len,
            });
        }
        if let Some(c) = p.high_cut.as_mut() {
            if air_both * 4 < samples && span.is_clean() {
                c.to_db = -4.;
            }
            if mids_both * 2 > samples && first_voice.is_some() {
                c.freq_hz = 2200.;
            }
        } else if mids_both * 2 > samples && (first_voice.is_some() || performance == MixStyle::Dj)
        {
            p.high_cut = Some(ShelfMove {
                freq_hz: 1800.,
                from_db: 0.,
                to_db: -10.,
                start_ms: p.incoming_at_ms,
                len_ms: length / 2,
            });
            reason = "Filter the outgoing midrange";
        }
    }
    if shaped && blend && conflict < 500 {
        if let Some(drop) = b.phrases.iter().find(|s| {
            s.role == Section::Drop
                && s.start_ms > p.incoming_from_ms
                && (length / 4..=length * 3 / 4).contains(&(s.start_ms - p.incoming_from_ms))
        }) {
            let h = p.incoming_at_ms + drop.start_ms - p.incoming_from_ms;
            if bass_b > 0 && last_voice.is_none_or(|t| t <= h) {
                move_handover(&mut p, h);
                p.kind = TransitionKind::DropSwap;
                reason = "Exchange bass at the incoming drop";
                value += if style == MixStyle::Dj { 4. } else { 2. };
            }
        }
    }
    if echo {
        value += if conflict == 0 {
            if style == MixStyle::Dj {
                4.
            } else {
                2.2
            }
        } else {
            -2.
        };
        reason = "Repeat the last beat into the new tempo";
        p.high_cut = Some(ShelfMove {
            freq_hz: 2200.,
            from_db: 0.,
            to_db: -18.,
            start_ms: p.handover_ms.saturating_sub(length / 8),
            len_ms: length / 3,
        });
    }
    if shaped && (span.is_clean() || conflict <= 300) {
        let release = if blend && p.kind != TransitionKind::DropSwap {
            dynamics::bass(&p, a, b)
        } else {
            None
        };
        if let Some(swap) = p.bass_swap.as_mut() {
            // The incoming low end is fully open on the downbeat. Keep the
            // previous kick intact and cross the shelves in the gap between.
            let hand = release.unwrap_or(p.handover_ms);
            let width = if p.kind == TransitionKind::DropSwap {
                70
            } else if release.is_some() {
                300
            } else {
                160
            };
            swap.len_ms = width.min(hand - p.incoming_at_ms);
            swap.start_ms = hand - swap.len_ms;
            swap.freq_hz = 145.;
            swap.to_db = if performance == MixStyle::Dj {
                -26.
            } else {
                -21.
            };
            if matches!(p.kind, TransitionKind::Blend | TransitionKind::TempoBlend) {
                reason = "Trade bass on the downbeat and filter out the outgoing track";
            }
        }
        if blend {
            if let Some(filter) = p.high_cut.as_mut() {
                filter.freq_hz = if performance == MixStyle::Dj {
                    1600.
                } else {
                    2600.
                };
                filter.to_db = if performance == MixStyle::Dj {
                    -18.
                } else {
                    -12.
                };
                filter.len_ms = (p.tail_len_ms - filter.start_ms).min(2800);
                if p.kind == TransitionKind::DropSwap {
                    // Make space for the incoming lead ahead of the drop,
                    // while leaving the outgoing final line alone.
                    let open = vocals.start_b.unwrap_or(p.handover_ms);
                    let start = open
                        .saturating_sub(550)
                        .max(p.incoming_at_ms)
                        .max(vocals.end_a.unwrap_or(p.incoming_at_ms))
                        .min(p.handover_ms);
                    filter.start_ms = start;
                    filter.len_ms = (p.handover_ms - start + 550).min(p.tail_len_ms - start);
                }
            }
        }
    }
    if style == MixStyle::Subtle {
        // Leave the shelves gradual, including on dense, bass-heavy tracks.
        if let Some(swap) = p.bass_swap.as_mut() {
            swap.to_db = swap.to_db.max(-12.);
        }
        if let Some(filter) = p.high_cut.as_mut() {
            filter.to_db = filter.to_db.max(-8.);
        }
    } else if blend || echo {
        p.out_curve = FadeCurve::Handoff;
        p.in_curve = FadeCurve::Handoff;
    }
    // Only change the faders after timing and scoring. The introduction
    // must never win a worse pairing or move the end of a vocal line.
    if echo && performance == MixStyle::Dj && conflict == 0 {
        p.effect = Some(MixEffect::PingPong);
        reason = "Bounce the last beat across the stereo field";
    } else if shaped && conflict <= 300 {
        p.effect = entrance(&p, a, b, performance);
        match p.effect {
            Some(MixEffect::Layer { .. }) => {
                reason = "Bring the rhythm in early and hold back the bass"
            }
            Some(MixEffect::Tease { .. }) => reason = "Tease a bar, pull back, then trade bass",
            _ => {}
        }
    }
    result(p, value, reason, conflict)
}

/// Place the first audible layer on B's actual grid. Only expose a
/// measured instrumental intro, with its low end held until the exchange.
fn entrance(
    p: &TransitionPlan,
    a: &AnalysisRecord,
    b: &AnalysisRecord,
    style: MixStyle,
) -> Option<MixEffect> {
    let lead = p.handover_ms.checked_sub(p.incoming_at_ms)?;
    let swap = p.bass_swap?;
    if !matches!(p.kind, TransitionKind::Blend | TransitionKind::TempoBlend)
        || lead < 4000
        || swap.to_db > -18.
    {
        return None;
    }
    let from = p.incoming_from_ms;
    let until = p.handover_position_ms();
    if (from..until).step_by(HOP as usize).any(|t| {
        !covered(&b.head_vocals, t) || voiced(&b.head_vocals, t) || b.head_bands.bands(t).is_none()
    }) {
        return None;
    }
    let mut layer = None;
    for bar in b.downbeats_ms.windows(2) {
        let (start, end) = (bar[0], bar[1]);
        if start < from + 900 || start > from + lead / 2 || end > until || end <= start {
            continue;
        }
        // A bass-only or silent bar will disappear behind the low shelf.
        let audible = (start..end)
            .step_by(HOP as usize)
            .filter(|&t| {
                b.head_bands
                    .bands(t)
                    .is_some_and(|v| v[1] > -36 || v[2] > -42)
            })
            .count();
        if audible < 4 {
            continue;
        }
        let cue = p.incoming_at_ms + (start - from);
        layer.get_or_insert(MixEffect::Layer { cue });
        // A tease doesn't fully recover until the main fader exchange.
        // Once B carries the bass, keep it up through that exchange.
        if style != MixStyle::Dj || swap.start_ms + swap.len_ms < p.handover_ms {
            break;
        }
        // Leave a beat to pull back and at least another beat to return.
        let width = end - start;
        if !(1000..=3600).contains(&width) || until - end < width / 2 {
            continue;
        }
        let retreat = cue + width;
        let clear = (cue..retreat).step_by(HOP as usize).all(|t| {
            let at = p.tail_start_ms + source_ms(p.tempo.as_ref(), t as f64).round() as Ms;
            covered(&a.tail_vocals, at) && !voiced(&a.tail_vocals, at)
        });
        if clear {
            return Some(MixEffect::Tease { cue, retreat });
        }
    }
    layer
}

/// Use one move per transition. The last four beats must be measured
/// on B's grid, since A has already been stretched to B's clock.
fn dj_performance(c: &mut Candidate, a: &AnalysisRecord, b: &AnalysisRecord) {
    let p = &mut c.plan;
    if !matched(p) || p.in_curve != FadeCurve::Handoff || p.out_curve != FadeCurve::Handoff {
        return;
    }
    let hand = p.handover_position_ms();
    let end = b
        .beats_ms
        .partition_point(|&ms| ms < hand.saturating_sub(45));
    if end < 4 || end >= b.beats_ms.len() || b.beats_ms[end].abs_diff(hand) > 45 {
        return;
    }
    let beats = &b.beats_ms[end - 4..=end];
    let beat = (beats[4] - beats[0] + 2) / 4;
    if !(250..=850).contains(&beat) || beats.windows(2).any(|w| (w[1] - w[0]).abs_diff(beat) > 40) {
        return;
    }
    let clear = |start: Ms, stop: Ms| {
        (start..stop).step_by(HOP as usize).all(|t| {
            let at = p.tail_start_ms + source_ms(p.tempo.as_ref(), t as f64).round() as Ms;
            let bt = p.incoming_position_at(t);
            covered(&a.tail_vocals, at)
                && !voiced(&a.tail_vocals, at)
                && covered(&b.head_vocals, bt)
                && !voiced(&b.head_vocals, bt)
                && a.tail_bands.bands(at).is_some()
                && b.head_bands.bands(bt).is_some()
        })
    };
    let lead = p.handover_ms - p.incoming_at_ms;
    if p.kind == TransitionKind::DropSwap {
        // Capture the beat before the two we replace. Require a real hit
        // and protect both the source and the material that disappears.
        if lead < 3 * beat || !clear(p.handover_ms - 3 * beat, p.handover_ms) {
            return;
        }
        let cue = p.handover_ms - 2 * beat;
        let hit = (cue - beat..cue).step_by(HOP as usize).any(|t| {
            let at = p.tail_start_ms + source_ms(p.tempo.as_ref(), t as f64).round() as Ms;
            a.tail_bands
                .bands(at)
                .is_some_and(|v| v[0] > -30 && v[0] >= v[1] - 6)
        });
        if hit {
            p.effect = Some(MixEffect::BeatRoll { cue, beat });
            c.reason = "Repeat a beat and two half-beats up to the drop";
        }
        return;
    }
    if let Some(MixEffect::Layer { cue } | MixEffect::Tease { cue, .. }) = p.effect {
        let bass = p.bass_swap.map_or(p.handover_ms, |s| s.start_ms);
        let limit = bass.min(p.handover_ms.saturating_sub(1400));
        let mut retreat = cue;
        let bar = beat * 4;
        while retreat + bar <= limit && clear(retreat, retreat + bar) {
            retreat += bar;
        }
        if retreat >= cue + 2 * bar {
            p.effect = Some(MixEffect::LongLayer { cue, retreat });
            c.reason = "Hold the incoming instrumental over the outgoing groove";
            return;
        }
    }
    // Keep an early tease if one is already planned. Alternate on a
    // short instrumental bar only if both decks have audible mids.
    if lead < 5 * beat || matches!(p.effect, Some(MixEffect::Tease { .. })) {
        return;
    }
    let cue = p.handover_ms - 4 * beat;
    // The cuts pull B back on the middle beat. Finish the entire
    // pattern before B takes over the low end.
    if p.bass_swap.is_some_and(|s| s.start_ms < cue + 3 * beat) || !clear(cue, p.handover_ms) {
        return;
    }
    let audible = (cue..cue + 3 * beat).step_by(beat as usize).all(|t| {
        let at = p.tail_start_ms + source_ms(p.tempo.as_ref(), t as f64).round() as Ms;
        a.tail_bands.bands(at).is_some_and(|v| v[1] > -34)
            && b.head_bands
                .bands(p.incoming_position_at(t))
                .is_some_and(|v| v[1] > -34)
    });
    if audible {
        p.effect = Some(MixEffect::BeatCut { cue, beat });
        c.reason = "Alternate the two grooves on the beats before the handover";
    }
}

/// Only trade instrumental bars for a musical entry. If vocal analysis
/// doesn't cover the skipped section, retain the conservative loudness test.
fn intro_ok(b: &AnalysisRecord, from: Ms, style: MixStyle, rhythmic: bool) -> bool {
    let skip = from.saturating_sub(b.audible_start_ms);
    if skip <= 100 {
        return true;
    }
    let limit = match (style, rhythmic) {
        (MixStyle::Natural | MixStyle::Subtle, _) => 0,
        (MixStyle::Dj, true) => 16_000,
        (MixStyle::Seamless, true) => 8_000,
        (MixStyle::Dj, false) => 12_000,
        _ => 2500,
    };
    if skip > limit || from > b.duration_ms / 3 {
        return false;
    }
    let mut loud = 0;
    let mut instrumental = rhythmic;
    for t in (b.audible_start_ms..from.saturating_sub(80)).step_by(HOP as usize) {
        if voice_role(&b.head_bands, &b.head_vocals, t).weight() >= 0.9 {
            return false;
        }
        if b.head_bands.bands(t).is_some_and(|v| v[0].max(v[1]) > -28) {
            loud += 1;
            instrumental &= covered(&b.head_vocals, t);
        }
    }
    instrumental || loud <= if style == MixStyle::Dj { 20 } else { 2 }
}

pub(super) fn covered(v: &VocalCurve, t: Ms) -> bool {
    t.checked_sub(v.start_ms)
        .and_then(|d| d.checked_div(v.hop_ms))
        .is_some_and(|i| (i as usize) < v.voice.len())
}

/// The last minute can include a breakdown or a meter change. Only rescue
/// an edge with six consecutive, independently tracked, regular 4/4 bars.
fn edge_grid(r: &AnalysisRecord, region: Region) -> Option<Grid> {
    if let Some(g) = Grid::of(r, region) {
        return Some(g);
    }
    if !has_beats(r) || r.beat_confidence < MIN_BEAT_CONFIDENCE {
        return None;
    }
    let (lo, hi) = region.range();
    let db = &r.downbeats_ms
        [r.downbeats_ms.partition_point(|&d| d < lo)..r.downbeats_ms.partition_point(|&d| d <= hi)];
    for skip in 0..=2 {
        let x = match region {
            Region::Tail(_) => db.len().checked_sub(7 + skip)?,
            Region::Head(_) => skip,
        };
        let bars = db.get(x..x + 7)?;
        let bar_ms = bar_length(bars)?;
        if grid_steadiness(bars, bar_ms) == 1. && beats_per_bar(&r.beats_ms, bars) == Some(4) {
            return Some(Grid {
                bar_ms,
                beats_per_bar: 4,
                bpm: tempo_bpm(bar_ms, 4),
            });
        }
    }
    None
}

/// A one-beat loop needs an audible source and room for at least two
/// repeats. A fade can lose its grid before the music has actually stopped.
/// Evaluate the original pickup before considering a later downbeat.
/// Otherwise an echo can skip the quiet opening that it would mask.
fn echo_opening(b: &AnalysisRecord) -> bool {
    let start = b.audible_start_ms;
    let mut present = 0;
    for i in 0..10 {
        let t = start + i * 200;
        if voiced(&b.head_vocals, t) {
            return false;
        }
        if relative_loudness(b, &b.head, t).is_some_and(|v| v > -9.) {
            present += 1;
        }
    }
    present >= 5
}

/// Coast for at most four bars, keeping both decks inside the files.
fn echoes(
    input: &PlanInput<'_>,
    a: &AnalysisRecord,
    ga: &Grid,
    da: &[Ms],
    db: &[Ms],
    mut add: impl FnMut(TransitionPlan),
) {
    let Some(&anchor) = da.last() else { return };
    let beat = ga.bar_ms / 4.;
    let bar = ga.bar_ms.round() as Ms;
    let end = input.a.audible_end();
    if bar < 800 || !overlap_fits(input, 2 * bar, 2 * bar) {
        return;
    }
    let last = ((end.saturating_add(80).min(input.a.duration_ms) as f64 - anchor as f64) / beat)
        .floor()
        .min(16.) as i32;
    for back in [4, 3, 2, 8, 12] {
        let hand = (anchor as f64 + f64::from(last - back) * beat).round() as Ms;
        let lead = (f64::from(8 - back.min(4)) * beat).round() as Ms;
        let Some(entry) = hand.checked_sub(lead) else {
            continue;
        };
        let start = input.fixed_tail_start_ms.unwrap_or(entry);
        let finish = entry.saturating_add(2 * bar);
        if start > entry
            || entry < input.a.audible_start()
            || finish > input.a.duration_ms
            || finish > end.saturating_add(80)
        {
            continue;
        }
        if (hand - bar / 4..hand)
            .step_by(HOP as usize)
            .all(|t| a.tail_bands.bands(t).is_none_or(|v| v[0].max(v[1]) < -31))
        {
            continue;
        }
        for &d in db.iter().take(5) {
            let Some(from) = d
                .checked_sub(lead)
                .filter(|&v| v >= input.b.audible_start())
            else {
                continue;
            };
            let mut p = fade_at(input, start, finish - start);
            p.kind = TransitionKind::Echo;
            p.incoming_from_ms = from;
            p.incoming_at_ms = entry - start;
            p.handover_ms = hand - start;
            add(p);
        }
    }
}

/// Match a slow bar against two fast bars without doubling playback speed.
/// Keep the last usable downbeat on A and the first usable one on B.
fn compatible_grids<'a>(
    da: &'a [Ms],
    db: &'a [Ms],
    k: usize,
    end: Ms,
    a_bpm: f64,
    b_bpm: f64,
) -> (std::borrow::Cow<'a, [Ms]>, std::borrow::Cow<'a, [Ms]>) {
    use std::borrow::Cow;
    let db = &db[k..];
    if a_bpm > b_bpm * 1.5 {
        let last = da.partition_point(|&d| d <= end).saturating_sub(1);
        (
            Cow::Owned(da.iter().skip(last % 2).step_by(2).copied().collect()),
            Cow::Borrowed(db),
        )
    } else if b_bpm > a_bpm * 1.5 {
        (
            Cow::Borrowed(da),
            Cow::Owned(db.iter().step_by(2).copied().collect()),
        )
    } else {
        (Cow::Borrowed(da), Cow::Borrowed(db))
    }
}

pub fn candidates(input: &PlanInput<'_>) -> Vec<Candidate> {
    let mut choices = arrangements(input);
    // Only the selected transition is rendered. Keep level analysis off
    // the audio thread and out of the search over placement alternatives.
    if let (Some(best), Some(a), Some(b)) = (choices.first_mut(), input.a.record, input.b.record) {
        if let Some(plan) = pickup::handoff(input, &best.plan) {
            *best = score(input, input.settings.style, a, b, plan);
            best.reason = "Bring the first strong beat in as the outgoing rhythm stops";
        }
        if input.settings.style == MixStyle::Dj && best.voice_conflict_ms == 0 {
            dj_performance(best, a, b);
        }
        if matched(&best.plan) || best.plan.kind == TransitionKind::Fade {
            best.plan.level_trim_db = dynamics::level_trim(&best.plan, a, b);
        }
    }
    choices
}

/// Separate where the songs meet from how the faders perform that mix.
/// Seamless accepts the wider search for clean matches only. Keep its
/// conservative fallback for fades, echoes and competing voices.
fn arrangements(input: &PlanInput<'_>) -> Vec<Candidate> {
    let performance = input.settings.style;
    let search = |style| {
        let settings = TransitionSettings {
            style,
            ..input.settings.clone()
        };
        ranked(
            &PlanInput {
                settings: &settings,
                ..*input
            },
            performance,
        )
    };
    let (Some(a), Some(b)) = (input.a.record, input.b.record) else {
        return search(performance);
    };
    if !allows_effects(performance)
        || a.downbeats_ms.is_empty()
        || b.downbeats_ms.is_empty()
        || protected(a)
        || (performance == MixStyle::Seamless
            && (!covered(&b.head_vocals, input.b.audible_start())
                || a.tail_vocals.voice.is_empty()))
    {
        return search(performance);
    }
    let mut wide = search(MixStyle::Dj);
    let Some(best) = wide.first().filter(|c| matched(&c.plan)) else {
        return if performance == MixStyle::Dj {
            wide
        } else {
            search(performance)
        };
    };
    if performance == MixStyle::Seamless && best.voice_conflict_ms > 300 {
        return search(performance);
    }
    if best.plan.kind != TransitionKind::DropSwap {
        let reference = search(MixStyle::Seamless);
        if let Some(standard) = reference.first().filter(|c| matched(&c.plan)) {
            prefer_phrase_entry(&mut wide, standard);
        }
    }
    wide
}

/// When both searches picked essentially the same placement, look for a
/// clean, comparably scored phrase entry or a shorter, later exchange.
/// All alternatives have already passed the intro, ending and grid checks.
fn prefer_phrase_entry(choices: &mut [Candidate], standard: &Candidate) {
    let reference = &standard.plan;
    let placement = |p: &TransitionPlan| p.tail_start_ms + p.incoming_at_ms;
    let distinct = |p: &TransitionPlan| {
        let a = placement(p) as i64 - placement(reference) as i64;
        let b = p.incoming_from_ms as i64 - reference.incoming_from_ms as i64;
        // Trimming the same time off both sides leaves the music aligned
        // exactly as it was. Require a change in relative position.
        (a - b).unsigned_abs() >= 2600
    };
    let best = &choices[0];
    if distinct(&best.plan) {
        return;
    }
    let floor = best.score - 2.5;
    let max_cut = best.cut_ms + 500;
    for c in choices.iter_mut() {
        let p = &c.plan;
        if c.score >= floor
            && c.cut_ms <= max_cut
            && c.voice_conflict_ms <= 300
            && matched(p)
            && distinct(p)
        {
            let entry = c.skipped_ms > standard.skipped_ms + 1500;
            let late = placement(p) > placement(reference) + 3500;
            if entry || late || c.phrase_match {
                c.score += if entry && late {
                    3.9
                } else if entry {
                    3.2
                } else {
                    2.6
                };
                c.reason = if entry {
                    "Launch from the next instrumental phrase"
                } else if late {
                    "Hold the ending for a tighter beatmatched exchange"
                } else {
                    "Layer the next phrase a full section earlier"
                };
            }
        }
    }
    choices.sort_by(|x, y| y.score.total_cmp(&x.score));
}

fn ranked(input: &PlanInput<'_>, performance: MixStyle) -> Vec<Candidate> {
    let Some(a) = input.a.record else {
        return Vec::new();
    };
    let style = input.settings.style;
    let end = input.a.audible_end();
    let ga = edge_grid(a, Region::Tail(end));
    let empty = AnalysisRecord::default();
    let b = input.b.record.unwrap_or(&empty);
    let mut choices = vec![score(input, performance, a, b, cut(input, a, ga.as_ref()))];
    let stop = a.ending == Ending::Stop;
    if protected(a) || (stop && !allows_effects(style)) {
        return choices;
    }
    // A loud ending over a soft, exposed pickup can bury the new song
    // completely, especially when an echo continues at the old tempo.
    if let (Some(ga), Some(gb)) = (&ga, edge_grid(b, Region::Head(input.b.audible_start()))) {
        let loud_end = (1..=6).all(|i| {
            relative_loudness(a, &a.tail, end.saturating_sub(i * 250)).is_some_and(|v| v > -6.)
        });
        let quiet_entry = (0..10).all(|i| {
            relative_loudness(b, &b.head, input.b.audible_start() + i * 250)
                .is_some_and(|v| v < -10.)
        });
        if loud_end && quiet_entry && tempo_gap(ga.bpm, gb.bpm) > DJ_STRETCH_GAP {
            choices[0].reason = "Let the ending finish before a quiet opening at a different tempo";
            return choices;
        }
    }
    let mut add = |mut p: TransitionPlan| {
        let rhythmic = matched(&p) || p.kind == TransitionKind::Echo;
        if (stop && !matched(&p))
            || (style == MixStyle::Subtle
                && p.tempo.is_some_and(|r| (r.ratio_end - 1.).abs() > 0.05))
        {
            return;
        }
        // If A has a quiet decay after the last complete bar, keep it over
        // the incoming beat. Leave the alignment and tempo ramp unchanged.
        let remainder = cut_from_a(&p, end);
        let decay_limit = if matched(&p) && !stop { 12_000 } else { 8000 };
        if p.kind != TransitionKind::Echo
            && (1..=decay_limit).contains(&remainder)
            && (matches!(a.ending, Ending::Fade | Ending::Ambient)
                || stop
                || (style == MixStyle::Subtle && matched(&p) && remainder <= 2500))
        {
            let speed = p.tempo.map_or(1., |r| r.ratio_end);
            let extra = (remainder as f32 / speed).round() as Ms;
            if overlap_fits(
                input,
                p.tail_source_ms + remainder,
                p.tail_len_ms - p.incoming_at_ms + extra,
            ) {
                p.tail_source_ms += remainder;
                p.tail_len_ms += extra;
            }
        }
        // An audible pickup can enter ahead of the first downbeat during
        // the tempo ramp, without changing where the two beats coincide.
        let pickup = p.incoming_from_ms.saturating_sub(input.b.audible_start());
        // With no tempo ramp, start the whole overlap a little earlier
        // so the pickup plays and both first downbeats still coincide.
        if style == MixStyle::Subtle
            && matched(&p)
            && p.tempo.is_none()
            && input.fixed_tail_start_ms.is_none()
            && (101..=2500).contains(&pickup)
            && pickup <= p.tail_start_ms.saturating_sub(input.a.audible_start())
            && overlap_fits(input, p.tail_source_ms + pickup, p.tail_len_ms + pickup)
        {
            p.tail_start_ms -= pickup;
            p.tail_source_ms += pickup;
            p.tail_len_ms += pickup;
            p.incoming_at_ms += pickup;
            p.handover_ms += pickup;
            for shelf in [&mut p.bass_swap, &mut p.high_cut].into_iter().flatten() {
                shelf.start_ms += pickup;
            }
        }
        if (101..=2500).contains(&pickup)
            && pickup <= p.incoming_at_ms
            && p.kind != TransitionKind::Echo
            && overlap_fits(
                input,
                p.tail_source_ms,
                p.tail_len_ms - p.incoming_at_ms + pickup,
            )
        {
            p.incoming_at_ms -= pickup;
            p.incoming_from_ms -= pickup;
        }
        let lost = cut_from_a(&p, end);
        if (rhythmic && p.tail_len_ms - p.incoming_at_ms > MAX_LONG_BLEND_MS as Ms)
            || lost
                > match (style, rhythmic) {
                    _ if stop => 0,
                    (MixStyle::Natural | MixStyle::Subtle, _) => 100,
                    (MixStyle::Seamless, true) => 8000,
                    (MixStyle::Dj, true) => 16_000,
                    (MixStyle::Seamless, false) => 3000,
                    (MixStyle::Dj, false) => 8000,
                }
            || !intro_ok(b, p.incoming_from_ms, style, rhythmic)
            || p.incoming_position_at(p.tail_len_ms) > input.b.duration_ms
            || choices.iter().any(|c| {
                c.plan.kind == p.kind
                    && c.plan.tail_start_ms == p.tail_start_ms
                    && c.plan.incoming_at_ms == p.incoming_at_ms
                    && c.plan.handover_ms == p.handover_ms
                    && c.plan.incoming_from_ms == p.incoming_from_ms
                    && c.plan.tail_len_ms == p.tail_len_ms
            })
        {
            return;
        }
        // Echo replaces the last bar with a repeat. Check the material it
        // would replace, not just the audio beyond the nominal tail.
        let released = if p.kind == TransitionKind::Echo {
            end.saturating_sub(p.tail_start_ms + p.handover_ms)
        } else if stop {
            end.saturating_sub(
                p.tail_start_ms + source_ms(p.tempo.as_ref(), p.incoming_at_ms as f64) as Ms,
            )
        } else {
            lost
        };
        if released > 200
            && ((end - released)..end).step_by(HOP as usize).any(|t| {
                (voice_role(&a.tail_bands, &a.tail_vocals, t).weight() >= 0.9
                    && !(matches!(a.ending, Ending::Fade | Ending::Ambient)
                        && a.tail_bands.bands(t).is_some_and(|v| v[0].max(v[1]) < -32)))
                    || (released > 3000
                        && !covered(&a.tail_vocals, t)
                        && a.tail_bands.bands(t).is_none_or(|v| v[0].max(v[1]) > -28))
            })
        {
            return;
        }
        let candidate = score(input, performance, a, b, p);
        // A long blend can earn enough phrasing and length points to
        // outweigh a whole overlapping line. Let a shorter join win there.
        if !rhythmic || candidate.voice_conflict_ms <= 1200 {
            choices.push(candidate);
        }
    };
    let base = super::automix(input);
    add(base);
    if input.fixed_tail_start_ms.is_none() {
        if let Some(fade) = smart_fade(input, a) {
            add(fade);
        }
        for ms in [1800, 4000, 7000] {
            add(fixed_fade(input, ms));
        }
    }
    if let (Some(ga), Some(gb)) = (ga, edge_grid(b, Region::Head(input.b.audible_start()))) {
        let da = &a.downbeats_ms;
        let db = &b.downbeats_ms;
        if let Some(k) = downbeat_at_or_after(db, input.b.audible_start()) {
            let fixed = input.fixed_tail_start_ms;
            // A detected downbeat may land just inside the file's trailing
            // silence. Don't throw away a full bar for a few ms of padding.
            let grid_end = end.saturating_add(80).min(input.a.duration_ms);
            // A weak final beat often disappears into a decay. End the
            // alignment on the last reliable bar and let the tail ring out.
            let mut da = &da[..da.partition_point(|&d| d <= grid_end)];
            for _ in 0..2 {
                if da.len() < 3
                    || ((da[da.len() - 1] - da[da.len() - 2]) as f64 / ga.bar_ms - 1.).abs()
                        <= BAR_TOLERANCE
                {
                    break;
                }
                da = &da[..da.len() - 1];
            }
            let gap = tempo_gap(ga.bpm, gb.bpm);
            let limit = if style == MixStyle::Dj {
                DJ_STRETCH_GAP
            } else {
                MAX_STRETCH_GAP
            };
            for bars in [2, 4] {
                if let Some(p) = aligned_fade(input, da, db, k, bars, fixed, grid_end) {
                    add(p);
                }
            }
            if allows_effects(style) && ga.is_four_four() && gap > limit && echo_opening(b) {
                echoes(input, a, &ga, da, &db[k..], &mut add);
            }
            if ga.is_four_four() && gb.is_four_four() && gap <= limit {
                let (da, db) = compatible_grids(da, db, k, grid_end, ga.bpm, gb.bpm);
                for entry in 0..db.len().min(if style == MixStyle::Dj { 9 } else { 5 }) {
                    if entry > 1 && !boundary(b, db[entry]) {
                        continue;
                    }
                    for bars in [2, 4, 8, 16] {
                        if (bars == 16 && style == MixStyle::Natural)
                            || ga.bar_ms.max(gb.bar_ms) * bars as f64 > MAX_LONG_BLEND_MS
                        {
                            continue;
                        }
                        for back in 0..=if fixed.is_some() {
                            0
                        } else if style == MixStyle::Dj {
                            4
                        } else {
                            2
                        } {
                            if let Some(p) =
                                blend(input, &da, &db, entry, bars, back, fixed, grid_end)
                            {
                                add(p);
                            }
                        }
                    }
                }
            }
        }
    }
    choices.sort_by(|x, y| y.score.total_cmp(&x.score));
    choices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dj_moves_require_a_steady_instrumental_window_on_both_decks() {
        use crate::automix::plan::tests::detailed;
        let mut a = detailed(120.);
        let mut b = detailed(120.);
        let clear = VocalCurve {
            start_ms: 0,
            hop_ms: 100,
            voice: vec![0.; 600],
        };
        a.tail_vocals = VocalCurve {
            start_ms: 61_000,
            ..clear.clone()
        };
        b.head_vocals = clear;
        let mut plan = fade_plan(100_000, 121_000, 500, 16_000);
        plan.in_curve = FadeCurve::Handoff;
        plan.out_curve = FadeCurve::Handoff;
        plan.kind = TransitionKind::Blend;
        let mut c = Candidate {
            plan,
            score: 0.,
            reason: "",
            cut_ms: 0,
            skipped_ms: 0,
            voice_conflict_ms: 0,
            phrase_match: false,
        };
        dj_performance(&mut c, &a, &b);
        assert_eq!(
            c.plan.effect,
            Some(MixEffect::BeatCut {
                cue: 6000,
                beat: 500
            })
        );
        c.plan.bass_swap = Some(ShelfMove {
            freq_hz: 145.,
            from_db: 0.,
            to_db: -26.,
            start_ms: 7840,
            len_ms: 160,
        });
        assert!(matches!(
            entrance(&c.plan, &a, &b, MixStyle::Dj),
            Some(MixEffect::Tease { .. })
        ));
        c.plan.bass_swap.as_mut().unwrap().start_ms = 2840;
        c.plan.effect = entrance(&c.plan, &a, &b, MixStyle::Dj);
        assert_eq!(c.plan.effect, Some(MixEffect::Layer { cue: 2000 }));
        dj_performance(&mut c, &a, &b);
        assert_eq!(c.plan.effect, Some(MixEffect::Layer { cue: 2000 }));
        c.plan.bass_swap.as_mut().unwrap().start_ms = 7840;
        c.plan.effect = Some(MixEffect::Layer { cue: 2000 });
        dj_performance(&mut c, &a, &b);
        assert_eq!(
            c.plan.effect,
            Some(MixEffect::LongLayer {
                cue: 2000,
                retreat: 6000
            })
        );
        c.plan.kind = TransitionKind::DropSwap;
        c.plan.effect = None;
        dj_performance(&mut c, &a, &b);
        assert_eq!(
            c.plan.effect,
            Some(MixEffect::BeatRoll {
                cue: 7000,
                beat: 500
            })
        );
        c.plan.effect = None;
        a.tail_vocals.voice[461] = 1.;
        dj_performance(&mut c, &a, &b);
        assert_eq!(c.plan.effect, None);
        a.tail_vocals.voice[461] = 0.;
        b.head_vocals.voice[81] = 1.;
        dj_performance(&mut c, &a, &b);
        assert_eq!(c.plan.effect, None);
        b.head_vocals.voice[81] = 0.;
        b.beats_ms.remove(15);
        dj_performance(&mut c, &a, &b);
        assert_eq!(c.plan.effect, None);
    }

    #[test]
    fn dj_prefers_a_new_alignment_only_when_the_alternative_is_clean() {
        let mut plan = fade_plan(90_000, 121_000, 500, 16_000);
        plan.kind = TransitionKind::Blend;
        let standard = Candidate {
            plan,
            score: 10.,
            reason: "Blend",
            voice_conflict_ms: 0,
            cut_ms: 0,
            skipped_ms: 0,
            phrase_match: true,
        };
        let mut shorter = standard.clone();
        shorter.plan.tail_start_ms += 4000;
        shorter.plan.incoming_from_ms += 4000;
        shorter.skipped_ms = 4000;
        shorter.score = 9.9;
        let mut alternative = shorter.clone();
        alternative.plan.incoming_from_ms = 500;
        alternative.skipped_ms = 0;
        alternative.score = 8.;
        let mut choices = [standard.clone(), shorter, alternative];
        choices[2].voice_conflict_ms = 500;
        prefer_phrase_entry(&mut choices, &standard);
        assert_eq!(choices[0].plan.tail_start_ms, 90_000);
        choices[2].voice_conflict_ms = 0;
        prefer_phrase_entry(&mut choices, &standard);
        assert_eq!(choices[0].plan.tail_start_ms, 94_000);
        assert_eq!(choices[0].plan.incoming_from_ms, 500);
    }

    #[test]
    fn opening_line_wins_over_a_much_later_ad_lib() {
        let mut v = VocalWindow::default();
        for t in (0..30_000).step_by(100) {
            v.observe(t, t < 1000 || t >= 26_000, (5400..20_000).contains(&t));
        }
        let p = fade_plan(0, 30_000, 0, 30_000);
        assert_eq!(v.cue(&p, &[0, 1650, 3300, 4950, 6600]), Some(4950));
    }

    #[test]
    fn hold_the_outgoing_line_until_the_next_clear_bar() {
        let mut v = VocalWindow::default();
        for t in (0..20_000).step_by(100) {
            v.observe(t, (4800..10_900).contains(&t), t >= 14_500);
        }
        let mut p = fade_plan(0, 20_000, 0, 20_000);
        p.handover_ms = 7400;
        assert_eq!(v.cue(&p, &[7400, 9900, 12_400, 14_900]), Some(12_400));
        p.handover_ms = 12_400;
        assert_eq!(v.cue(&p, &[12_400]), None);
    }
}
