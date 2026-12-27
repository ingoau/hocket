//! Keep the outgoing rhythm intact while a quiet intro plays underneath.
//! The first strong incoming beat belongs at the drop in energy, even when
//! the next predicted beat or the end of the reverb is much later.
use super::*;
use crate::api::{BandEnvelope, Ending};
use crate::automix::structure::{voice_role, HOP};

fn level(bands: &BandEnvelope, t: Ms) -> Option<i32> {
    bands.bands(t)?.into_iter().max().map(|v| v.clamp(-80, 6))
}

/// Check the actual edge, not just the track's global tempo. Don't extend
/// the grid through an unmetered ending or count half-time as a close match.
fn period(beats: &[Ms]) -> Option<f64> {
    let step = bar_length(beats)?;
    ((300.0..=800.0).contains(&step)
        && beats
            .windows(2)
            .all(|w| (f64::from(w[1].saturating_sub(w[0])) - step).abs() < step * 0.12))
    .then_some(step)
}

fn release(a: &AnalysisRecord, end: Ms) -> Option<(Ms, f64)> {
    let bands = &a.tail_bands;
    let peak = (1..=40)
        .filter_map(|i| level(bands, end.checked_sub(i * HOP)?))
        .max()?;
    if peak < -35 {
        return None;
    }
    // Find the end of the last strong frame, ignoring a short quiet decay.
    let last = (0..=10).find_map(|i| {
        let t = end.checked_sub(1 + i * HOP)?;
        (level(bands, t)? >= peak - 14).then_some(t)
    })?;
    let drop = (last / HOP * HOP).saturating_add(HOP).min(end);
    let n = a
        .beats_ms
        .partition_point(|&t| t <= drop.saturating_add(HOP));
    let beats = a.beats_ms.get(n.checked_sub(9)?..n)?;
    let step = period(beats)?;
    let beat = *beats.last()?;
    if drop.abs_diff(beat) > step as Ms {
        return None;
    }
    // Band measurements are 100 ms wide. Use the tracked beat when it
    // falls inside that uncertainty, not a whole extra beat of padding.
    let cue = if beat.abs_diff(drop) <= HOP {
        beat.min(end)
    } else {
        drop
    };
    Some((cue, step))
}

fn arrival(b: &AnalysisRecord, step: f64) -> Option<Ms> {
    let bands = &b.head_bands;
    for beats in b.beats_ms.windows(9).take(16) {
        let hit = beats[0];
        if !(400..=3200).contains(&hit)
            || !period(beats).is_some_and(|p| (step / p - 1.).abs() <= MAX_STRETCH_GAP)
        {
            continue;
        }
        let attack = level(bands, hit)?.max(level(bands, hit + HOP)?);
        if attack < -30 {
            continue;
        }
        // Exclude the attack frame and allow for beat tracking jitter.
        // A loud pickup or exposed lyric should retain its own space.
        // Voice estimates span several seconds and can include the lead
        // that follows the hit. Trust a genuinely low-level buildup.
        let quiet = (0..hit / HOP - 1).map(|i| i * HOP).all(|t| {
            level(bands, t).is_some_and(|v| {
                v <= attack - 9
                    && (v < -36
                        || (v <= -30 && v <= attack - 16)
                        || (selection::covered(&b.head_vocals, t)
                            && voice_role(bands, &b.head_vocals, t).weight() < 0.9))
            })
        });
        if quiet {
            return Some(hit);
        }
    }
    None
}

pub(super) fn handoff(input: &PlanInput<'_>, cut: &TransitionPlan) -> Option<TransitionPlan> {
    let a = input.a.record?;
    let b = input.b.record?;
    if input.settings.style != MixStyle::Seamless
        || cut.kind != TransitionKind::Cut
        || !matches!(a.ending, Ending::Stop | Ending::Outro)
        || !(a.beat_confidence >= MIN_BEAT_CONFIDENCE && b.beat_confidence >= MIN_BEAT_CONFIDENCE)
    {
        return None;
    }
    let end = input.a.audible_end();
    let (cue, step) = release(a, end)?;
    let hit = arrival(b, step)?;
    let entry = cue.checked_sub(hit)?;
    let start = input.fixed_tail_start_ms.unwrap_or(entry);
    let overlap = end.checked_sub(entry)?;
    if start > entry
        || entry < input.a.audible_start()
        || !overlap_fits(input, overlap, overlap)
        || hit <= input.b.audible_start().saturating_add(HOP)
    {
        return None;
    }
    Some(TransitionPlan {
        kind: TransitionKind::Cut,
        incoming_at_ms: entry - start,
        handover_ms: cue - start,
        in_curve: FadeCurve::Handoff,
        out_curve: FadeCurve::Handoff,
        ..fade_plan(start, input.a.duration_ms, 0, end - start)
    })
}
