#![forbid(unsafe_code)]
//! RIFF/WAVE and RF64 writing over any seekable output.
//!
//! The header has a fixed size and reserves a `JUNK` chunk. A recording that
//! outgrows the 32-bit RIFF sizes turns that chunk into `ds64` and becomes an
//! RF64 file (EBU Tech 3306), so long recordings are not lost at 4 GiB.

use std::io::{self, Seek, SeekFrom, Write};

use framelet_capture_api::{AudioSamples, SampleFormat};

/// Bytes before the first sample.
pub const HEADER_BYTES: u64 = 92;
/// Header bytes counted by the RIFF size field (everything after it).
const RIFF_OVERHEAD: u64 = HEADER_BYTES - 8;
/// Silence is written in pieces of at most this many bytes.
const SILENCE_CHUNK_BYTES: usize = 64 * 1024;

/// Output the writer needs: sequential writes, header patches, durability.
pub trait MediaOutput: Write + Seek + Send {
    /// Forces written data to the storage device.
    fn sync(&mut self) -> io::Result<()>;
}

impl MediaOutput for std::fs::File {
    fn sync(&mut self) -> io::Result<()> {
        self.sync_all()
    }
}

/// Immutable sample layout of one file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WavFormat {
    /// Sample frames per second; never zero.
    pub sample_rate: u32,
    /// Interleaved channels; never zero.
    pub channels: u16,
    /// Sample encoding.
    pub sample_format: SampleFormat,
}

impl WavFormat {
    fn block_align(self) -> io::Result<u16> {
        self.channels
            .checked_mul(self.sample_format.bytes_per_sample())
            .filter(|align| *align > 0)
            .ok_or_else(|| invalid("channel count is outside the WAV range"))
    }

    fn byte_rate(self) -> io::Result<u32> {
        self.sample_rate
            .checked_mul(u32::from(self.block_align()?))
            .filter(|rate| *rate > 0)
            .ok_or_else(|| invalid("sample rate is outside the WAV range"))
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Writes one WAV file. Sizes in the header are only correct after
/// [`WavWriter::patch_header`].
pub struct WavWriter<W> {
    output: W,
    format: WavFormat,
    block_align: u16,
    data_bytes: u64,
    scratch: Vec<u8>,
}

impl<W: MediaOutput> WavWriter<W> {
    /// Writes the header of an empty file.
    pub fn new(mut output: W, format: WavFormat) -> io::Result<Self> {
        let block_align = format.block_align()?;
        output.write_all(&header(format, 0)?)?;
        Ok(Self {
            output,
            format,
            block_align,
            data_bytes: 0,
            scratch: Vec::new(),
        })
    }

    /// Layout of the file.
    pub const fn format(&self) -> WavFormat {
        self.format
    }

    /// Complete sample frames written so far.
    pub fn frames(&self) -> u64 {
        self.data_bytes / u64::from(self.block_align)
    }

    /// Appends interleaved samples, skipping the first `skip_frames` frames.
    pub fn write_samples(&mut self, samples: &AudioSamples, skip_frames: u64) -> io::Result<()> {
        if samples.format() != self.format.sample_format {
            return Err(invalid("sample format changed"));
        }
        let skip = usize::try_from(skip_frames)
            .unwrap_or(usize::MAX)
            .saturating_mul(usize::from(self.format.channels));
        self.scratch.clear();
        match samples {
            AudioSamples::F32(samples) => self
                .scratch
                .extend(samples.iter().skip(skip).flat_map(|s| s.to_le_bytes())),
            AudioSamples::I16(samples) => self
                .scratch
                .extend(samples.iter().skip(skip).flat_map(|s| s.to_le_bytes())),
        }
        let scratch = std::mem::take(&mut self.scratch);
        let result = self.write_data(&scratch);
        self.scratch = scratch;
        result
    }

    /// Appends `frames` frames of silence.
    pub fn write_silence(&mut self, frames: u64) -> io::Result<()> {
        let mut remaining = frames
            .checked_mul(u64::from(self.block_align))
            .ok_or_else(|| invalid("silence length overflows"))?;
        let zeros = vec![0_u8; SILENCE_CHUNK_BYTES];
        while remaining > 0 {
            let length = usize::try_from(remaining)
                .unwrap_or(usize::MAX)
                .min(zeros.len());
            self.write_data(&zeros[..length])?;
            remaining = remaining.saturating_sub(length as u64);
        }
        Ok(())
    }

    fn write_data(&mut self, bytes: &[u8]) -> io::Result<()> {
        let data_bytes = self
            .data_bytes
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid("recording length overflows"))?;
        self.output.write_all(bytes)?;
        self.data_bytes = data_bytes;
        Ok(())
    }

    /// Rewrites the header for the frames written so far, so the file is
    /// playable even if the process dies later.
    pub fn patch_header(&mut self) -> io::Result<()> {
        // A failed write may have left part of a frame; do not declare it.
        let complete = self.frames().saturating_mul(u64::from(self.block_align));
        self.output.seek(SeekFrom::Start(0))?;
        self.output.write_all(&header(self.format, complete)?)?;
        let end = HEADER_BYTES
            .checked_add(self.data_bytes)
            .ok_or_else(|| invalid("recording length overflows"))?;
        self.output.seek(SeekFrom::Start(end))?;
        self.output.flush()
    }

    /// Patches the header, forces everything to disk, and closes the output.
    pub fn finalize(mut self) -> io::Result<()> {
        self.patch_header()?;
        self.output.sync()
    }
}

/// Serializes the fixed-size header for `data_bytes` of samples.
fn header(format: WavFormat, data_bytes: u64) -> io::Result<Vec<u8>> {
    let align = format.block_align()?;
    let byte_rate = format.byte_rate()?;
    let bits = format.sample_format.bytes_per_sample().saturating_mul(8);
    let tag: u16 = match format.sample_format {
        SampleFormat::I16 => 1,
        SampleFormat::F32 => 3,
    };
    let frames = data_bytes / u64::from(align);
    let riff_size = data_bytes
        .checked_add(RIFF_OVERHEAD)
        .ok_or_else(|| invalid("recording length overflows"))?;
    // 0xFFFF_FFFF is RF64's "see ds64" marker and therefore not a RIFF size.
    let small = u32::try_from(riff_size)
        .ok()
        .filter(|size| *size != u32::MAX);
    let clamp = |value: u64| match small {
        Some(_) => u32::try_from(value).unwrap_or(u32::MAX),
        None => u32::MAX,
    };

    let mut bytes = Vec::with_capacity(92);
    bytes.extend(if small.is_some() { b"RIFF" } else { b"RF64" });
    bytes.extend(clamp(riff_size).to_le_bytes());
    bytes.extend(b"WAVE");
    // 36 bytes: JUNK placeholder, or ds64 with the 64-bit sizes.
    bytes.extend(if small.is_some() { b"JUNK" } else { b"ds64" });
    bytes.extend(28_u32.to_le_bytes());
    if small.is_some() {
        bytes.extend([0_u8; 28]);
    } else {
        bytes.extend(riff_size.to_le_bytes());
        bytes.extend(data_bytes.to_le_bytes());
        bytes.extend(frames.to_le_bytes());
        bytes.extend(0_u32.to_le_bytes());
    }
    bytes.extend(b"fmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend(tag.to_le_bytes());
    bytes.extend(format.channels.to_le_bytes());
    bytes.extend(format.sample_rate.to_le_bytes());
    bytes.extend(byte_rate.to_le_bytes());
    bytes.extend(align.to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    // `fact` is required for non-PCM formats and harmless for PCM.
    bytes.extend(b"fact");
    bytes.extend(4_u32.to_le_bytes());
    bytes.extend(clamp(frames).to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(clamp(data_bytes).to_le_bytes());
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    impl MediaOutput for Cursor<Vec<u8>> {
        fn sync(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    const FLOAT: WavFormat = WavFormat {
        sample_rate: 48_000,
        channels: 2,
        sample_format: SampleFormat::F32,
    };

    fn u32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
    }

    fn u64_at(bytes: &[u8], offset: usize) -> u64 {
        u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
    }

    #[test]
    fn header_describes_float_samples() {
        let bytes = header(FLOAT, 800).unwrap();
        assert_eq!(bytes.len() as u64, HEADER_BYTES);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32_at(&bytes, 4), 884);
        assert_eq!(&bytes[8..16], b"WAVEJUNK");
        assert_eq!(&bytes[48..52], b"fmt ");
        assert_eq!(bytes[56..60], [3, 0, 2, 0]);
        assert_eq!(u32_at(&bytes, 60), 48_000);
        assert_eq!(u32_at(&bytes, 64), 384_000);
        assert_eq!(bytes[68..72], [8, 0, 32, 0]);
        assert_eq!(&bytes[72..76], b"fact");
        assert_eq!(u32_at(&bytes, 80), 100);
        assert_eq!(&bytes[84..88], b"data");
        assert_eq!(u32_at(&bytes, 88), 800);
    }

    #[test]
    fn header_describes_integer_samples() {
        let format = WavFormat {
            sample_rate: 44_100,
            channels: 1,
            sample_format: SampleFormat::I16,
        };
        let bytes = header(format, 4).unwrap();
        assert_eq!(bytes[56..60], [1, 0, 1, 0]);
        assert_eq!(u32_at(&bytes, 64), 88_200);
        assert_eq!(bytes[68..72], [2, 0, 16, 0]);
        assert_eq!(u32_at(&bytes, 80), 2);
    }

    #[test]
    fn recordings_beyond_the_riff_limit_become_rf64() {
        let largest_riff = u64::from(u32::MAX) - 1 - RIFF_OVERHEAD;
        let bytes = header(FLOAT, largest_riff).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32_at(&bytes, 4), u32::MAX - 1);

        for data in [largest_riff + 1, 6 * 1024 * 1024 * 1024] {
            let bytes = header(FLOAT, data).unwrap();
            assert_eq!(&bytes[0..4], b"RF64");
            assert_eq!(u32_at(&bytes, 4), u32::MAX);
            assert_eq!(&bytes[12..16], b"ds64");
            assert_eq!(u64_at(&bytes, 20), data + RIFF_OVERHEAD);
            assert_eq!(u64_at(&bytes, 28), data);
            assert_eq!(u64_at(&bytes, 36), data / 8);
            assert_eq!(u32_at(&bytes, 88), u32::MAX);
            assert_eq!(bytes.len() as u64, HEADER_BYTES);
        }
    }

    #[test]
    fn writes_skips_and_pads_whole_frames() {
        let mut writer = WavWriter::new(Cursor::new(Vec::new()), FLOAT).unwrap();
        writer
            .write_samples(&vec![1.0_f32, 2.0, 3.0, 4.0].into(), 1)
            .unwrap();
        writer.write_silence(2).unwrap();
        writer.patch_header().unwrap();
        writer.write_samples(&vec![5.0_f32, 6.0].into(), 0).unwrap();
        assert_eq!(writer.frames(), 4);
        writer.patch_header().unwrap();
        let bytes = writer.output.into_inner();
        let samples: Vec<f32> = bytes[92..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        assert_eq!(samples, [3.0, 4.0, 0.0, 0.0, 0.0, 0.0, 5.0, 6.0]);
        assert_eq!(u32_at(&bytes, 88), 32);
    }

    #[test]
    fn silence_longer_than_one_chunk_is_complete() {
        let mut writer = WavWriter::new(Cursor::new(Vec::new()), FLOAT).unwrap();
        writer.write_silence(20_000).unwrap();
        assert_eq!(writer.output.into_inner().len(), 92 + 160_000);
    }

    #[test]
    fn rejects_layouts_wav_cannot_express() {
        for (sample_rate, channels) in [(0, 1), (48_000, 0), (48_000, u16::MAX), (u32::MAX, 2)] {
            let format = WavFormat {
                sample_rate,
                channels,
                sample_format: SampleFormat::F32,
            };
            assert!(WavWriter::new(Cursor::new(Vec::new()), format).is_err());
        }
    }

    #[test]
    fn rejects_a_changed_sample_format() {
        let mut writer = WavWriter::new(Cursor::new(Vec::new()), FLOAT).unwrap();
        assert!(writer.write_samples(&vec![1_i16, 2].into(), 0).is_err());
        assert_eq!(writer.frames(), 0);
    }
}
