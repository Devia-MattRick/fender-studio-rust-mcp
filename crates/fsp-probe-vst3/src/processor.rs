//! Real-time safe, zero-allocation, lock-free audio probe processor.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// Sample-accurate host transport context (mirrors `Steinberg::Vst::ProcessContext`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TransportContext {
    pub sample_rate: f64,
    pub tempo_bpm: f64,
    pub project_time_samples: i64,
    pub project_time_music_beats: f64,
    pub playing: bool,
    pub recording: bool,
}

/// Immutable telemetry snapshot served over localhost to `fsp-mcp` / `fsp-cli`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeTelemetrySnapshot {
    pub blocks_processed: u64,
    pub sample_rate: f64,
    pub tempo_bpm: f64,
    pub project_time_music_beats: f64,
    pub playing: bool,
    pub recording: bool,
    pub peak_left_dbfs: f32,
    pub peak_right_dbfs: f32,
    pub rms_left_dbfs: f32,
    pub rms_right_dbfs: f32,
    pub stereo_correlation: f32,
    pub clipped_samples: u64,
}

/// Shared lock-free atomic telemetry state between Audio Thread (writer) and Network Thread (reader).
#[derive(Debug)]
pub struct SharedProbeState {
    blocks_processed: AtomicU64,
    sample_rate_bits: AtomicU64,
    tempo_bpm_bits: AtomicU64,
    beats_bits: AtomicU64,
    playing: AtomicBool,
    recording: AtomicBool,
    peak_left_bits: AtomicU32,
    peak_right_bits: AtomicU32,
    rms_left_bits: AtomicU32,
    rms_right_bits: AtomicU32,
    correlation_bits: AtomicU32,
    clipped_samples: AtomicU64,
}

impl Default for SharedProbeState {
    fn default() -> Self {
        Self {
            blocks_processed: AtomicU64::new(0),
            sample_rate_bits: AtomicU64::new(48_000.0_f64.to_bits()),
            tempo_bpm_bits: AtomicU64::new(120.0_f64.to_bits()),
            beats_bits: AtomicU64::new(0.0_f64.to_bits()),
            playing: AtomicBool::new(false),
            recording: AtomicBool::new(false),
            peak_left_bits: AtomicU32::new(0.0_f32.to_bits()),
            peak_right_bits: AtomicU32::new(0.0_f32.to_bits()),
            rms_left_bits: AtomicU32::new(0.0_f32.to_bits()),
            rms_right_bits: AtomicU32::new(0.0_f32.to_bits()),
            correlation_bits: AtomicU32::new(1.0_f32.to_bits()),
            clipped_samples: AtomicU64::new(0),
        }
    }
}

impl SharedProbeState {
    /// Take a lock-free telemetry snapshot for JSON serialization on the network thread.
    pub fn snapshot(&self) -> ProbeTelemetrySnapshot {
        let peak_l = f32::from_bits(self.peak_left_bits.load(Ordering::Relaxed));
        let peak_r = f32::from_bits(self.peak_right_bits.load(Ordering::Relaxed));
        let rms_l = f32::from_bits(self.rms_left_bits.load(Ordering::Relaxed));
        let rms_r = f32::from_bits(self.rms_right_bits.load(Ordering::Relaxed));

        ProbeTelemetrySnapshot {
            blocks_processed: self.blocks_processed.load(Ordering::Acquire),
            sample_rate: f64::from_bits(self.sample_rate_bits.load(Ordering::Relaxed)),
            tempo_bpm: f64::from_bits(self.tempo_bpm_bits.load(Ordering::Relaxed)),
            project_time_music_beats: f64::from_bits(self.beats_bits.load(Ordering::Relaxed)),
            playing: self.playing.load(Ordering::Relaxed),
            recording: self.recording.load(Ordering::Relaxed),
            peak_left_dbfs: linear_to_dbfs(peak_l),
            peak_right_dbfs: linear_to_dbfs(peak_r),
            rms_left_dbfs: linear_to_dbfs(rms_l),
            rms_right_dbfs: linear_to_dbfs(rms_r),
            stereo_correlation: f32::from_bits(self.correlation_bits.load(Ordering::Relaxed)),
            clipped_samples: self.clipped_samples.load(Ordering::Relaxed),
        }
    }
}

/// Real-time audio thread processor. Performs zero allocations and zero blocking operations.
#[derive(Debug, Clone)]
pub struct AudioProbeProcessor {
    shared: Arc<SharedProbeState>,
}

impl AudioProbeProcessor {
    /// Create a new processor backed by `shared`.
    pub fn new(shared: Arc<SharedProbeState>) -> Self {
        Self { shared }
    }

    /// Process one stereo audio block in real time (zero allocations, zero locks).
    pub fn process_block(&self, left: &[f32], right: &[f32], ctx: TransportContext) {
        let n = left.len().min(right.len());
        if n == 0 {
            return;
        }

        let mut peak_l = 0.0_f32;
        let mut peak_r = 0.0_f32;
        let mut energy_left = 0.0_f64;
        let mut energy_right = 0.0_f64;
        let mut cross_product = 0.0_f64;
        let mut clips = 0_u64;

        for i in 0..n {
            let l = left[i];
            let r = right[i];
            let al = l.abs();
            let ar = r.abs();
            if al > peak_l {
                peak_l = al;
            }
            if ar > peak_r {
                peak_r = ar;
            }
            if al >= 1.0 || ar >= 1.0 {
                clips += 1;
            }
            let ld = f64::from(l);
            let rd = f64::from(r);
            energy_left += ld * ld;
            energy_right += rd * rd;
            cross_product += ld * rd;
        }

        let inv_n = 1.0 / (n as f64);
        let rms_l = (energy_left * inv_n).sqrt() as f32;
        let rms_r = (energy_right * inv_n).sqrt() as f32;
        let denom = (energy_left * energy_right).sqrt();
        let corr = if denom > 1e-12 {
            (cross_product / denom).clamp(-1.0, 1.0) as f32
        } else {
            1.0
        };

        self.shared
            .sample_rate_bits
            .store(ctx.sample_rate.to_bits(), Ordering::Relaxed);
        self.shared
            .tempo_bpm_bits
            .store(ctx.tempo_bpm.to_bits(), Ordering::Relaxed);
        self.shared
            .beats_bits
            .store(ctx.project_time_music_beats.to_bits(), Ordering::Relaxed);
        self.shared.playing.store(ctx.playing, Ordering::Relaxed);
        self.shared
            .recording
            .store(ctx.recording, Ordering::Relaxed);
        self.shared
            .peak_left_bits
            .store(peak_l.to_bits(), Ordering::Relaxed);
        self.shared
            .peak_right_bits
            .store(peak_r.to_bits(), Ordering::Relaxed);
        self.shared
            .rms_left_bits
            .store(rms_l.to_bits(), Ordering::Relaxed);
        self.shared
            .rms_right_bits
            .store(rms_r.to_bits(), Ordering::Relaxed);
        self.shared
            .correlation_bits
            .store(corr.to_bits(), Ordering::Relaxed);
        if clips > 0 {
            self.shared
                .clipped_samples
                .fetch_add(clips, Ordering::Relaxed);
        }
        self.shared.blocks_processed.fetch_add(1, Ordering::Release);
    }
}

fn linear_to_dbfs(v: f32) -> f32 {
    if v <= 1e-7 { -144.0 } else { 20.0 * v.log10() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_calibrated_peak_rms_and_correlation_lock_free() {
        let shared = Arc::new(SharedProbeState::default());
        let proc = AudioProbeProcessor::new(Arc::clone(&shared));

        // 1 kHz stereo sine at -6 dBFS (amplitude ~0.501187)
        let amp = 10.0_f32.powf(-6.0 / 20.0);
        let n = 480;
        let left: Vec<f32> = (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * 1000.0 * (i as f32) / 48_000.0).sin())
            .collect();
        let right = left.clone();

        proc.process_block(
            &left,
            &right,
            TransportContext {
                sample_rate: 48_000.0,
                tempo_bpm: 124.0,
                project_time_samples: 480,
                project_time_music_beats: 1.0,
                playing: true,
                recording: false,
            },
        );

        let snap = shared.snapshot();
        assert_eq!(snap.blocks_processed, 1);
        assert!((snap.peak_left_dbfs - (-6.0)).abs() < 0.1);
        assert!((snap.rms_left_dbfs - (-9.01)).abs() < 0.15);
        assert!((snap.stereo_correlation - 1.0).abs() < 1e-4);
        assert_eq!(snap.clipped_samples, 0);
        assert!(snap.playing);
    }
}
