#![forbid(unsafe_code)]
//! Converts native pictures into owned, validated frames.

use std::time::Duration;

use framelet_capture_api::{
    CaptureError, PixelFormat, VideoFrame, VideoFrameMetadata, validate_frame_dimensions,
};

const BYTES_PER_PIXEL: usize = 4;

/// Copies a BGRA picture whose rows are `stride` bytes apart into a frame
/// without gaps between the rows. Everything is checked before memory is
/// reserved; the sizes come from a device or driver.
pub fn owned_frame(
    (width, height): (u32, u32),
    stride: i32,
    data: &[u8],
    timestamp: Duration,
    sequence: u64,
) -> Result<VideoFrame, CaptureError> {
    validate_frame_dimensions(width, height)?;
    let invalid = CaptureError::InvalidVideoLayout;
    let row = usize::try_from(width)
        .ok()
        .and_then(|width| width.checked_mul(BYTES_PER_PIXEL))
        .ok_or_else(|| invalid.clone())?;
    // Pictures stored upside down have a negative stride; none are expected.
    let stride = usize::try_from(stride)
        .ok()
        .filter(|stride| *stride >= row)
        .ok_or_else(|| invalid.clone())?;
    let rows = usize::try_from(height).map_err(|_| invalid.clone())?;
    let length = row.checked_mul(rows).ok_or_else(|| invalid.clone())?;
    // The last row may end without padding.
    let required = rows
        .checked_sub(1)
        .and_then(|rows| rows.checked_mul(stride))
        .and_then(|before| before.checked_add(row))
        .ok_or_else(|| invalid.clone())?;
    let data = data
        .get(..required)
        .ok_or(CaptureError::VideoBufferTooShort)?;
    let mut pixels = Vec::with_capacity(length);
    if stride == row {
        pixels.extend_from_slice(data);
    } else {
        for line in data.chunks(stride) {
            pixels.extend_from_slice(line.get(..row).ok_or(CaptureError::VideoBufferTooShort)?);
        }
    }
    let metadata = VideoFrameMetadata {
        width,
        height,
        stride: u32::try_from(row).map_err(|_| invalid)?,
        pixel_format: PixelFormat::Bgra8,
        timestamp,
        sequence,
    };
    VideoFrame::new(metadata, pixels)
}

/// Largest width of a preview picture; more is not visible in the window.
const PREVIEW_WIDTH: u32 = 480;

/// A smaller copy for the preview: every result pixel is the average of a
/// square of source pixels. `None` when the frame is smaller than a square.
pub fn preview_of(frame: &VideoFrame) -> Option<VideoFrame> {
    let source = &frame.metadata;
    let factor = source.width.div_ceil(PREVIEW_WIDTH).max(1);
    let (width, height) = (source.width / factor, source.height / factor);
    let stride = usize::try_from(source.stride).ok()?;
    let step = usize::try_from(factor).ok()?;
    let samples = u32::try_from(step.checked_mul(step)?).ok()?;
    let columns = usize::try_from(width).ok()?;
    let mut pixels = Vec::with_capacity(
        columns
            .checked_mul(usize::try_from(height).ok()?)?
            .checked_mul(BYTES_PER_PIXEL)?,
    );
    for rows in frame.data.chunks_exact(stride.checked_mul(step)?) {
        for column in 0..columns {
            let left = column.checked_mul(step)?.checked_mul(BYTES_PER_PIXEL)?;
            let right = left.checked_add(step.checked_mul(BYTES_PER_PIXEL)?)?;
            let mut sums = [0_u32; BYTES_PER_PIXEL];
            for row in rows.chunks_exact(stride) {
                for pixel in row.get(left..right)?.as_chunks::<BYTES_PER_PIXEL>().0 {
                    for (sum, value) in sums.iter_mut().zip(pixel) {
                        *sum = sum.saturating_add(u32::from(*value));
                    }
                }
            }
            for sum in sums {
                pixels.push(u8::try_from(sum / samples).unwrap_or(u8::MAX));
            }
        }
    }
    let metadata = VideoFrameMetadata {
        width,
        height,
        stride: width.checked_mul(4)?,
        ..source.clone()
    };
    VideoFrame::new(metadata, pixels).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(size: (u32, u32), stride: i32, data: &[u8]) -> Result<Vec<u8>, CaptureError> {
        owned_frame(size, stride, data, Duration::from_millis(5), 7).map(|frame| {
            assert_eq!(frame.metadata.stride, size.0 * 4);
            assert_eq!(frame.metadata.timestamp, Duration::from_millis(5));
            assert_eq!(frame.metadata.sequence, 7);
            frame.data
        })
    }

    #[test]
    fn padding_between_rows_is_removed() {
        let data: Vec<u8> = (0..24).collect();
        assert_eq!(
            convert((2, 2), 12, &data).unwrap(),
            [0, 1, 2, 3, 4, 5, 6, 7, 12, 13, 14, 15, 16, 17, 18, 19]
        );
        // The last row needs no padding.
        assert_eq!(convert((2, 2), 12, &data[..20]).unwrap().len(), 16);
        assert_eq!(convert((3, 2), 12, &data).unwrap(), data);
    }

    #[test]
    fn impossible_layouts_are_refused_before_memory_is_reserved() {
        let data = [0_u8; 64];
        let cases = [
            ((0, 4), 16, CaptureError::InvalidVideoDimensions),
            ((4, 0), 16, CaptureError::InvalidVideoDimensions),
            ((7681, 1), i32::MAX, CaptureError::VideoFrameTooLarge),
            ((7680, 7680), 30_720, CaptureError::VideoFrameTooLarge),
            (
                (u32::MAX, u32::MAX),
                i32::MAX,
                CaptureError::VideoFrameTooLarge,
            ),
            ((4, 4), 15, CaptureError::InvalidVideoLayout),
            ((4, 4), 0, CaptureError::InvalidVideoLayout),
            ((4, 4), -16, CaptureError::InvalidVideoLayout),
            ((4, 5), 16, CaptureError::VideoBufferTooShort),
            ((4, 4), 17, CaptureError::VideoBufferTooShort),
            ((4320, 7680), i32::MAX, CaptureError::VideoBufferTooShort),
        ];
        for (size, stride, expected) in cases {
            assert_eq!(
                convert(size, stride, &data),
                Err(expected),
                "{size:?} {stride}"
            );
        }
    }

    /// Compares every small layout with a direct per-pixel calculation.
    #[test]
    fn every_small_layout_matches_a_pixel_by_pixel_copy() {
        let data: Vec<u8> = (0..=255).collect();
        for width in 1..=5_u32 {
            for height in 1..=5_u32 {
                for stride in 0..=26_i32 {
                    for length in [0, 19, 20, 60, 100, 130, 256] {
                        let result = convert((width, height), stride, &data[..length]);
                        let expected: Option<Vec<u8>> = (0..height)
                            .flat_map(|y| (0..width * 4).map(move |x| (x, y)))
                            .map(|(x, y)| {
                                let at = y as usize * stride as usize + x as usize;
                                data[..length].get(at).copied()
                            })
                            .collect();
                        match result {
                            Ok(pixels) => assert_eq!(Some(pixels), expected),
                            Err(CaptureError::InvalidVideoLayout) => {
                                assert!((stride as u32) < width * 4);
                            }
                            Err(error) => {
                                assert_eq!(error, CaptureError::VideoBufferTooShort);
                                assert_eq!(expected, None);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_preview_averages_squares_and_keeps_the_shape() {
        let (width, height) = (1280_u32, 720_u32);
        let data: Vec<u8> = (0..width * height)
            .flat_map(|at| [if (at % width) % 3 == 0 { 90 } else { 0 }, 10, 20, 255])
            .collect();
        let frame = owned_frame((width, height), 5120, &data, Duration::ZERO, 0).unwrap();
        let preview = preview_of(&frame).unwrap();
        assert_eq!(
            (preview.metadata.width, preview.metadata.height),
            (426, 240)
        );
        assert!(
            preview
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [30, 10, 20, 255])
        );
        let small = owned_frame((2, 1), 8, &[1, 2, 3, 4, 5, 6, 7, 8], Duration::ZERO, 0).unwrap();
        assert_eq!(preview_of(&small).unwrap().data, small.data);
    }
}
