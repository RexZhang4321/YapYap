//! In-memory mono Float32 recording. Nothing here touches a device, a file, or a log.
//! The capture backends append samples; playback, Download WAV, live upload, and final
//! transcription all read slices of this buffer. `release` overwrites the samples
//! before freeing them.

use zeroize::Zeroize;

/// Same byte cap `transcribe_recording` enforces, so the buffer cannot grow past
/// audio the final upload would reject.
pub const MAX_WAV_BYTES: usize = 25_000_000;
pub const MAX_FRAMES: usize = (MAX_WAV_BYTES - 44) / 2;
const LIVE_RATE: f64 = 24_000.0;

#[derive(Clone, Copy)]
pub(crate) struct AppendOutcome {
    pub rms: f32,
    pub hit_cap: bool,
    pub stored: bool,
}

#[derive(Clone, Copy)]
struct LiveCursor {
    rate: u32,
    ratio: f64,
    index: usize,
    area: f64,
    filled: f64,
}

impl LiveCursor {
    fn new(rate: u32) -> Result<Self, String> {
        if !(8_000..=192_000).contains(&rate) {
            return Err("live_audio_invalid".into());
        }
        Ok(Self {
            rate,
            ratio: f64::from(rate) / LIVE_RATE,
            index: 0,
            area: 0.0,
            filled: 0.0,
        })
    }

    /// Area-average one source sample into 24 kHz frames. Matches `Pcm16Resampler`.
    fn push(&mut self, sample: f32, output: &mut Vec<f64>) {
        let value = if sample.is_finite() {
            f64::from(sample).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let mut remaining: f64 = 1.0;
        while remaining > 1e-10 {
            let count = remaining.min(self.ratio - self.filled);
            self.area += value * count;
            self.filled += count;
            remaining -= count;
            if self.filled >= self.ratio - 1e-10 {
                output.push(self.area / self.ratio);
                self.area = 0.0;
                self.filled = 0.0;
            }
        }
    }

    fn flush_into(&mut self, output: &mut Vec<f64>) {
        if self.filled > 1e-10 {
            output.push(self.area / self.filled);
        }
        self.area = 0.0;
        self.filled = 0.0;
    }
}

pub(crate) struct PcmBuffer {
    samples: Vec<f32>,
    rate: u32,
    accepting: bool,
    callbacks: u64,
    overflow_notified: bool,
    max_frames: usize,
    live: Option<LiveCursor>,
}

impl PcmBuffer {
    pub(crate) fn new() -> Self {
        Self::with_limit(MAX_FRAMES)
    }

    fn with_limit(max_frames: usize) -> Self {
        Self {
            samples: Vec::new(),
            rate: 0,
            accepting: true,
            callbacks: 0,
            overflow_notified: false,
            max_frames,
            live: None,
        }
    }

    pub(crate) fn set_rate(&mut self, rate: u32) -> Result<(), String> {
        if !(8_000..=192_000).contains(&rate) {
            return Err("microphone_unavailable".into());
        }
        if self.rate != 0 && self.rate != rate && !self.samples.is_empty() {
            return Err("microphone_start_failed".into());
        }
        self.rate = rate;
        Ok(())
    }

    pub(crate) fn rate(&self) -> u32 {
        self.rate
    }

    pub(crate) fn accepting(&self) -> bool {
        self.accepting
    }

    pub(crate) fn frame_count(&self) -> usize {
        self.samples.len()
    }

    pub(crate) fn callbacks(&self) -> u64 {
        self.callbacks
    }

    pub(crate) fn close(&mut self) {
        self.accepting = false;
    }

    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    pub(crate) fn has_signal(&self) -> bool {
        self.samples.iter().any(|sample| *sample != 0.0)
    }

    pub(crate) fn overflow_notified(&self) -> bool {
        self.overflow_notified
    }

    pub(crate) fn mark_overflow(&mut self) {
        self.overflow_notified = true;
    }

    pub(crate) fn append(&mut self, samples: &[f32]) -> Option<AppendOutcome> {
        if !self.accepting || samples.is_empty() {
            return None;
        }
        let room = self.max_frames.saturating_sub(self.samples.len());
        let take = samples.len().min(room);
        let hit_cap = take < samples.len();
        if take == 0 {
            return Some(AppendOutcome {
                rms: 0.0,
                hit_cap: true,
                stored: false,
            });
        }
        let start = self.samples.len();
        self.samples.extend(samples[..take].iter().map(|sample| {
            if sample.is_finite() {
                *sample
            } else {
                0.0
            }
        }));
        self.callbacks += 1;
        Some(AppendOutcome {
            rms: rms(&self.samples[start..]),
            hit_cap,
            stored: true,
        })
    }

    /// PCM16 mono WAV at the capture rate. Empty and unusable rates are rejected
    /// rather than encoded as a header the transcriber would refuse.
    pub(crate) fn encode_wav(&self) -> Result<Vec<u8>, String> {
        if !(8_000..=192_000).contains(&self.rate) || self.samples.is_empty() {
            return Err("transcription_audio_invalid".into());
        }
        let data_bytes = self
            .samples
            .len()
            .checked_mul(2)
            .ok_or("transcription_audio_too_large")?;
        if data_bytes.saturating_add(44) > MAX_WAV_BYTES {
            return Err("transcription_audio_too_large".into());
        }
        let data_bytes = u32::try_from(data_bytes).map_err(|_| "transcription_audio_too_large")?;
        let mut wav = vec![0u8; 44 + data_bytes as usize];
        wav[0..4].copy_from_slice(b"RIFF");
        wav[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
        wav[8..16].copy_from_slice(b"WAVEfmt ");
        wav[16..20].copy_from_slice(&16u32.to_le_bytes());
        wav[20..22].copy_from_slice(&1u16.to_le_bytes());
        wav[22..24].copy_from_slice(&1u16.to_le_bytes());
        wav[24..28].copy_from_slice(&self.rate.to_le_bytes());
        wav[28..32].copy_from_slice(&(self.rate.saturating_mul(2)).to_le_bytes());
        wav[32..34].copy_from_slice(&2u16.to_le_bytes());
        wav[34..36].copy_from_slice(&16u16.to_le_bytes());
        wav[36..40].copy_from_slice(b"data");
        wav[40..44].copy_from_slice(&data_bytes.to_le_bytes());
        for (index, sample) in self.samples.iter().enumerate() {
            let encoded = pcm16(f64::from(*sample));
            let offset = 44 + index * 2;
            wav[offset..offset + 2].copy_from_slice(&encoded.to_le_bytes());
        }
        Ok(wav)
    }

    /// Next 24 kHz PCM16 bytes that have not been handed to live upload yet.
    /// `flush` emits the trailing partial input sample, matching `Pcm16Resampler.flush`.
    pub(crate) fn take_live(&mut self, flush: bool) -> Result<Vec<u8>, String> {
        if self.rate == 0 || (self.samples.is_empty() && self.live.is_none()) {
            return Ok(Vec::new());
        }
        if self.live.as_ref().map(|cursor| cursor.rate) != Some(self.rate) {
            self.live = Some(LiveCursor::new(self.rate)?);
        }
        let mut cursor = self.live.take().ok_or("live_audio_invalid")?;
        let mut frames = Vec::new();
        while cursor.index < self.samples.len() {
            let sample = self.samples[cursor.index];
            cursor.index += 1;
            cursor.push(sample, &mut frames);
        }
        if flush {
            cursor.flush_into(&mut frames);
        }
        self.live = Some(cursor);
        Ok(encode_pcm16(&frames))
    }

    pub(crate) fn release(&mut self) {
        self.samples.zeroize();
        self.samples.shrink_to(0);
        self.rate = 0;
        self.accepting = false;
        self.callbacks = 0;
        self.overflow_notified = false;
        self.live = None;
    }
}

impl Drop for PcmBuffer {
    fn drop(&mut self) {
        self.samples.zeroize();
    }
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|sample| {
            let value = if sample.is_finite() {
                f64::from(*sample)
            } else {
                0.0
            };
            value * value
        })
        .sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// Same rounding as `encodeWav` / `Pcm16Resampler`: trunc toward zero, negatives
/// scaled by 32768 and non-negatives by 32767.
fn pcm16(sample: f64) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let clamped = sample.clamp(-1.0, 1.0);
    let scaled = if clamped < 0.0 {
        clamped * 32768.0
    } else {
        clamped * 32767.0
    };
    scaled as i16
}

fn encode_pcm16(samples: &[f64]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        bytes.extend_from_slice(&pcm16(*sample).to_le_bytes());
    }
    bytes
}

/// Accept a device rate only when it is already an integer capture rate we can
/// put in a WAV header and send to transcription.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) fn valid_rate(rate: f64) -> Result<u32, String> {
    if !rate.is_finite() {
        return Err("microphone_unavailable".into());
    }
    let rounded = rate.round();
    // 44_100.2 is a reporting quirk. 48_000.6 is not a capture rate we can trust.
    if !(8_000.0..=192_000.0).contains(&rounded) || (rounded - rate).abs() > 0.25 {
        return Err("microphone_unavailable".into());
    }
    Ok(rounded as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(rate: u32) -> PcmBuffer {
        let mut buffer = PcmBuffer::new();
        buffer.set_rate(rate).unwrap();
        buffer
    }

    #[test]
    fn pcm16_matches_the_webview_resampler_vectors() {
        let mut rated = buffer(24_000);
        // Non-finite input is stored as silence, which encodes as the same zero the resampler emits.
        rated
            .append(&[-2.0, -1.0, 0.0, 1.0, 2.0, f32::NAN])
            .unwrap();
        assert_eq!(
            rated.take_live(false).unwrap(),
            vec![0, 128, 0, 128, 0, 0, 255, 127, 255, 127, 0, 0]
        );
        let mut averaged = buffer(48_000);
        averaged.append(&[1.0, -1.0, 0.5, 0.5]).unwrap();
        assert_eq!(averaged.take_live(false).unwrap(), vec![0, 0, 255, 63]);
    }

    #[test]
    fn live_slices_do_not_repeat_or_skip_across_appends() {
        let samples: Vec<f32> = (0..4_410)
            .map(|index| (index as f32 / 29.0).sin())
            .collect();
        let mut whole = buffer(44_100);
        whole.append(&samples).unwrap();
        let expected = whole.take_live(true).unwrap();
        assert_eq!(expected.len(), 4_800);

        let mut split = buffer(44_100);
        let mut got = Vec::new();
        for chunk in samples.chunks(137) {
            split.append(chunk).unwrap();
            got.extend(split.take_live(false).unwrap());
        }
        got.extend(split.take_live(true).unwrap());
        assert_eq!(got, expected);
        assert!(split.take_live(true).unwrap().is_empty());
    }

    #[test]
    fn flush_emits_the_partial_input_sample_once() {
        let mut buffer = buffer(48_000);
        buffer.append(&[0.5]).unwrap();
        assert!(buffer.take_live(false).unwrap().is_empty());
        let flushed = buffer.take_live(true).unwrap();
        assert_eq!(flushed.len(), 2);
        assert_ne!(i16::from_le_bytes(flushed.try_into().unwrap()), 0);
        assert!(buffer.take_live(true).unwrap().is_empty());
    }

    #[test]
    fn wav_is_pcm16_mono_and_empty_audio_is_rejected() {
        let mut buffer = buffer(48_000);
        assert_eq!(
            buffer.encode_wav().unwrap_err(),
            "transcription_audio_invalid"
        );
        buffer.append(&[0.5, -1.0, 0.0, 1.0]).unwrap();
        let wav = buffer.encode_wav().unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 96_000);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 8);
        let samples: Vec<i16> = wav[44..]
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes(chunk.try_into().unwrap()))
            .collect();
        assert_eq!(samples, vec![16383, -32768, 0, 32767]);
    }

    #[test]
    fn the_buffer_stops_at_the_transcription_cap_and_release_forgets_it() {
        let mut buffer = PcmBuffer::with_limit(2);
        buffer.set_rate(16_000).unwrap();
        let first = buffer.append(&[0.2, -0.2, 0.9]).unwrap();
        assert!(first.hit_cap && first.stored);
        assert_eq!(buffer.frame_count(), 2);
        let second = buffer.append(&[0.4]).unwrap();
        assert!(second.hit_cap && !second.stored);
        assert_eq!(buffer.callbacks(), 1);
        buffer.release();
        assert_eq!(buffer.frame_count(), 0);
        assert_eq!(buffer.samples.capacity(), 0);
        assert!(buffer.encode_wav().is_err());
        assert!(buffer.take_live(true).unwrap().is_empty());
    }

    #[test]
    fn closed_buffer_keeps_existing_samples_and_drops_later_ones() {
        let mut buffer = buffer(16_000);
        buffer.append(&[0.25]).unwrap();
        buffer.close();
        assert!(buffer.append(&[0.75]).is_none());
        assert_eq!(buffer.samples, vec![0.25]);
    }

    #[test]
    fn device_rates_must_be_integral_capture_rates() {
        assert_eq!(valid_rate(48_000.0).unwrap(), 48_000);
        assert_eq!(valid_rate(44_100.2).unwrap(), 44_100);
        assert!(valid_rate(7_999.0).is_err());
        assert!(valid_rate(f64::NAN).is_err());
        assert!(valid_rate(48_000.6).is_err());
    }
}
