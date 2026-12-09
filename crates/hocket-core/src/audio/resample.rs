//! Sample-rate conversion (rubato windowed-sinc) between a source's rate
//! and the output stream's rate, plus channel-count adaptation.
//!
//! The converter is fixed-input-size: interleaved frames are accumulated
//! until a chunk is full, converted, and appended to the output as
//! interleaved frames again. [`Resampler::flush`] pads the last partial chunk
//! so the tail of a track isn't lost at a transition.

use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{
    Async, FixedAsync, Indexing, Resampler as _, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};

/// Input chunk in frames.
pub const CHUNK_FRAMES: usize = 1024;

#[derive(Debug, Clone, thiserror::Error)]
#[error("resampler: {0}")]
pub struct ResampleError(String);

pub struct Resampler {
    inner: Async<f32>,
    channels: usize,
    in_rate: u32,
    out_rate: u32,
    pending: Vec<Vec<f32>>,
    pending_frames: usize,
    out_planar: Vec<Vec<f32>>,
    /// Frames of input accepted but not yet produced as output (latency).
    latency_in_frames: usize,
    /// Output frames of filter delay still to drop at the start of a run.
    delay_to_skip: usize,
    /// Filter delay in output frames (what a flush has to produce).
    delay_out: usize,
    /// Input frames accepted and output frames emitted since the last
    /// reset, so a flush can emit exactly `round(in × ratio)` in total.
    in_frames: u64,
    out_frames: u64,
}

impl std::fmt::Debug for Resampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resampler")
            .field("in_rate", &self.in_rate)
            .field("out_rate", &self.out_rate)
            .field("channels", &self.channels)
            .finish()
    }
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: usize) -> Result<Self, ResampleError> {
        let channels = channels.max(1);
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: Some(0.95),
            oversampling_factor: 128,
            interpolation: SincInterpolationType::Linear,
            window: WindowFunction::BlackmanHarris2,
        };
        let ratio = f64::from(out_rate) / f64::from(in_rate);
        let inner = Async::<f32>::new_sinc(
            ratio,
            1.0,
            &params,
            CHUNK_FRAMES,
            channels,
            FixedAsync::Input,
        )
        .map_err(|e| ResampleError(e.to_string()))?;
        let out_planar = vec![vec![0.0; inner.output_frames_max()]; channels];
        let delay_out = inner.output_delay();
        Ok(Self {
            inner,
            channels,
            in_rate,
            out_rate,
            pending: vec![Vec::with_capacity(CHUNK_FRAMES); channels],
            pending_frames: 0,
            out_planar,
            latency_in_frames: 0,
            delay_to_skip: delay_out,
            delay_out,
            in_frames: 0,
            out_frames: 0,
        })
    }

    pub fn ratio(&self) -> f64 {
        f64::from(self.out_rate) / f64::from(self.in_rate)
    }

    /// Input frames buffered inside (pending chunk plus filter delay), for
    /// position accounting.
    pub fn latency_in_frames(&self) -> usize {
        self.pending_frames + self.latency_in_frames
    }

    pub fn reset(&mut self) {
        self.inner.reset();
        for p in &mut self.pending {
            p.clear();
        }
        self.pending_frames = 0;
        self.latency_in_frames = 0;
        self.delay_to_skip = self.delay_out;
        self.in_frames = 0;
        self.out_frames = 0;
    }

    /// Feed interleaved frames; converted interleaved frames are appended to
    /// `out`.
    pub fn process(
        &mut self,
        interleaved: &[f32],
        out: &mut Vec<f32>,
    ) -> Result<(), ResampleError> {
        for frame in interleaved.chunks_exact(self.channels) {
            for (ch, s) in frame.iter().enumerate() {
                self.pending[ch].push(*s);
            }
            self.pending_frames += 1;
            self.in_frames += 1;
            if self.pending_frames == CHUNK_FRAMES {
                self.run_chunk(out)?;
            }
        }
        Ok(())
    }

    fn run_chunk(&mut self, out: &mut Vec<f32>) -> Result<(), ResampleError> {
        let (used, produced) = self.convert(CHUNK_FRAMES, None)?;
        debug_assert_eq!(used, CHUNK_FRAMES);
        self.latency_in_frames = (self.delay_out as f64 / self.ratio()) as usize;
        self.interleave(produced, out);
        for p in &mut self.pending {
            p.clear();
        }
        self.pending_frames = 0;
        Ok(())
    }

    /// Convert the first `frames` pending frames into `out_planar`: (input
    /// frames used, output frames produced).
    fn convert(
        &mut self,
        frames: usize,
        indexing: Option<&Indexing>,
    ) -> Result<(usize, usize), ResampleError> {
        let err = |e: &dyn std::fmt::Display| ResampleError(e.to_string());
        let input = SequentialSliceOfVecs::new(&self.pending, self.channels, frames)
            .map_err(|e| err(&e))?;
        let out_frames = self.out_planar[0].len();
        let mut output =
            SequentialSliceOfVecs::new_mut(&mut self.out_planar, self.channels, out_frames)
                .map_err(|e| err(&e))?;
        self.inner
            .process_into_buffer(&input, &mut output, indexing)
            .map_err(|e| err(&e))
    }

    /// Append `frames` converted frames, dropping the filter's start-up
    /// delay first so the output lines up with the input sample for sample.
    fn interleave(&mut self, frames: usize, out: &mut Vec<f32>) {
        let skip = self.delay_to_skip.min(frames);
        self.delay_to_skip -= skip;
        self.out_frames += (frames - skip) as u64;
        out.reserve((frames - skip) * self.channels);
        for i in skip..frames {
            for plane in self.out_planar.iter().take(self.channels) {
                out.push(plane[i]);
            }
        }
    }

    /// Convert whatever is pending (zero-padded) and drain the filter,
    /// emitting exactly the output that corresponds to real input (the
    /// padding chunk's tail is dropped) so a track's length is preserved
    /// across the transition.
    pub fn flush(&mut self, out: &mut Vec<f32>) -> Result<(), ResampleError> {
        let target = (self.in_frames as f64 * self.ratio()).round() as u64;
        let mut remaining = target.saturating_sub(self.out_frames) as usize;
        if self.pending_frames > 0 {
            let partial = Indexing::new().partial_len(self.pending_frames);
            let (_, produced) = self.convert(self.pending_frames, Some(&partial))?;
            let keep = produced.min(remaining);
            self.interleave(keep, out);
            remaining -= keep;
            for p in &mut self.pending {
                p.clear();
            }
            self.pending_frames = 0;
        }
        while remaining > 0 {
            // A chunk of pure silence drains the filter.
            let silence = Indexing::new().partial_len(0);
            let (_, produced) = self.convert(0, Some(&silence))?;
            if produced == 0 {
                break;
            }
            let keep = produced.min(remaining);
            self.interleave(keep, out);
            remaining -= keep;
        }
        self.latency_in_frames = 0;
        Ok(())
    }
}

/// Adapt interleaved `input` with `in_ch` channels to `out_ch` channels,
/// appending to `out`. Mono is duplicated, extra channels are averaged
/// into the first `out_ch` (stereo from 5.1 keeps L/R and folds C/surrounds
/// in at −3 dB), missing channels are zero.
pub fn remap_channels(input: &[f32], in_ch: usize, out_ch: usize, out: &mut Vec<f32>) {
    let in_ch = in_ch.max(1);
    let out_ch = out_ch.max(1);
    if in_ch == out_ch {
        out.extend_from_slice(input);
        return;
    }
    for frame in input.chunks_exact(in_ch) {
        match (in_ch, out_ch) {
            (1, n) => {
                for _ in 0..n {
                    out.push(frame[0]);
                }
            }
            (2, 1) => out.push((frame[0] + frame[1]) * 0.5),
            (i, 2) if i >= 3 => {
                // L R C (LFE) Ls Rs ...: fold centre and surrounds.
                let c = if i >= 3 {
                    frame[2] * std::f32::consts::FRAC_1_SQRT_2
                } else {
                    0.0
                };
                let ls = if i >= 5 {
                    frame[i - 2] * std::f32::consts::FRAC_1_SQRT_2
                } else {
                    0.0
                };
                let rs = if i >= 6 {
                    frame[i - 1] * std::f32::consts::FRAC_1_SQRT_2
                } else {
                    0.0
                };
                out.push(frame[0] + c + ls);
                out.push(frame[1] + c + rs);
            }
            (i, n) if i > n => {
                out.extend_from_slice(&frame[..n]);
            }
            (i, n) => {
                out.extend_from_slice(frame);
                for _ in i..n {
                    out.push(0.0);
                }
            }
        }
    }
}

/// Convert a whole interleaved buffer from `in_ch` channels at `in_rate` to
/// `out_ch` channels at `out_rate` (one shot: `round(frames × ratio)` frames
/// out, aligned with the input). Same rate and channels return a copy.
pub fn convert(
    input: &[f32],
    in_ch: usize,
    in_rate: u32,
    out_ch: usize,
    out_rate: u32,
) -> Result<Vec<f32>, ResampleError> {
    let in_ch = in_ch.max(1);
    let out_ch = out_ch.max(1);
    let mut mapped = Vec::with_capacity(input.len() / in_ch * out_ch);
    remap_channels(input, in_ch, out_ch, &mut mapped);
    if in_rate == out_rate || in_rate == 0 || out_rate == 0 {
        return Ok(mapped);
    }
    let mut r = Resampler::new(in_rate, out_rate, out_ch)?;
    let mut out = Vec::with_capacity(
        ((mapped.len() / out_ch) as f64 * r.ratio()).ceil() as usize * out_ch + out_ch,
    );
    r.process(&mapped, &mut out)?;
    r.flush(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn convert_keeps_length_and_maps_channels() {
        let mono: Vec<f32> = (0..44_100)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / 44_100.0).sin() as f32 * 0.5)
            .collect();
        let out = convert(&mono, 1, 44_100, 2, 48_000).unwrap();
        assert_eq!(out.len(), 48_000 * 2);
        let same = convert(&mono, 1, 44_100, 1, 44_100).unwrap();
        assert_eq!(same, mono);
        // The middle of the converted sine still peaks near 0.5.
        let peak = out[20_000..80_000].iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
    }

    fn sine(freq: f64, rate: u32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (2.0 * PI * freq * i as f64 / f64::from(rate)).sin() as f32;
                [s, s]
            })
            .collect()
    }

    #[test]
    fn converts_44k_to_48k_preserving_a_tone() {
        let mut r = Resampler::new(44_100, 48_000, 2).unwrap();
        let input = sine(1000.0, 44_100, 44_100);
        let mut out = Vec::new();
        r.process(&input, &mut out).unwrap();
        r.flush(&mut out).unwrap();
        let frames = out.len() / 2;
        assert_eq!(frames, 48_000, "exactly round(in × ratio) frames");
        // Alignment: the first output frames are signal, not filter delay.
        let head_energy: f32 = out[..2 * 96].iter().map(|v| v * v).sum();
        assert!(head_energy > 0.5, "{head_energy}");
        // Zero crossings of the middle second-half: 1 kHz → ~2000 crossings per second.
        let mid = &out[2 * 10_000..2 * 40_000];
        let crossings = mid
            .chunks_exact(2)
            .map(|f| f[0])
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count();
        let seconds = 30_000.0 / 48_000.0;
        let est = crossings as f64 / seconds / 2.0;
        assert!((est - 1000.0).abs() < 15.0, "{est}");
        assert!(out.iter().all(|v| v.abs() <= 1.05));
    }

    #[test]
    fn reset_clears_pending() {
        let mut r = Resampler::new(48_000, 44_100, 1).unwrap();
        r.process(&[0.5; 100], &mut Vec::new()).unwrap();
        assert_eq!(r.latency_in_frames(), 100);
        r.reset();
        assert_eq!(r.latency_in_frames(), 0);
        assert!((r.ratio() - 0.91875).abs() < 1e-9);
    }

    #[test]
    fn channel_remapping() {
        let mut out = Vec::new();
        remap_channels(&[0.1, 0.2], 1, 2, &mut out);
        assert_eq!(out, vec![0.1, 0.1, 0.2, 0.2]);
        out.clear();
        remap_channels(&[0.2, 0.4], 2, 1, &mut out);
        assert!((out[0] - 0.3).abs() < 1e-6);
        out.clear();
        remap_channels(&[1.0, 2.0, 0.0, 9.0, 0.0, 0.0], 6, 2, &mut out);
        assert_eq!(out, vec![1.0, 2.0]);
        out.clear();
        remap_channels(&[1.0, 2.0], 2, 4, &mut out);
        assert_eq!(out, vec![1.0, 2.0, 0.0, 0.0]);
        out.clear();
        remap_channels(&[1.0, 2.0, 3.0], 3, 3, &mut out);
        assert_eq!(out, vec![1.0, 2.0, 3.0]);
        out.clear();
        remap_channels(&[1.0, 2.0, 3.0, 4.0], 4, 3, &mut out);
        assert_eq!(out, vec![1.0, 2.0, 3.0]);
    }
}
