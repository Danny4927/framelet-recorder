#![forbid(unsafe_code)]
//! Puts captured pictures onto the canvas of a video (ADR-0038).
//!
//! Works on BGRA pixels in main memory with integers only, so the result is
//! the same on every computer. Where a picture belongs is decided by the core
//! (`framelet_core::composition`).

use framelet_capture_api::VideoFrame;
use framelet_core::composition::{PictureArea, PictureSize};

const BYTES_PER_PIXEL: usize = 4;
/// Colour of everything no picture covers.
const BLACK: [u8; BYTES_PER_PIXEL] = [0, 0, 0, 255];

fn wide(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// Size of a captured picture. [`VideoFrame`] never has an empty side.
pub fn size_of(frame: &VideoFrame) -> Option<PictureSize> {
    PictureSize::new(frame.metadata.width, frame.metadata.height)
}

/// Pixels without gaps between the rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    size: PictureSize,
    pixels: Vec<u8>,
}

impl Picture {
    /// `frame` in exactly this size. A pixel is the average of the source
    /// pixels it covers; when the picture grows, the nearest one is repeated.
    /// `None` when the sizes do not fit into memory.
    pub fn scaled(frame: &VideoFrame, size: PictureSize) -> Option<Self> {
        let source = size_of(frame)?;
        let stride = wide(frame.metadata.stride);
        let row_length = wide(size.width()).checked_mul(BYTES_PER_PIXEL)?;
        let mut pixels = Vec::with_capacity(row_length.checked_mul(wide(size.height()))?);
        if source == size {
            for row in frame.data.chunks(stride) {
                pixels.extend_from_slice(row.get(..row_length)?);
            }
            return Some(Self { size, pixels });
        }
        let columns: Vec<(usize, usize)> = (0..size.width())
            .map(|x| covered(x, size.width(), source.width()))
            .map(|(from, to)| (from * BYTES_PER_PIXEL, to * BYTES_PER_PIXEL))
            .collect();
        for y in 0..size.height() {
            let (top, bottom) = covered(y, size.height(), source.height());
            let rows = frame
                .data
                .get(top.checked_mul(stride)?..bottom.checked_mul(stride)?)?;
            for (left, right) in &columns {
                let mut sums = [0_u64; BYTES_PER_PIXEL];
                let mut count = 0_u64;
                for row in rows.chunks_exact(stride) {
                    for pixel in row.get(*left..*right)?.as_chunks::<BYTES_PER_PIXEL>().0 {
                        count = count.saturating_add(1);
                        for (sum, value) in sums.iter_mut().zip(pixel) {
                            *sum = sum.saturating_add(u64::from(*value));
                        }
                    }
                }
                let count = count.max(1);
                for sum in sums {
                    pixels.push(u8::try_from((sum + count / 2) / count).unwrap_or(u8::MAX));
                }
            }
        }
        Some(Self { size, pixels })
    }

    /// Draws `other` with its upper left corner at `left`, `top`. What does
    /// not fit is cut off.
    fn draw(&mut self, other: &Self, left: u32, top: u32) {
        let length = |width: u32| wide(width).saturating_mul(BYTES_PER_PIXEL);
        let columns = other
            .size
            .width()
            .min(self.size.width().saturating_sub(left));
        let (start, columns) = (length(left), length(columns));
        let rows = self.pixels.chunks_exact_mut(length(self.size.width()));
        let source = other.pixels.chunks_exact(length(other.size.width()));
        for (row, source) in rows.skip(wide(top)).zip(source) {
            if let (Some(row), Some(source)) = (
                row.get_mut(start..start.saturating_add(columns)),
                source.get(..columns),
            ) {
                row.copy_from_slice(source);
            }
        }
    }

    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels
    }
}

/// Source pixels behind pixel `index` when `source` pixels become `target`.
/// At least one, and never beyond the end.
fn covered(index: u32, target: u32, source: u32) -> (usize, usize) {
    let edge = |index: u32| {
        let position =
            u64::from(index).saturating_mul(u64::from(source)) / u64::from(target.max(1));
        usize::try_from(position).unwrap_or(usize::MAX)
    };
    let last = wide(source).saturating_sub(1);
    let from = edge(index).min(last);
    let to = edge(index.saturating_add(1)).clamp(from.saturating_add(1), last.saturating_add(1));
    (from, to)
}

/// A black canvas with `background` in the middle, as large as possible.
pub fn canvas(background: &VideoFrame, canvas: PictureSize) -> Option<Picture> {
    let area = PictureArea::centred(size_of(background)?, canvas);
    let picture = Picture::scaled(background, area.size)?;
    if area.size == canvas {
        return Some(picture);
    }
    let pixels = wide(canvas.width()).checked_mul(wide(canvas.height()))?;
    let mut result = Picture {
        size: canvas,
        pixels: BLACK.repeat(pixels),
    };
    result.draw(&picture, area.left, area.top);
    Some(result)
}

/// The camera picture in its bubble, kept until the camera sends a new one.
pub struct Bubble {
    pub area: PictureArea,
    pub picture: Picture,
}

/// Puts the camera bubble on top of the screen.
pub fn overlay(canvas: &mut Picture, bubble: &Bubble) {
    canvas.draw(&bubble.picture, bubble.area.left, bubble.area.top);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use framelet_capture_api::{PixelFormat, VideoFrameMetadata};
    use framelet_core::composition::{BubbleCorner, BubbleSize, CameraBubble};

    use super::*;

    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];

    fn size(width: u32, height: u32) -> PictureSize {
        PictureSize::new(width, height).unwrap()
    }

    /// A frame with two unused pixels at the end of every row.
    fn frame(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> VideoFrame {
        let mut data = Vec::new();
        for y in 0..height {
            for x in 0..width {
                data.extend(pixel(x, y));
            }
            data.extend([99; 8]);
        }
        let metadata = VideoFrameMetadata {
            width,
            height,
            stride: (width + 2) * 4,
            pixel_format: PixelFormat::Bgra8,
            timestamp: Duration::ZERO,
            sequence: 0,
        };
        VideoFrame::new(metadata, data).unwrap()
    }

    fn at(picture: &Picture, x: u32, y: u32) -> [u8; 4] {
        let start = ((y * picture.size.width() + x) * 4) as usize;
        picture.pixels[start..start + 4].try_into().unwrap()
    }

    #[test]
    fn an_odd_picture_is_padded_with_black_and_not_changed() {
        let source = frame(3, 5, |x, y| [x as u8, y as u8, 7, 255]);
        let result = canvas(&source, size(4, 6)).unwrap();
        // 3 x 5 grows by the common factor that fits, so nothing is cropped.
        assert_eq!(result.pixels.len(), 4 * 6 * 4);
        let padded = canvas(&source, size(4, 5)).unwrap();
        for y in 0..5 {
            for x in 0..3 {
                assert_eq!(at(&padded, x, y), [x as u8, y as u8, 7, 255]);
            }
            assert_eq!(at(&padded, 3, y), BLACK);
        }
    }

    #[test]
    fn a_picture_of_the_same_size_is_copied() {
        let source = frame(4, 2, |x, y| [x as u8, y as u8, 1, 255]);
        let result = canvas(&source, size(4, 2)).unwrap();
        assert_eq!(at(&result, 3, 1), [3, 1, 1, 255]);
        assert_eq!(result.into_pixels().len(), 32);
    }

    #[test]
    fn shrinking_averages_and_growing_repeats() {
        let checks = frame(
            4,
            4,
            |x, y| if (x + y) % 2 == 0 { [0; 4] } else { [200; 4] },
        );
        let small = Picture::scaled(&checks, size(2, 2)).unwrap();
        assert!(small.pixels.iter().all(|value| *value == 100));
        let halves = frame(2, 1, |x, _| if x == 0 { RED } else { BLUE });
        let large = Picture::scaled(&halves, size(6, 2)).unwrap();
        for y in 0..2 {
            assert_eq!(at(&large, 2, y), RED);
            assert_eq!(at(&large, 3, y), BLUE);
        }
    }

    /// Every target pixel has a source, and shrinking uses each source once.
    #[test]
    fn coverage_is_complete_for_all_small_sizes() {
        for source in 1..40_u32 {
            for target in 1..40_u32 {
                let areas: Vec<_> = (0..target).map(|i| covered(i, target, source)).collect();
                assert!(
                    areas
                        .iter()
                        .all(|(from, to)| from < to && *to <= source as usize)
                );
                assert_eq!(areas[0].0, 0);
                if target <= source {
                    assert!(areas.windows(2).all(|pair| pair[0].1 == pair[1].0));
                    assert_eq!(areas[target as usize - 1].1, source as usize);
                }
            }
        }
    }

    /// Golden frames: the bubble covers exactly the area the core names, in
    /// every corner and size, and the camera is not mirrored.
    #[test]
    fn the_bubble_covers_exactly_its_area() {
        let output = size(320, 180);
        let screen = frame(320, 180, |_, _| GREEN);
        let camera = frame(64, 48, |x, _| if x < 32 { RED } else { BLUE });
        for corner in BubbleCorner::ALL {
            for bubble_size in BubbleSize::ALL {
                let area = CameraBubble {
                    corner,
                    size: bubble_size,
                }
                .area(output, size(64, 48));
                let bubble = Bubble {
                    area,
                    picture: Picture::scaled(&camera, area.size).unwrap(),
                };
                let mut picture = canvas(&screen, output).unwrap();
                overlay(&mut picture, &bubble);
                let columns = area.left..area.left + area.size.width();
                let rows = area.top..area.top + area.size.height();
                for y in 0..180 {
                    for x in 0..320 {
                        let pixel = at(&picture, x, y);
                        if columns.contains(&x) && rows.contains(&y) {
                            let middle = area.left + area.size.width() / 2;
                            if x + 1 < middle {
                                assert_eq!(pixel, RED, "{corner:?} {bubble_size:?} {x},{y}");
                            } else if x > middle {
                                assert_eq!(pixel, BLUE, "{corner:?} {bubble_size:?} {x},{y}");
                            }
                        } else {
                            assert_eq!(pixel, GREEN, "{corner:?} {bubble_size:?} {x},{y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_bubble_outside_the_canvas_is_cut_off() {
        let mut picture = canvas(&frame(4, 4, |_, _| GREEN), size(4, 4)).unwrap();
        let red = Picture::scaled(&frame(4, 4, |_, _| RED), size(4, 4)).unwrap();
        picture.draw(&red, 3, 3);
        picture.draw(&red, 9, 9);
        assert_eq!(at(&picture, 3, 3), RED);
        assert_eq!(at(&picture, 2, 3), GREEN);
        assert_eq!(at(&picture, 3, 2), GREEN);
    }
}
