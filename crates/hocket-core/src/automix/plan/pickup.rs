//! Keep the outgoing rhythm intact while a quiet intro plays underneath.
//! Land on an abrupt release, or on the next pulse after a final accent.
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
    ((250.0..=1000.0).contains(&step)
        && beats
            .windows(2)
            .all(|w| (f64::from(w[1].saturating_sub(w[0])) - step).abs() < step * 0.12))
    .then_some(step)
}

fn release(a: &AnalysisRecord, end: Ms, duration: Ms) -> Option<(Ms, f64)> {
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
    // A kick can straddle a frame boundary. Measure its attack against
    // the frame before the beat, not the one before the end of the sound.
    let before = level(bands, beat.checked_sub(HOP)?)?;
    let on = level(bands, beat)?;
    let after = beat.saturating_add(HOP);
    let attack = if after < drop {
        on.max(level(bands, after)?)
    } else {
        on
    };
    let accent = attack >= before + 6;
    // A nearly empty trailing frame can just be a sustained sound cut
    // slightly after the beat. Allow a frame of quantisation plus 1/3
    // frame of tracking jitter before treating a fall as audible decay.
    let close = drop.abs_diff(beat) <= HOP + HOP / 3;
    let decay = !close && level(bands, last)? <= on - 6;
    let cue = if beat < drop && (accent || decay) {
        beat.checked_add(step as Ms)
            .filter(|&next| next <= duration)
            .unwrap_or(drop)
    } else if close {
        beat.min(end)
    } else {
        drop
    };
    Some((cue, step))
}

fn quiet_pickup(b: &AnalysisRecord, hit: Ms, attack: i32) -> bool {
    // The attack can start in the frame just before the tracked beat.
    (0..hit / HOP - 1).map(|i| i * HOP).all(|t| {
        let Some(v) = level(&b.head_bands, t) else {
            return false;
        };
        if v > attack - 9 {
            return false;
        }
        if v < -36 {
            return true;
        }
        // The voice detector spans several seconds and can hear the
        // following lead in the final, low-level rise into the beat.
        selection::covered(&b.head_vocals, t)
            && ((hit - t <= 800 && v <= -30 && v <= attack - 16)
                || voice_role(&b.head_bands, &b.head_vocals, t).weight() < 0.9)
    })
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
        // A soft count-in can have a perfect grid. Compare it to the
        // following four beats before treating it as the main entrance.
        let peak = (hit..beats[4])
            .step_by(HOP as usize)
            .filter_map(|t| level(bands, t))
            .max()?;
        if attack >= -30 && attack >= peak - 9 && quiet_pickup(b, hit, attack) {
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
    // Catalogue durations are often whole seconds. A full analysis has
    // the decoded length, including any real padding after the last beat.
    let duration = a.duration_ms;
    if duration.abs_diff(input.a.duration_ms)
        > crate::automix::record::FINGERPRINT_DURATION_TOLERANCE_MS
    {
        return None;
    }
    let audible_end = a.audible_end_ms.min(duration);
    let (cue, step) = release(a, audible_end, duration)?;
    let end = audible_end.max(cue);
    let hit = arrival(b, step)?;
    let entry = cue.checked_sub(hit)?;
    let start = input.fixed_tail_start_ms.unwrap_or(entry);
    let overlap = end.checked_sub(entry)?;
    if entry >= audible_end.min(input.a.duration_ms)
        || start > entry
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
        ..fade_plan(start, duration, 0, end - start)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automix::structure::edge;

    #[test]
    fn release_is_stable_across_band_frame_offsets() {
        // At 1 kHz each sample is one millisecond. Offset just the audio
        // and its grid, keeping the 100 ms analysis frames fixed.
        for offset in (0..100).step_by(10) {
            let beat = 4500 + offset;
            for (length, sustained, exponential) in [
                (90, false, false),
                (150, false, false),
                (300, false, true),
                (30, true, false),
            ] {
                let pcm: Vec<f32> = (0..5500)
                    .map(|t| {
                        let signal = (t as f32 * 0.4).sin();
                        if t >= beat + length || (t < beat && !sustained) {
                            0.
                        } else if exponential {
                            signal * (-((t - beat) as f32) / 60.).exp()
                        } else {
                            signal
                        }
                    })
                    .collect();
                let a = AnalysisRecord {
                    tail_bands: edge(&pcm, 1, 1000, 0),
                    beats_ms: (0..=8).map(|i| beat - (8 - i) * 500).collect(),
                    ..Default::default()
                };
                let (cue, _) = release(&a, beat + 400, 5500).unwrap();
                assert_eq!(
                    cue,
                    if sustained { beat } else { beat + 500 },
                    "offset {offset}, length {length}, exponential {exponential}"
                );
            }
        }
    }
}
