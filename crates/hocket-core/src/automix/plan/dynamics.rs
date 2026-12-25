//! Plan the bass, lead and level on separate clocks. All timestamps are
//! on the output timeline until converted to an individual track position.
use super::*;
use crate::automix::{
    loudness::curve_at,
    render::fader_gains,
    structure::{voice_role, HOP},
};

fn outgoing(p: &TransitionPlan, t: Ms) -> Ms {
    p.tail_start_ms
        .saturating_add(source_ms(p.tempo.as_ref(), t as f64).round() as Ms)
}

/// Last sustained release before the intended handoff. A single empty
/// space between kicks is not a release. Measure decay relative to the
/// actual ending so a quiet performance still retains its last line.
fn release(p: &TransitionPlan, a: &AnalysisRecord, bass: bool) -> Option<Ms> {
    let h = p.handover_ms;
    let start = h.saturating_sub(6400).max(p.incoming_at_ms);
    let level = |t| {
        a.tail_bands
            .bands(outgoing(p, t))
            .map(|v| if bass { v[0] } else { v[1] })
    };
    let peak = (start..h).step_by(HOP as usize).filter_map(level).max()?;
    if peak < -29 {
        return None;
    }
    let threshold = (peak - if bass { 10 } else { 8 }).max(-34);
    // A last sung line can be quieter than the instruments that preceded
    // it. Apply the ending detector's lower threshold to foreground voices
    // while still allowing reverb and backing parts under the next track.
    let active = |t| {
        let db = level(t)?;
        Some(
            db >= threshold
                || (!bass
                    && db >= (peak - 15).max(-32)
                    && voice_role(&a.tail_bands, &a.tail_vocals, outgoing(p, t)).weight() >= 0.9),
        )
    };
    let mut t = h;
    while t >= start + HOP && !active(t - HOP / 2)? {
        t -= HOP;
    }
    // Check beyond the cue as well, so a short drum fill does not
    // prematurely retire a bassline that is about to return.
    let end = (h + 400).min(p.tail_len_ms);
    if h - t < 500
        || (h..end)
            .step_by(HOP as usize)
            .any(|at| active(at).unwrap_or(false))
    {
        return None;
    }
    Some(t)
}

fn beat_near(p: &TransitionPlan, b: &AnalysisRecord, t: Ms, early: Ms) -> Option<Ms> {
    let at = p.incoming_position_at(t);
    let beat = b
        .beats_ms
        .iter()
        .copied()
        .filter(|&v| v >= p.incoming_from_ms && v >= at.saturating_sub(early) && v <= at + 550)
        .min_by_key(|v| v.abs_diff(at))?;
    Some(p.incoming_at_ms + (beat - p.incoming_from_ms))
}

/// A low-level reverb tail can retain a high vocal probability for several
/// seconds. Move the lead only after the last substantial midrange sound
/// and only into an instrumental stretch of B.
pub(super) fn lead(p: &TransitionPlan, a: &AnalysisRecord, b: &AnalysisRecord) -> Option<Ms> {
    let end = release(p, a, false)?;
    if p.handover_ms - end < 1100 || end < p.incoming_at_ms + 1400 {
        return None;
    }
    let at = beat_near(p, b, end, 60)?;
    let first = p.incoming_position_at(at);
    for ms in (first..p.handover_position_ms()).step_by(HOP as usize) {
        if voiced(&b.head_vocals, ms) || !super::selection::covered(&b.head_vocals, ms) {
            return None;
        }
    }
    let y = b.head_bands.bands(first)?;
    (y[0].max(y[1]) >= -34).then_some(at)
}

/// Let B's kick through when A has spent its low end, even while A's
/// midrange is still carrying the last word. Keep the vocal fader intact.
pub(super) fn bass(p: &TransitionPlan, a: &AnalysisRecord, b: &AnalysisRecord) -> Option<Ms> {
    let end = release(p, a, true)?;
    let at = beat_near(p, b, end, 200)?;
    if at < p.incoming_at_ms + 600 || at + 250 > p.handover_ms {
        return None;
    }
    let first = p.incoming_position_at(at);
    let active = (first..first + 500)
        .step_by(HOP as usize)
        .filter(|&t| b.head_bands.bands(t).is_some_and(|v| v[0] >= -30))
        .count();
    (active >= 2).then_some(at)
}

/// Estimate power after the low shelves. The band meter overlaps the
/// K-weighted loudness meter, so use it only for the bass fraction.
fn power(r: &AnalysisRecord, t: Ms, incoming: bool, shelf_db: f64) -> Option<f64> {
    let (curve, bands) = if incoming {
        (&r.head, &r.head_bands)
    } else {
        (&r.tail, &r.tail_bands)
    };
    let lu = (curve_at(curve, t)? - r.integrated_lufs?).clamp(-30., 9.) as f64;
    let [bass, mid, air] = bands.bands(t)?;
    let fraction = 1. / (1. + 10_f64.powf((mid.max(air) - bass + 4) as f64 / 10.));
    Some(10_f64.powf(lu / 10.) * (1. - fraction * (1. - 10_f64.powf(shelf_db / 10.))))
}

/// A slow loudness curve can miss a sharp attack in B just as the last
/// sound in A dies away. Check 400 ms on each side of that attack, only
/// while B is becoming exposed. Leave deliberately aligned drops alone.
fn exposed_attack(
    p: &TransitionPlan,
    a: &AnalysisRecord,
    b: &AnalysisRecord,
    t: Ms,
) -> Option<f64> {
    if !matches!(p.kind, TransitionKind::Blend | TransitionKind::TempoBlend)
        || t.abs_diff(p.handover_ms) > 1400
        || t < p.incoming_at_ms + 400
        || t + 400 > p.tail_len_ms
    {
        return None;
    }
    let [lo, mid, _] = a.tail_bands.bands(outgoing(p, t))?;
    if lo.max(mid) > -24 {
        return None;
    }
    let window = |start: Ms| -> Option<f64> {
        let mut sum = 0.;
        for i in 0..4 {
            for band in b.head_bands.bands(start + i * HOP)? {
                sum += 10_f64.powf(band as f64 / 10.);
            }
        }
        Some(10. * (sum / 4.).log10())
    };
    let at = p.incoming_position_at(t);
    let after = window(at)?;
    (after > -18.).then_some(after - window(at - 400)?)
}

/// Compare the expected combined level with the same material under the
/// faders from 600 ms ago. Limit the gain reduction and its slew in
/// both directions so the level returns to unity before the overlap ends.
pub(super) fn level_trim(
    p: &TransitionPlan,
    a: &AnalysisRecord,
    b: &AnalysisRecord,
) -> Option<Vec<f32>> {
    let length = p.tail_len_ms.checked_sub(p.incoming_at_ms)?;
    if !(1800..=40_000).contains(&length) {
        return None;
    }
    let n = length.div_ceil(200) as usize;
    let mut db = vec![0f32; n + 1];
    let mut history = [(0., 0., 0.); 3];
    // The last point stays at unity. Its timestamp can be the first
    // sample *past* the track and has no corresponding analysis frame.
    for i in 0..n {
        let pos = i as f64 / n as f64;
        let t = p.incoming_at_ms + (pos * length as f64).round() as Ms;
        let (ga, gb) = fader_gains(p, pos);
        let shelves = |at: Ms| {
            p.bass_swap.map_or((0., 0.), |s| {
                let x = (at.saturating_sub(s.start_ms) as f64 / s.len_ms.max(1) as f64).min(1.);
                (s.to_db as f64 * x, s.to_db as f64 * (1. - x))
            })
        };
        let (lo_a, lo_b) = shelves(t);
        let ta = outgoing(p, t);
        let tb = p.incoming_position_at(t);
        let sum = |x: f64, y: f64| 10. * (x + y).max(1e-6).log10();
        let level = sum(
            power(a, ta, false, lo_a)? * ga * ga,
            power(b, tb, true, lo_b)? * gb * gb,
        );
        let (old_a, old_b, old_level) = history[i % 3];
        if i >= 3 {
            let (prev_a, prev_b) = shelves(
                p.incoming_at_ms + ((i - 3) as f64 * length as f64 / n as f64).round() as Ms,
            );
            let held = sum(
                power(a, ta, false, prev_a)? * old_a * old_a,
                power(b, tb, true, prev_b)? * old_b * old_b,
            );
            let rise = (level - old_level).min(level - held);
            db[i] = db[i].min(-(rise - 2.).clamp(0., 4.) as f32);
            if let Some(attack) = exposed_attack(p, a, b, t) {
                // The louder window follows t. Ramp into it, then hold
                // through the attack. Turning down the preceding quiet
                // beat as well would preserve the very jump we measured.
                for gain in &mut db[i + 1..(i + 4).min(n)] {
                    *gain = gain.min(-(attack - 3.).clamp(0., 4.) as f32);
                }
            }
        }
        history[i % 3] = (ga, gb, level);
    }
    if !db.iter().any(|v| *v <= -0.5) {
        return None;
    }
    const ATTACK: f32 = 3.5;
    const RELEASE: f32 = 0.6;
    for i in 1..n {
        db[i] = db[i].max(-ATTACK * i as f32).max(-RELEASE * (n - i) as f32);
        db[i] = db[i].min(db[i - 1] + RELEASE);
    }
    for i in (1..n).rev() {
        db[i] = db[i].min(db[i + 1] + ATTACK);
    }
    Some(db)
}
