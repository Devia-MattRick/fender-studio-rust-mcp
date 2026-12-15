//! Pure MIDI CC and Pitch Bend (`Control/128`) automation curve generators.
//!
//! All generated [`CcPoint`] lists are sorted by `beat` and have normalized `value` clamped
//! to `[0.0, 1.0]`.

use std::f64::consts::PI;

use fsp_core::error::{FspError, Result};
use serde::{Deserialize, Serialize};

/// Studio Pro `Performances/*.musicx` controller identity number for Pitch Bend (`Control/128`).
pub const PITCH_BEND_CONTROL_ID: u16 = 128;

const EPS: f64 = 1e-6;

/// A single automation / controller point in part-relative beats with normalized `[0.0, 1.0]` value.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CcPoint {
    /// Position in quarter-note beats.
    pub beat: f64,
    /// Normalized value clamped to `[0.0, 1.0]`.
    pub value: f64,
}

/// Supported CC and Pitch Bend curve shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShapeKind {
    /// Linear interpolation from `from` to `to`.
    RampLinear,
    /// Exponential (`t^2`) ramp from `from` to `to`.
    RampExp,
    /// Logarithmic (`sqrt(t)`) ramp from `from` to `to`.
    RampLog,
    /// Smoothstep (`t^2 * (3 - 2t)`) S-curve from `from` to `to`.
    RampSCurve,
    /// Delayed sinusoidal vibrato over notes meeting `min_length`.
    Vibrato,
    /// Pitch-bend scoop up into each note start.
    Scoop,
    /// Pitch-bend fall down off each note end.
    Fall,
}

/// Note timing input for note-driven shapes (`Vibrato`, `Scoop`, `Fall`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NoteSpan {
    /// MIDI note number (`0..=127`).
    pub pitch: u8,
    /// Note start position in quarter-note beats.
    pub beat: f64,
    /// Note duration in quarter-note beats.
    pub length: f64,
}

/// Configuration for [`generate_vibrato`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VibratoConfig {
    /// Minimum note length in beats to receive vibrato.
    pub min_length: f64,
    /// Delay after note onset before vibrato begins, in beats.
    pub delay: f64,
    /// Oscillation rate in cycles per beat.
    pub rate: f64,
    /// Normalized amplitude in `[0.0, 1.0]` (half-swing for bipolar pitch bend, peak for CC).
    pub depth: f64,
    /// Linear fade-in duration in beats.
    pub fade_in: f64,
    /// `true` for bipolar Pitch Bend (`Control/128`, resting at `0.5`); `false` for unipolar CC (`0.0`).
    pub bipolar: bool,
}

impl Default for VibratoConfig {
    fn default() -> Self {
        Self {
            min_length: 1.0,
            delay: 0.5,
            rate: 1.5,
            depth: 0.5,
            fade_in: 0.5,
            bipolar: false,
        }
    }
}

/// Converts a 7-bit MIDI CC value (`0..=127`) to normalized `[0.0, 1.0]`.
pub fn cc_to_normalized(cc: u8) -> f64 {
    f64::from(cc.min(127)) / 127.0
}

/// Converts a pitch-bend offset in semitones over `±bend_range` to Studio Pro's 14-bit normalized `[0.0, 1.0]`.
pub fn pitch_bend_semitones_to_normalized(semitones: f64, bend_range: f64) -> f64 {
    if !semitones.is_finite() || !bend_range.is_finite() || bend_range <= 0.0 {
        return 0.5;
    }
    let raw_14bit = (8192.0 + (semitones / bend_range) * 8192.0)
        .round()
        .clamp(0.0, 16383.0);
    (raw_14bit / 16383.0).clamp(0.0, 1.0)
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

fn steps_between(a: f64, b: f64, step: f64) -> Vec<f64> {
    let count = (((b - a) / step).round() as usize).max(1);
    let mut out = Vec::with_capacity(count + 1);
    for i in 0..=count {
        out.push(a + (b - a) * (i as f64) / (count as f64));
    }
    out
}

fn curve_at(t: f64, kind: ShapeKind) -> f64 {
    let x = t.clamp(0.0, 1.0);
    match kind {
        ShapeKind::RampExp => x * x,
        ShapeKind::RampLog => x.sqrt(),
        ShapeKind::RampSCurve => x * x * (3.0 - 2.0 * x),
        ShapeKind::RampLinear | ShapeKind::Vibrato | ShapeKind::Scoop | ShapeKind::Fall => x,
    }
}

fn sort_points(mut pts: Vec<CcPoint>) -> Vec<CcPoint> {
    pts.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    pts
}

/// Generates a normalized `[0.0, 1.0]` ramp (`RampLinear`, `RampExp`, `RampLog`, or `RampSCurve`).
pub fn generate_ramp(
    kind: ShapeKind,
    from: f64,
    to: f64,
    start: f64,
    end: f64,
    step: f64,
) -> Result<Vec<CcPoint>> {
    if !matches!(
        kind,
        ShapeKind::RampLinear | ShapeKind::RampExp | ShapeKind::RampLog | ShapeKind::RampSCurve
    ) {
        return Err(FspError::validation(format!(
            "shape {kind:?} is not a ramp curve"
        )));
    }
    if ![from, to, start, end, step].iter().all(|v| v.is_finite()) {
        return Err(FspError::validation(
            "ramp parameters must be finite numbers",
        ));
    }
    if end <= start {
        return Err(FspError::validation("ramp end must be greater than start"));
    }
    if step <= 0.0 {
        return Err(FspError::validation("ramp step must be positive"));
    }

    let pts = steps_between(start, end, step)
        .into_iter()
        .map(|beat| {
            let t = (beat - start) / (end - start);
            let value = from + (to - from) * curve_at(t, kind);
            CcPoint {
                beat: round4(beat),
                value: clamp01(round4(value)),
            }
        })
        .collect();

    Ok(sort_points(pts))
}

/// Generates delayed sinusoidal vibrato points for all notes at least `cfg.min_length` long.
pub fn generate_vibrato(notes: &[NoteSpan], cfg: &VibratoConfig) -> Result<Vec<CcPoint>> {
    if ![cfg.min_length, cfg.delay, cfg.rate, cfg.depth, cfg.fade_in]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(FspError::validation(
            "vibrato parameters must be finite numbers",
        ));
    }
    if cfg.rate <= 0.0 {
        return Err(FspError::validation("vibrato rate must be positive"));
    }

    let mut sorted_notes = notes.to_vec();
    sorted_notes.sort_by(|a, b| a.beat.total_cmp(&b.beat));

    let depth = clamp01(cfg.depth);
    let rest = if cfg.bipolar { 0.5 } else { 0.0 };
    let resolution = 1.0 / (cfg.rate * 8.0);
    let mut pts = Vec::new();

    for note in sorted_notes {
        if note.length < cfg.min_length - EPS {
            continue;
        }
        let a = note.beat + cfg.delay;
        let b = note.beat + note.length;
        if b - a < resolution * 2.0 {
            continue;
        }
        pts.push(CcPoint {
            beat: round4(a),
            value: rest,
        });
        let grid = steps_between(a, b, resolution);
        for &beat in grid.iter().skip(1).take(grid.len().saturating_sub(2)) {
            let t = beat - a;
            let fade = if cfg.fade_in > 0.0 {
                (t / cfg.fade_in).min(1.0)
            } else {
                1.0
            };
            let val = if cfg.bipolar {
                0.5 + 0.5 * depth * fade * (2.0 * PI * cfg.rate * t).sin()
            } else {
                depth * fade * (1.0 - (2.0 * PI * cfg.rate * t).cos()) / 2.0
            };
            pts.push(CcPoint {
                beat: round4(beat),
                value: clamp01(round4(val)),
            });
        }
        pts.push(CcPoint {
            beat: round4(b),
            value: rest,
        });
    }

    Ok(sort_points(pts))
}

/// Generates pitch-bend scoop points (bending up from `0.5 - depth/2` to center `0.5`).
pub fn generate_scoop(notes: &[NoteSpan], depth: f64, beats: f64) -> Result<Vec<CcPoint>> {
    if !depth.is_finite() || !beats.is_finite() || beats <= 0.0 {
        return Err(FspError::validation(
            "scoop depth must be finite and beats must be positive",
        ));
    }
    let mut sorted_notes = notes.to_vec();
    sorted_notes.sort_by(|a, b| a.beat.total_cmp(&b.beat));

    let low = clamp01(0.5 - clamp01(depth) * 0.5);
    let mut pts = Vec::new();
    for note in sorted_notes {
        let len = beats.min(note.length);
        if len <= EPS {
            continue;
        }
        pts.push(CcPoint {
            beat: round4(note.beat),
            value: 0.5,
        });
        let ramp = generate_ramp(
            ShapeKind::RampLog,
            low,
            0.5,
            note.beat,
            note.beat + len,
            len / 6.0,
        )?;
        pts.extend(ramp);
    }

    Ok(sort_points(pts))
}

/// Generates pitch-bend fall points (bending down from `0.5` to `0.5 - depth/2` at note end,
/// then resetting to `0.5` just after the note ends).
pub fn generate_fall(notes: &[NoteSpan], depth: f64, beats: f64) -> Result<Vec<CcPoint>> {
    if !depth.is_finite() || !beats.is_finite() || beats <= 0.0 {
        return Err(FspError::validation(
            "fall depth must be finite and beats must be positive",
        ));
    }
    let mut sorted_notes = notes.to_vec();
    sorted_notes.sort_by(|a, b| a.beat.total_cmp(&b.beat));

    let low = clamp01(0.5 - clamp01(depth) * 0.5);
    let mut pts = Vec::new();
    for (idx, note) in sorted_notes.iter().enumerate() {
        let end = note.beat + note.length;
        let len = beats.min(note.length);
        if len <= EPS {
            continue;
        }
        let ramp = generate_ramp(ShapeKind::RampExp, 0.5, low, end - len, end, len / 6.0)?;
        pts.extend(ramp);

        let next_start = sorted_notes
            .iter()
            .skip(idx + 1)
            .find(|next| next.beat >= end - EPS)
            .map_or(f64::INFINITY, |next| next.beat);
        let gap_after = (next_start - end).max(0.0);
        let reset_offset = if gap_after > EPS {
            (gap_after / 2.0).min(0.0625)
        } else {
            0.0625
        };
        pts.push(CcPoint {
            beat: round4(end + reset_offset),
            value: 0.5,
        });
    }

    Ok(sort_points(pts))
}

/// Merges newly generated points into existing points, replacing existing points that fall
/// within the beat spans covered by `added`.
pub fn merge_points(existing: &[CcPoint], added: &[CcPoint]) -> Vec<CcPoint> {
    if added.is_empty() {
        return sort_points(existing.to_vec());
    }
    let sorted_added = sort_points(added.to_vec());
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for p in &sorted_added {
        if let Some(last) = spans.last_mut()
            && p.beat - last.1 <= 1.0
        {
            last.1 = p.beat;
        } else {
            spans.push((p.beat, p.beat));
        }
    }

    let mut out: Vec<CcPoint> = existing
        .iter()
        .copied()
        .filter(|p| {
            !spans
                .iter()
                .any(|(s, e)| p.beat >= s - EPS && p.beat <= e + EPS)
        })
        .collect();
    out.extend(sorted_added);
    sort_points(out)
}

#[cfg(test)]
mod tests {
    use super::{
        NoteSpan, ShapeKind, VibratoConfig, cc_to_normalized, generate_fall, generate_ramp,
        generate_scoop, generate_vibrato, merge_points, pitch_bend_semitones_to_normalized,
    };

    #[test]
    fn ramps_are_sorted_bounded_and_monotonic() {
        for kind in [
            ShapeKind::RampLinear,
            ShapeKind::RampExp,
            ShapeKind::RampLog,
            ShapeKind::RampSCurve,
        ] {
            let pts = generate_ramp(kind, 0.0, 1.0, 0.0, 4.0, 0.25).unwrap();
            assert!(pts.len() >= 2);
            assert!((pts.first().unwrap().value - 0.0).abs() < 1e-6);
            assert!((pts.last().unwrap().value - 1.0).abs() < 1e-6);
            for pair in pts.windows(2) {
                assert!(pair[0].beat <= pair[1].beat);
                assert!(pair[0].value <= pair[1].value + 1e-9);
                assert!((0.0..=1.0).contains(&pair[0].value));
                assert!((0.0..=1.0).contains(&pair[1].value));
            }
        }

        // Clamping out-of-range inputs stays inside [0.0, 1.0]
        let clamped = generate_ramp(ShapeKind::RampLinear, -0.5, 1.5, 0.0, 2.0, 0.5).unwrap();
        assert!(clamped.iter().all(|p| (0.0..=1.0).contains(&p.value)));
    }

    #[test]
    fn vibrato_scoop_and_fall_stay_clamped_and_sorted() {
        let notes = vec![
            NoteSpan {
                pitch: 60,
                beat: 0.0,
                length: 4.0,
            },
            NoteSpan {
                pitch: 64,
                beat: 5.0,
                length: 2.0,
            },
        ];

        let vib = generate_vibrato(&notes, &VibratoConfig::default()).unwrap();
        assert!(vib.len() >= 2);
        assert!(vib.windows(2).all(|w| w[0].beat <= w[1].beat));
        assert!(vib.iter().all(|p| (0.0..=1.0).contains(&p.value)));

        let vib_pb = generate_vibrato(
            &notes,
            &VibratoConfig {
                bipolar: true,
                depth: 0.8,
                ..VibratoConfig::default()
            },
        )
        .unwrap();
        assert!((vib_pb.first().unwrap().value - 0.5).abs() < 1e-6);
        assert!(vib_pb.iter().all(|p| (0.0..=1.0).contains(&p.value)));

        let scoop = generate_scoop(&notes, 0.6, 0.25).unwrap();
        assert!(scoop.len() >= 2);
        assert!(scoop.windows(2).all(|w| w[0].beat <= w[1].beat));
        assert!(scoop.iter().all(|p| (0.0..=1.0).contains(&p.value)));

        let fall = generate_fall(&notes, 0.8, 0.5).unwrap();
        assert!(fall.len() >= 2);
        assert!(fall.windows(2).all(|w| w[0].beat <= w[1].beat));
        assert!((fall.last().unwrap().value - 0.5).abs() < 1e-6);
        assert!(fall.iter().all(|p| (0.0..=1.0).contains(&p.value)));
    }

    #[test]
    fn helpers_and_merge_points_work() {
        assert!((cc_to_normalized(127) - 1.0).abs() < 1e-9);
        assert!((pitch_bend_semitones_to_normalized(0.0, 2.0) - 0.5).abs() < 1e-3);

        let old = generate_ramp(ShapeKind::RampLinear, 0.0, 1.0, 0.0, 4.0, 1.0).unwrap();
        let added = generate_ramp(ShapeKind::RampLinear, 1.0, 0.0, 1.0, 2.0, 0.5).unwrap();
        let merged = merge_points(&old, &added);
        assert!(merged.windows(2).all(|w| w[0].beat <= w[1].beat));
        assert!(merged.iter().any(|p| (p.beat - 0.0).abs() < 1e-6));
        assert!(merged.iter().any(|p| (p.beat - 4.0).abs() < 1e-6));
    }
}
