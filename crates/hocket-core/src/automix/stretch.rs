//! Time-stretch for the outgoing tail: spectral stretching via vendored
//! Signalsmith Stretch (MIT, C++14 compiled with `cc`, no `bindgen`) when the
//! `signalsmith-stretch` feature is enabled, with a pure-Rust WSOLA fallback
//! when it is off (e.g. plain `hocket-core` tests, fuzzers, and the headless
//! coordinator). See `signalsmith/NOTICE` and `docs/automix.md` → *Renderer*.
//!
//! The ratio is *speed*: source time consumed per output time. It moves
//! linearly from 1.0 at the tail start to `ratio_end` over `ramp_ms` of
//! output time, then holds. [`source_ms`] is the exact integral, shared with
//! the planner so `TransitionPlan::tail_source_ms` matches what the renderer
//! consumes.

use crate::api::TempoRamp;

/// Ratios are clamped to this range (the planner stays within ±8 %).
pub const MIN_RATIO: f64 = 0.85;
pub const MAX_RATIO: f64 = 1.15;

// WSOLA fallback parameters: 60 ms Hann windows (30 ms hop), ±10 ms search
// window (20 ms span, covers bass periods down to ~50 Hz while staying within
// the 12 ms beat-timing budget), and a 4 ms jump guard so small ratios jump to
// a waveform match instead of riding the window edge as a comb filter.
const WINDOW_MS: f64 = 60.0;
const TOLERANCE_MS: f64 = 10.0;
const MIN_JUMP_MS: f64 = 4.0;
const COARSE: usize = 4;

fn ratio_end(tempo: Option<&TempoRamp>) -> f64 {
    match tempo {
        Some(t) if (t.ratio_end as f64).is_finite() => {
            (t.ratio_end as f64).clamp(MIN_RATIO, MAX_RATIO)
        }
        _ => 1.0,
    }
}

/// Source time consumed after `out` units of output time (any unit, as long
/// as `ramp_len` uses the same one).
fn integral(r: f64, ramp_len: f64, out: f64) -> f64 {
    if out <= 0.0 {
        return 0.0;
    }
    if ramp_len <= 0.0 {
        return r * out;
    }
    if out <= ramp_len {
        out + (r - 1.0) * out * out / (2.0 * ramp_len)
    } else {
        ramp_len * (1.0 + r) / 2.0 + r * (out - ramp_len)
    }
}

/// Source milliseconds consumed by `out_ms` of output under `tempo`.
pub fn source_ms(tempo: Option<&TempoRamp>, out_ms: f64) -> f64 {
    let ramp = tempo.map(|t| t.ramp_ms as f64).unwrap_or(0.0);
    integral(ratio_end(tempo), ramp, out_ms)
}

/// The playback ratio at output time `out_ms`.
pub fn ratio_at(tempo: Option<&TempoRamp>, out_ms: f64) -> f64 {
    let r = ratio_end(tempo);
    match tempo {
        Some(t) if t.ramp_ms > 0 && out_ms < t.ramp_ms as f64 => {
            1.0 + (r - 1.0) * (out_ms.max(0.0) / t.ramp_ms as f64)
        }
        Some(_) => r,
        None => 1.0,
    }
}

/// Stretch interleaved `input` into exactly `out_frames` frames under
/// `tempo`. Input past its end reads as silence. With no tempo (or a ratio
/// of exactly 1) the output is the input, sample for sample.
pub fn stretch(
    input: &[f32],
    channels: usize,
    rate: u32,
    tempo: Option<&TempoRamp>,
    out_frames: usize,
) -> Vec<f32> {
    let channels = channels.max(1);
    if out_frames == 0 {
        return Vec::new();
    }
    let out_samples = out_frames
        .checked_mul(channels)
        .expect("stretch output size overflow");
    let in_frames = input.len() / channels;
    let r = ratio_end(tempo);
    if r == 1.0 || in_frames == 0 {
        let mut out = vec![0.0; out_samples];
        let n = out_frames.min(in_frames) * channels;
        out[..n].copy_from_slice(&input[..n]);
        return out;
    }
    let rate = if rate == 0 { 48_000.0 } else { rate as f64 };
    let ramp_frames = tempo
        .map(|t| t.ramp_ms as f64 * rate / 1000.0)
        .unwrap_or(0.0);

    #[cfg(feature = "signalsmith-stretch")]
    if let Some(out) = signalsmith::stretch(
        input,
        channels,
        in_frames,
        rate,
        r,
        ramp_frames,
        out_frames,
        out_samples,
    ) {
        return out;
    }

    stretch_wsola(input, channels, in_frames, rate, r, ramp_frames, out_frames)
}

#[cfg(feature = "signalsmith-stretch")]
mod signalsmith {
    use super::integral;
    use std::marker::{PhantomData, PhantomPinned};

    // Fixed seed (fits in 32-bit `long` everywhere) so renders are deterministic
    // across runs and platforms.
    const SEED: i32 = 0x484F_434B;
    const MAX_CHANNELS: usize = 64;
    const MIN_RATE: f64 = 1_000.0;
    const MAX_RATE: f64 = 768_000.0;
    // Output frames per process() call (~5.3 ms at 48 kHz, well under
    // presetDefault's 30 ms STFT hop so the ramp updates smoothly).
    const BLOCK_FRAMES: usize = 256;
    // Leading dry prefix and raised-cosine crossfade into the stretched output.
    // Preserves the seam contract that the start of the tail is sample-exact
    // with live playback (Android joins without a crossfade).
    const DRY_MS: f64 = 10.0;
    const XFADE_MS: f64 = 20.0;

    #[repr(C)]
    struct Handle {
        _data: [u8; 0],
        _marker: PhantomData<(*mut u8, PhantomPinned)>,
    }

    extern "C" {
        fn hocket_signalsmith_new(channels: i32, sample_rate: f32, seed: i32) -> *mut Handle;
        fn hocket_signalsmith_free(handle: *mut Handle);
        fn hocket_signalsmith_input_latency(handle: *const Handle) -> i32;
        fn hocket_signalsmith_output_latency(handle: *const Handle) -> i32;
        fn hocket_signalsmith_output_seek(
            handle: *mut Handle,
            input: *const f32,
            in_frames: usize,
            seek_len: i32,
        ) -> bool;
        fn hocket_signalsmith_process(
            handle: *mut Handle,
            input: *const f32,
            in_frames: usize,
            in_offset: usize,
            in_len: i32,
            output: *mut f32,
            out_frames: usize,
            out_offset: usize,
            out_len: i32,
        ) -> bool;
    }

    struct Stretcher {
        ptr: *mut Handle,
        channels: usize,
    }

    impl Stretcher {
        fn new(channels: usize, rate: f64) -> Option<Self> {
            if channels == 0 || channels > MAX_CHANNELS || !(MIN_RATE..=MAX_RATE).contains(&rate) {
                return None;
            }
            let ch = i32::try_from(channels).ok()?;
            let ptr = unsafe { hocket_signalsmith_new(ch, rate as f32, SEED) };
            if ptr.is_null() {
                None
            } else {
                Some(Self { ptr, channels })
            }
        }

        fn input_latency(&self) -> usize {
            unsafe { hocket_signalsmith_input_latency(self.ptr) }.max(0) as usize
        }

        fn output_latency(&self) -> usize {
            unsafe { hocket_signalsmith_output_latency(self.ptr) }.max(0) as usize
        }

        fn output_seek(&mut self, input: &[f32], in_frames: usize, seek_len: usize) -> bool {
            assert!(in_frames
                .checked_mul(self.channels)
                .is_some_and(|n| n <= input.len()));
            let Ok(len) = i32::try_from(seek_len) else {
                return false;
            };
            unsafe { hocket_signalsmith_output_seek(self.ptr, input.as_ptr(), in_frames, len) }
        }

        #[allow(clippy::too_many_arguments)]
        fn process(
            &mut self,
            input: &[f32],
            in_frames: usize,
            in_offset: usize,
            in_len: usize,
            output: &mut [f32],
            out_frames: usize,
            out_offset: usize,
            out_len: usize,
        ) -> bool {
            assert!(in_frames
                .checked_mul(self.channels)
                .is_some_and(|n| n <= input.len()));
            assert!(out_frames
                .checked_mul(self.channels)
                .is_some_and(|n| n <= output.len()));
            assert!(out_offset
                .checked_add(out_len)
                .is_some_and(|end| end <= out_frames));
            let (Ok(in_len), Ok(out_len)) = (i32::try_from(in_len), i32::try_from(out_len)) else {
                return false;
            };
            unsafe {
                hocket_signalsmith_process(
                    self.ptr,
                    input.as_ptr(),
                    in_frames,
                    in_offset,
                    in_len,
                    output.as_mut_ptr(),
                    out_frames,
                    out_offset,
                    out_len,
                )
            }
        }
    }

    impl Drop for Stretcher {
        fn drop(&mut self) {
            unsafe { hocket_signalsmith_free(self.ptr) };
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stretch(
        input: &[f32],
        channels: usize,
        in_frames: usize,
        rate: f64,
        r: f64,
        ramp_frames: f64,
        out_frames: usize,
        out_samples: usize,
    ) -> Option<Vec<f32>> {
        let mut stretcher = Stretcher::new(channels, rate)?;
        let in_lat = stretcher.input_latency();
        let out_lat = stretcher.output_latency();
        if in_lat == 0 || out_lat == 0 {
            return None;
        }

        // At output frame `t_out`, the stretcher has consumed up to
        // `in_lat + round(integral(t_out + out_lat))` input frames.
        let seek_surplus = integral(r, ramp_frames, out_lat as f64).round() as usize;
        let seek_len = in_lat.checked_add(seek_surplus)?;
        if !stretcher.output_seek(input, in_frames, seek_len) {
            return None;
        }

        let mut out = vec![0.0f32; out_samples];
        let mut in_cursor = seek_len;
        let mut out_pos = 0usize;
        while out_pos < out_frames {
            let out_next = out_pos.saturating_add(BLOCK_FRAMES).min(out_frames);
            let out_n = out_next - out_pos;
            let in_pos_f = integral(r, ramp_frames, out_next as f64 + out_lat as f64).round();
            if !in_pos_f.is_finite() || in_pos_f < 0.0 || in_pos_f > usize::MAX as f64 {
                return None;
            }
            let in_next = in_lat.checked_add(in_pos_f as usize)?;
            let in_n = in_next.saturating_sub(in_cursor);
            if !stretcher.process(
                input, in_frames, in_cursor, in_n, &mut out, out_frames, out_pos, out_n,
            ) {
                return None;
            }
            in_cursor = in_cursor.checked_add(in_n)?;
            out_pos = out_next;
        }

        // Seam blend: keep the leading DRY_MS bit-identical to the input, then
        // raised-cosine crossfade into the stretched output over XFADE_MS.
        // During a ramp, the ratio here is still ~1.0 so dry and wet align.
        let dry_frames = ((DRY_MS * rate / 1000.0).round() as usize).min(out_frames);
        let xfade_frames = (XFADE_MS * rate / 1000.0).round() as usize;
        let dry_copy = dry_frames.min(in_frames);
        out[..dry_copy * channels].copy_from_slice(&input[..dry_copy * channels]);
        if dry_copy < dry_frames {
            out[dry_copy * channels..dry_frames * channels].fill(0.0);
        }

        let xfade_end = dry_frames.saturating_add(xfade_frames).min(out_frames);
        if xfade_frames > 0 {
            for f in dry_frames..xfade_end {
                let p = (f - dry_frames) as f64 / xfade_frames as f64;
                let wet_w = (0.5 - 0.5 * (std::f64::consts::PI * p).cos()) as f32;
                let dry_w = 1.0 - wet_w;
                let base = f * channels;
                if f < in_frames {
                    for c in 0..channels {
                        out[base + c] = dry_w * input[base + c] + wet_w * out[base + c];
                    }
                } else {
                    for c in 0..channels {
                        out[base + c] *= wet_w;
                    }
                }
            }
        }

        Some(out)
    }
}

fn stretch_wsola(
    input: &[f32],
    channels: usize,
    in_frames: usize,
    rate: f64,
    r: f64,
    ramp_frames: f64,
    out_frames: usize,
) -> Vec<f32> {
    let n = (((WINDOW_MS * rate / 1000.0) as usize) / 2 * 2).max(16);
    let hop = n / 2;
    let tol = ((TOLERANCE_MS * rate / 1000.0) as usize).max(1);
    let min_jump = ((MIN_JUMP_MS * rate / 1000.0) as usize).min(tol / 2);
    // Periodic Hann: overlapping by half, the windows sum to exactly 1.
    let window: Vec<f32> = (0..n)
        .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()) as f32)
        .collect();
    let mono: Vec<f32> = input
        .chunks_exact(channels)
        .map(|f| f.iter().sum::<f32>())
        .collect();
    let mono_at = |i: usize| mono.get(i).copied().unwrap_or(0.0);

    let buf_samples = out_frames
        .checked_add(n)
        .and_then(|f| f.checked_mul(channels))
        .expect("stretch output size overflow");
    let mut out = vec![0.0f32; buf_samples];
    let mut prev: usize = 0;
    let mut k = 0usize;
    while k * hop < out_frames {
        let nominal = integral(r, ramp_frames, (k * hop) as f64).round() as usize;
        let pos = if k == 0 {
            0
        } else {
            let natural = prev + hop;
            best_offset(&mono_at, natural, nominal, tol, min_jump, hop)
        };
        let out_base = k * hop;
        for (i, &wi) in window.iter().enumerate() {
            // The first frame is flat on its leading half so the tail starts
            // exactly where normal playback left off.
            let w = if k == 0 && i < hop { 1.0 } else { wi };
            let src = pos + i;
            if src >= in_frames {
                break;
            }
            let o = (out_base + i) * channels;
            let s = src * channels;
            for c in 0..channels {
                out[o + c] += w * input[s + c];
            }
        }
        prev = pos;
        k += 1;
    }
    out.truncate(out_frames * channels);
    out
}

/// The candidate start in `nominal ± tol` whose first `len` frames best
/// match the natural continuation at `natural` (normalised cross-correlation
/// on the mono mix; coarse decimated search, then a fine one around the best).
///
/// When `natural` stays inside `nominal ± tol`, return it unchanged (bit-exact).
/// Once it leaves the window, exclude candidates within `min_jump` of `natural`
/// so the splice jumps to a full waveform match instead of riding the edge of
/// the window at a tiny offset (which acts as a sweeping comb filter).
fn best_offset(
    mono: &impl Fn(usize) -> f32,
    natural: usize,
    nominal: usize,
    tol: usize,
    min_jump: usize,
    len: usize,
) -> usize {
    let lo = nominal.saturating_sub(tol);
    let hi = nominal + tol;
    if natural >= lo && natural <= hi {
        return natural;
    }
    let (search_lo, search_hi) = if natural < lo {
        ((natural + min_jump).max(lo).min(hi), hi)
    } else {
        (lo, natural.saturating_sub(min_jump).min(hi).max(lo))
    };
    let score = |cand: usize, step: usize| -> f64 {
        let (mut xy, mut xx, mut yy) = (0.0f64, 0.0f64, 0.0f64);
        let mut i = 0;
        while i < len {
            let x = mono(cand + i) as f64;
            let y = mono(natural + i) as f64;
            xy += x * y;
            xx += x * x;
            yy += y * y;
            i += step;
        }
        if xx <= 1e-12 || yy <= 1e-12 {
            // Silence: no preference, other than staying on the nominal path.
            return 0.0;
        }
        xy / (xx * yy).sqrt()
    };
    let pick = |range: &mut dyn Iterator<Item = usize>, step: usize| -> usize {
        let mut best = nominal.clamp(search_lo, search_hi);
        let mut best_score = f64::NEG_INFINITY;
        for cand in range {
            let s = score(cand, step);
            // Ties go to the candidate nearest the nominal position.
            let closer = cand.abs_diff(nominal) < best.abs_diff(nominal);
            if s > best_score + 1e-9 || ((s - best_score).abs() <= 1e-9 && closer) {
                best = cand;
                best_score = s;
            }
        }
        best
    };
    let coarse = pick(&mut (search_lo..=search_hi).step_by(COARSE), COARSE);
    let fine_lo = coarse.saturating_sub(COARSE - 1).max(search_lo);
    let fine_hi = (coarse + COARSE - 1).min(search_hi);
    pick(&mut (fine_lo..=fine_hi), 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// Mono click track: a 1 kHz burst with a 15 ms decay every `period_ms`.
    fn clicks(period_ms: f64, total_ms: f64) -> Vec<f32> {
        let frames = (total_ms * RATE as f64 / 1000.0) as usize;
        let period = period_ms * RATE as f64 / 1000.0;
        (0..frames)
            .map(|i| {
                let t = (i as f64 % period) / RATE as f64;
                (0.8 * (-t / 0.015).exp() * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()) as f32
            })
            .collect()
    }

    /// Onset times (ms) of bursts: envelope crossing half of full scale after quiet.
    fn onsets(x: &[f32]) -> Vec<f64> {
        let mut out = Vec::new();
        let mut env = 0.0f32;
        let mut armed = true;
        for (i, s) in x.iter().enumerate() {
            env = env.max(s.abs()) * 0.999;
            if armed && env > 0.4 {
                out.push(i as f64 * 1000.0 / RATE as f64);
                armed = false;
            }
            if env < 0.05 {
                armed = true;
            }
        }
        out
    }

    #[test]
    fn source_integral() {
        let t = TempoRamp {
            ratio_end: 1.05,
            ramp_ms: 2_000,
        };
        // ratio_end is an f32: 1.05 is stored as 1.04999995.
        assert!((source_ms(Some(&t), 2_000.0) - 2_050.0).abs() < 1e-3);
        assert!((source_ms(Some(&t), 4_000.0) - 4_150.0).abs() < 1e-3);
        assert!((source_ms(None, 4_000.0) - 4_000.0).abs() < 1e-9);
        assert!((ratio_at(Some(&t), 1_000.0) - 1.025).abs() < 1e-6);
        assert!((ratio_at(Some(&t), 9_000.0) - 1.05).abs() < 1e-6);
    }

    #[test]
    fn unity_is_identity() {
        let x = clicks(500.0, 2_000.0);
        let y = stretch(&x, 1, RATE, None, x.len() + 100);
        assert_eq!(&y[..x.len()], &x[..]);
        assert!(y[x.len()..].iter().all(|&s| s == 0.0));
    }

    #[test]
    fn constant_ratio_moves_the_beats() {
        // 120 BPM sped up 5 %: beats every 476.2 ms.
        let x = clicks(500.0, 20_000.0);
        let t = TempoRamp {
            ratio_end: 1.05,
            ramp_ms: 0,
        };
        let out_frames = (15_000.0 * RATE as f64 / 1000.0) as usize;
        let y = stretch(&x, 1, RATE, Some(&t), out_frames);
        assert_eq!(y.len(), out_frames);
        assert!(y.iter().all(|s| s.is_finite()));
        let on = onsets(&y);
        assert!(on.len() >= 30, "{} onsets", on.len());
        let gaps: Vec<f64> = on.windows(2).map(|w| w[1] - w[0]).collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
        assert!((mean - 500.0 / 1.05).abs() < 2.0, "mean spacing {mean}");
        for g in &gaps {
            assert!((g - 500.0 / 1.05).abs() < 12.0, "gap {g}");
        }
        // Beat n lands where the integral says it should.
        let expected_last = (on.len() - 1) as f64 * 500.0 / 1.05;
        assert!((on[on.len() - 1] - on[0] - expected_last).abs() < 12.0);
    }

    #[test]
    fn slowing_down_also_works() {
        let x = clicks(500.0, 20_000.0);
        let t = TempoRamp {
            ratio_end: 0.95,
            ramp_ms: 0,
        };
        let y = stretch(&x, 1, RATE, Some(&t), 15 * RATE as usize);
        let on = onsets(&y);
        let gaps: Vec<f64> = on.windows(2).map(|w| w[1] - w[0]).collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
        assert!((mean - 500.0 / 0.95).abs() < 2.0, "mean spacing {mean}");
    }

    #[test]
    fn ramped_ratio_follows_the_integral() {
        let x = clicks(500.0, 30_000.0);
        let t = TempoRamp {
            ratio_end: 1.06,
            ramp_ms: 8_000,
        };
        let y = stretch(&x, 1, RATE, Some(&t), 20 * RATE as usize);
        let on = onsets(&y);
        // Each output onset maps back to a source beat on the 500 ms grid.
        for o in &on {
            let src = source_ms(Some(&t), *o);
            let off = (src / 500.0 - (src / 500.0).round()).abs() * 500.0;
            assert!(off < 12.0, "onset {o} maps to source {src}");
        }
        // Early gaps are near 500 ms, late ones near 500/1.06.
        let gaps: Vec<f64> = on.windows(2).map(|w| w[1] - w[0]).collect();
        assert!((gaps[0] - 500.0).abs() < 15.0, "{}", gaps[0]);
        let last = gaps[gaps.len() - 1];
        assert!((last - 500.0 / 1.06).abs() < 15.0, "{last}");
    }

    #[test]
    fn stereo_and_short_input() {
        let mono = clicks(500.0, 1_000.0);
        let stereo: Vec<f32> = mono.iter().flat_map(|&s| [s, -s]).collect();
        let t = TempoRamp {
            ratio_end: 1.04,
            ramp_ms: 500,
        };
        // Asking for more than the input holds pads with silence.
        let y = stretch(&stereo, 2, RATE, Some(&t), 2 * RATE as usize);
        assert_eq!(y.len(), 4 * RATE as usize);
        assert!(y.iter().all(|s| s.is_finite()));
        assert!(y[y.len() - 2_000..].iter().all(|&s| s == 0.0));
        // Channels stay channels (anti-phase symmetry preserved to near float precision).
        let max_sum = y
            .as_chunks::<2>()
            .0
            .iter()
            .map(|f| (f[0] + f[1]).abs())
            .fold(0.0f32, f32::max);
        assert!(max_sum < 1e-3, "max |L+R| = {max_sum}");
        // Start is seamless: the leading prefix is the input itself.
        assert_eq!(&y[..400], &stereo[..400]);
    }

    #[test]
    fn deterministic_output() {
        let x = clicks(500.0, 4_000.0);
        let t = TempoRamp {
            ratio_end: 1.05,
            ramp_ms: 1_000,
        };
        let a = stretch(&x, 1, RATE, Some(&t), 3 * RATE as usize);
        let b = stretch(&x, 1, RATE, Some(&t), 3 * RATE as usize);
        assert_eq!(a, b);
    }

    #[test]
    fn edge_cases_short_multichannel_silence_and_rates() {
        let t = TempoRamp {
            ratio_end: 1.05,
            ramp_ms: 500,
        };
        let x = clicks(500.0, 2_000.0);

        // Short output (< 10 ms dry prefix and inside the 10..30 ms crossfade).
        let short_dry = stretch(&x, 1, RATE, Some(&t), 200);
        assert_eq!(short_dry, &x[..200]);
        let short_xfade = stretch(&x, 1, RATE, Some(&t), 1_000);
        assert_eq!(short_xfade.len(), 1_000);
        assert_eq!(&short_xfade[..480], &x[..480]);
        assert!(short_xfade.iter().all(|s| s.is_finite()));

        // Short input (< 10 ms) stretched to a longer output pads cleanly.
        let tiny_in = stretch(&x[..100], 1, RATE, Some(&t), 2_000);
        assert_eq!(tiny_in.len(), 2_000);
        assert_eq!(&tiny_in[..100], &x[..100]);
        assert!(tiny_in.iter().all(|s| s.is_finite()));

        // Extended silence (> 240 ms) followed by audio exercises silence bypass + recovery.
        let mut sil_then_audio = vec![0.0f32; RATE as usize]; // 1 s silence
        sil_then_audio.extend_from_slice(&clicks(500.0, 2_000.0));
        let y_sil = stretch(&sil_then_audio, 1, RATE, Some(&t), 2 * RATE as usize);
        assert_eq!(y_sil.len(), 2 * RATE as usize);
        assert!(y_sil.iter().all(|s| s.is_finite()));
        assert!(y_sil[RATE as usize..].iter().any(|&s| s.abs() > 0.2));

        // Multichannel (6 ch) preserves exact length and stays finite.
        let ch6: Vec<f32> = x[..RATE as usize]
            .iter()
            .flat_map(|&s| [s, -s, s * 0.5, 0.0, s * 0.25, -s * 0.25])
            .collect();
        let y6 = stretch(&ch6, 6, RATE, Some(&t), RATE as usize / 2);
        assert_eq!(y6.len(), (RATE as usize / 2) * 6);
        assert!(y6.iter().all(|s| s.is_finite()));

        // Low, high, and out-of-range sample rates (latter falls back cleanly to WSOLA).
        for rate in [8_000u32, 192_000, 500] {
            let y_rate = stretch(&x[..4_000], 1, rate, Some(&t), 2_000);
            assert_eq!(y_rate.len(), 2_000);
            assert!(y_rate.iter().all(|s| s.is_finite()));
        }

        // NaN in input never crashes or indexes out of bounds.
        let mut with_nan = x[..8_000].to_vec();
        with_nan[2_000] = f32::NAN;
        let y_nan = stretch(&with_nan, 1, RATE, Some(&t), 4_000);
        assert_eq!(y_nan.len(), 4_000);
    }

    #[test]
    fn wsola_fallback_tracks_ramp_without_edge_riding() {
        let x = clicks(500.0, 20_000.0);
        let y = stretch_wsola(
            &x,
            1,
            x.len(),
            RATE as f64,
            1.06,
            6.0 * RATE as f64,
            15 * RATE as usize,
        );
        assert_eq!(y.len(), 15 * RATE as usize);
        let on = onsets(&y);
        assert!(on.len() >= 28, "{} onsets", on.len());
        let t = TempoRamp {
            ratio_end: 1.06,
            ramp_ms: 6_000,
        };
        for o in &on {
            let src = source_ms(Some(&t), *o);
            let off = (src / 500.0 - (src / 500.0).round()).abs() * 500.0;
            assert!(off < 18.0, "onset {o} maps to source {src}");
        }
    }
}
