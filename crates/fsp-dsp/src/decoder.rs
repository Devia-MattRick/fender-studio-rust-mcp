//! Pure-Rust multi-format audio decoder (`MP3`, `WAV`) backed by `symphonia`.

use std::fs::File;
use std::path::Path;

use fsp_core::error::{ErrorKind, FspError, Result};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Decoded mono PCM audio buffer normalized to `[-1.0, 1.0]`.
#[derive(Debug, Clone)]
pub struct DecodedMonoAudio {
    /// Mono mixdown samples (`f32`).
    pub samples: Vec<f32>,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Original channel count before mono mixdown.
    pub channels: u16,
    /// Total duration in seconds.
    pub duration_secs: f64,
}

/// Decodes an audio file (`.mp3` or `.wav`) into a mono `f32` buffer.
pub fn decode_audio_mono(path: &Path) -> Result<DecodedMonoAudio> {
    let file = File::open(path).map_err(|err| {
        FspError::new(
            ErrorKind::Io,
            format!("failed to open audio file '{}': {err}", path.display()),
        )
    })?;

    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|err| {
            FspError::new(
                ErrorKind::Audio,
                format!("unsupported or corrupt audio '{}': {err}", path.display()),
            )
        })?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| {
            FspError::new(
                ErrorKind::Audio,
                format!("no supported audio track found in '{}'", path.display()),
            )
        })?;

    let track_id = track.id;
    let sample_rate = track.codec_params.sample_rate.ok_or_else(|| {
        FspError::new(
            ErrorKind::Audio,
            format!("missing sample rate in '{}'", path.display()),
        )
    })?;
    let channels = track
        .codec_params
        .channels
        .map_or(1_u16, |c| u16::try_from(c.count()).unwrap_or(2));

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|err| {
            FspError::new(
                ErrorKind::Audio,
                format!("failed to initialize codec for '{}': {err}", path.display()),
            )
        })?;

    let mono = decode_packets(path, format.as_mut(), decoder.as_mut(), track_id)?;

    if mono.is_empty() {
        return Err(FspError::new(
            ErrorKind::Audio,
            format!("audio file '{}' decoded to zero frames", path.display()),
        ));
    }

    let duration_secs = mono.len() as f64 / f64::from(sample_rate);
    Ok(DecodedMonoAudio {
        samples: mono,
        sample_rate,
        channels,
        duration_secs,
    })
}

fn decode_packets(
    path: &Path,
    format: &mut dyn symphonia::core::formats::FormatReader,
    decoder: &mut dyn symphonia::core::codecs::Decoder,
    track_id: u32,
) -> Result<Vec<f32>> {
    let mut mono = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(pkt) => pkt,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => {
                return Err(FspError::new(
                    ErrorKind::Audio,
                    format!("error reading packet from '{}': {err}", path.display()),
                ));
            }
        };

        if packet.track_id() != track_id {
            continue;
        }

        let audio_buf = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => {
                return Err(FspError::new(
                    ErrorKind::Audio,
                    format!("error decoding packet from '{}': {err}", path.display()),
                ));
            }
        };

        let spec = *audio_buf.spec();
        let ch_count = spec.channels.count().max(1);
        let frames = audio_buf.frames();
        if frames == 0 {
            continue;
        }

        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(frames as u64, spec));
        if buf.capacity() < frames * ch_count {
            *buf = SampleBuffer::<f32>::new(frames as u64, spec);
        }
        buf.copy_interleaved_ref(audio_buf);
        let interleaved = buf.samples();

        let inv_ch = 1.0_f32 / (ch_count as f32);
        mono.reserve(frames);
        for frame in interleaved.chunks_exact(ch_count) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push(sum * inv_ch);
        }
    }

    Ok(mono)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::{SampleFormat, WavSpec, WavWriter};

    #[test]
    fn decodes_synthetic_wav_to_mono() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("tone.wav");
        let spec = WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(&path, spec).expect("wav writer");
        for i in 0..4410_u32 {
            let v = if i % 100 < 50 {
                16_000_i16
            } else {
                -16_000_i16
            };
            writer.write_sample(v).expect("L");
            writer.write_sample(v).expect("R");
        }
        writer.finalize().expect("finalize");

        let decoded = decode_audio_mono(&path).expect("decode");
        assert_eq!(decoded.sample_rate, 44_100);
        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.samples.len(), 4410);
        assert!((decoded.duration_secs - 0.1).abs() < 1e-3);
    }

    #[test]
    fn missing_file_returns_invalid_input() {
        let err = decode_audio_mono(Path::new("nonexistent_audio_file_12345.mp3")).unwrap_err();
        assert!(err.to_string().contains("failed to open audio file"));
    }
}
