#![forbid(unsafe_code)]
//! Picture geometry of a video recording: output size, quality, and the
//! camera bubble of screen + webcam recordings (ADR-0039).
//!
//! Pure integer arithmetic on sizes and rectangles, so every media adapter
//! places the same pictures at the same pixels. No pixels are touched here.

/// Frames per second of every video recording (Spec §4.5).
pub const FRAMES_PER_SECOND: u32 = 30;

/// Width and height in pixels; neither is ever zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureSize {
    width: u32,
    height: u32,
}

impl PictureSize {
    /// Creates a size; `None` when a side is zero.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            None
        } else {
            Some(Self { width, height })
        }
    }

    /// Width in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// The size video encoders accept: odd sides grow by one pixel. The
    /// picture is padded, never cropped (Spec §6.3).
    #[must_use]
    pub const fn padded_to_even(self) -> Self {
        Self {
            width: self.width.saturating_add(self.width % 2),
            height: self.height.saturating_add(self.height % 2),
        }
    }

    /// The largest size with this aspect ratio inside `bounds`. Grows and
    /// shrinks; sides are rounded to the nearest pixel and stay at least one.
    #[must_use]
    pub fn fitted_into(self, bounds: Self) -> Self {
        let (width, height) = (u64::from(self.width), u64::from(self.height));
        let (max_width, max_height) = (u64::from(bounds.width), u64::from(bounds.height));
        // Compares the aspect ratios without division.
        if width.saturating_mul(max_height) >= max_width.saturating_mul(height) {
            Self {
                width: bounds.width,
                height: scaled(height, max_width, width, bounds.height),
            }
        } else {
            Self {
                width: scaled(width, max_height, height, bounds.width),
                height: bounds.height,
            }
        }
    }

    /// Like [`Self::fitted_into`], but never larger than the picture itself.
    #[must_use]
    pub fn limited_to(self, bounds: Self) -> Self {
        if self.width <= bounds.width && self.height <= bounds.height {
            self
        } else {
            self.fitted_into(bounds)
        }
    }
}

/// `value * numerator / denominator`, rounded, within `1..=maximum`.
fn scaled(value: u64, numerator: u64, denominator: u64, maximum: u32) -> u32 {
    let denominator = denominator.max(1);
    let result = value
        .saturating_mul(numerator)
        .saturating_add(denominator / 2)
        / denominator;
    u32::try_from(result).unwrap_or(maximum).clamp(1, maximum)
}

/// A rectangle inside a picture, in pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureArea {
    /// Distance of the left edge from the left edge of the picture.
    pub left: u32,
    /// Distance of the upper edge from the upper edge of the picture.
    pub top: u32,
    /// Size of the area.
    pub size: PictureSize,
}

impl PictureArea {
    /// Where a picture of size `content` appears in `canvas`: as large as
    /// possible, centred, aspect ratio kept.
    #[must_use]
    pub fn centred(content: PictureSize, canvas: PictureSize) -> Self {
        let size = content.fitted_into(canvas);
        Self {
            left: canvas.width.saturating_sub(size.width) / 2,
            top: canvas.height.saturating_sub(size.height) / 2,
            size,
        }
    }
}

/// How sharp a video is recorded; the user chooses one of three.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum VideoQuality {
    /// Up to 1280 × 720 for small files.
    Compact,
    /// Up to 1920 × 1080, the default of Spec §4.5.
    #[default]
    Standard,
    /// Up to 1920 × 1080 with twice the data rate.
    High,
}

impl VideoQuality {
    /// Every quality, from small to large files.
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::High];

    /// Largest picture that is recorded. Smaller sources keep their size.
    #[must_use]
    pub const fn picture_limit(self) -> PictureSize {
        match self {
            Self::Compact => PictureSize {
                width: 1280,
                height: 720,
            },
            Self::Standard | Self::High => PictureSize {
                width: 1920,
                height: 1080,
            },
        }
    }

    /// Target data rate of the encoded video in kilobits per second.
    #[must_use]
    pub const fn kilobits_per_second(self) -> u32 {
        match self {
            Self::Compact => 3_000,
            Self::Standard => 6_000,
            Self::High => 12_000,
        }
    }
}

/// Corner of the screen recording in which the camera appears.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BubbleCorner {
    /// Upper left.
    TopLeft,
    /// Upper right.
    TopRight,
    /// Lower left.
    BottomLeft,
    /// Lower right, the default (REQ-PIP-01).
    #[default]
    BottomRight,
}

impl BubbleCorner {
    /// Every corner in reading order.
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];
}

/// Size of the camera picture relative to the output width.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum BubbleSize {
    /// 15 % of the output width.
    Small,
    /// 20 % of the output width, the default (REQ-PIP-02).
    #[default]
    Medium,
    /// 30 % of the output width.
    Large,
}

impl BubbleSize {
    /// Every size, from small to large.
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    const fn percent_of_width(self) -> u32 {
        match self {
            Self::Small => 15,
            Self::Medium => 20,
            Self::Large => 30,
        }
    }
}

/// Where and how large the camera appears in a screen + webcam recording.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct CameraBubble {
    /// Corner of the output.
    pub corner: BubbleCorner,
    /// Size relative to the output.
    pub size: BubbleSize,
}

impl CameraBubble {
    /// The pixels the camera covers in `output`.
    ///
    /// The whole camera picture is shown with its aspect ratio (fit, never
    /// crop). The distance to the edges is 2 % of the output width. A very
    /// tall camera picture is limited to half of the output height.
    #[must_use]
    pub fn area(self, output: PictureSize, camera: PictureSize) -> PictureArea {
        let bounds = PictureSize {
            width: percent(output.width, self.size.percent_of_width()),
            height: percent(output.height, 50),
        };
        let size = camera.fitted_into(bounds);
        let free_width = output.width.saturating_sub(size.width);
        let free_height = output.height.saturating_sub(size.height);
        let margin = percent(output.width, 2);
        let (near_left, near_top) = (margin.min(free_width), margin.min(free_height));
        let (far_left, far_top) = (
            free_width.saturating_sub(margin),
            free_height.saturating_sub(margin),
        );
        let (left, top) = match self.corner {
            BubbleCorner::TopLeft => (near_left, near_top),
            BubbleCorner::TopRight => (far_left, near_top),
            BubbleCorner::BottomLeft => (near_left, far_top),
            BubbleCorner::BottomRight => (far_left, far_top),
        };
        PictureArea { left, top, size }
    }
}

/// `percent` percent of `value`, rounded, at least one.
fn percent(value: u32, percent: u32) -> u32 {
    scaled(u64::from(value), u64::from(percent), 100, value.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(width: u32, height: u32) -> PictureSize {
        PictureSize::new(width, height).unwrap()
    }

    fn area(left: u32, top: u32, width: u32, height: u32) -> PictureArea {
        PictureArea {
            left,
            top,
            size: size(width, height),
        }
    }

    #[test]
    fn a_side_of_zero_is_no_size() {
        assert_eq!(PictureSize::new(0, 1), None);
        assert_eq!(PictureSize::new(1, 0), None);
        assert_eq!((size(3, 2).width(), size(3, 2).height()), (3, 2));
    }

    #[test]
    fn odd_sides_are_padded_by_one_pixel() {
        assert_eq!(size(1365, 767).padded_to_even(), size(1366, 768));
        assert_eq!(size(1366, 768).padded_to_even(), size(1366, 768));
        assert_eq!(size(1, 2).padded_to_even(), size(2, 2));
    }

    #[test]
    fn fitting_keeps_the_aspect_ratio_inside_the_bounds() {
        let full_hd = size(1920, 1080);
        assert_eq!(size(3840, 2160).fitted_into(full_hd), full_hd);
        assert_eq!(size(3440, 1440).fitted_into(full_hd), size(1920, 804));
        assert_eq!(size(1080, 1920).fitted_into(full_hd), size(608, 1080));
        assert_eq!(size(640, 480).fitted_into(full_hd), size(1440, 1080));
        assert_eq!(size(7680, 1).fitted_into(full_hd), size(1920, 1));
    }

    #[test]
    fn small_pictures_are_not_enlarged() {
        let full_hd = size(1920, 1080);
        assert_eq!(size(800, 600).limited_to(full_hd), size(800, 600));
        assert_eq!(size(1920, 1080).limited_to(full_hd), full_hd);
        assert_eq!(size(1920, 1200).limited_to(full_hd), size(1728, 1080));
        assert_eq!(size(2560, 1080).limited_to(full_hd), size(1920, 810));
    }

    #[test]
    fn a_picture_of_another_shape_is_centred() {
        let canvas = size(1920, 1080);
        assert_eq!(
            PictureArea::centred(size(640, 480), canvas),
            area(240, 0, 1440, 1080)
        );
        assert_eq!(
            PictureArea::centred(size(1920, 540), canvas),
            area(0, 270, 1920, 540)
        );
        assert_eq!(PictureArea::centred(canvas, canvas), area(0, 0, 1920, 1080));
    }

    #[test]
    fn defaults_follow_the_specification() {
        assert_eq!(FRAMES_PER_SECOND, 30);
        assert_eq!(VideoQuality::default().picture_limit(), size(1920, 1080));
        assert_eq!(CameraBubble::default().corner, BubbleCorner::BottomRight);
        // 20 % of 1920 is 384.
        assert_eq!(
            CameraBubble::default().area(size(1920, 1080), size(1280, 720)),
            area(1498, 826, 384, 216)
        );
    }

    #[test]
    fn every_quality_differs_in_size_or_data_rate() {
        let rates = VideoQuality::ALL.map(VideoQuality::kilobits_per_second);
        assert_eq!(rates, [3_000, 6_000, 12_000]);
        assert_eq!(VideoQuality::Compact.picture_limit(), size(1280, 720));
        assert_eq!(VideoQuality::High.picture_limit(), size(1920, 1080));
    }

    #[test]
    fn every_corner_and_size_has_its_place() {
        let output = size(1000, 800);
        let camera = size(200, 100);
        let expected = [
            (BubbleSize::Small, 150, 75),
            (BubbleSize::Medium, 200, 100),
            (BubbleSize::Large, 300, 150),
        ];
        for (bubble_size, width, height) in expected {
            let (right, bottom) = (1000 - 20 - width, 800 - 20 - height);
            for (corner, left, top) in [
                (BubbleCorner::TopLeft, 20, 20),
                (BubbleCorner::TopRight, right, 20),
                (BubbleCorner::BottomLeft, 20, bottom),
                (BubbleCorner::BottomRight, right, bottom),
            ] {
                let bubble = CameraBubble {
                    corner,
                    size: bubble_size,
                };
                assert_eq!(
                    bubble.area(output, camera),
                    area(left, top, width, height),
                    "{bubble:?}"
                );
            }
        }
    }

    #[test]
    fn the_bubble_never_leaves_the_output() {
        let sides = [1, 2, 3, 7, 50, 333, 1080, 1920, 7680];
        for output in sides.into_iter().flat_map(|w| sides.map(|h| size(w, h))) {
            for camera in sides.into_iter().flat_map(|w| sides.map(|h| size(w, h))) {
                for corner in BubbleCorner::ALL {
                    for bubble_size in BubbleSize::ALL {
                        let bubble = CameraBubble {
                            corner,
                            size: bubble_size,
                        };
                        let area = bubble.area(output, camera);
                        assert!(
                            area.left + area.size.width <= output.width
                                && area.top + area.size.height <= output.height,
                            "{bubble:?} {output:?} {camera:?}: {area:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_portrait_camera_covers_at_most_half_the_height() {
        let area = CameraBubble {
            size: BubbleSize::Large,
            ..CameraBubble::default()
        }
        .area(size(1920, 1080), size(720, 1280));
        assert_eq!(area.size, size(304, 540));
    }
}
