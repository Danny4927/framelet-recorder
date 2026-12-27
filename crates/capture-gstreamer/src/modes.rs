#![forbid(unsafe_code)]
//! Chooses the picture format a camera is opened with.
//!
//! Only formats the camera itself reports are considered, so Framelet never
//! asks for something the device cannot deliver (REQ-DEV-02).

use framelet_core::composition::FRAMES_PER_SECOND;
use gstreamer as gst;

/// Largest camera picture that is requested (Spec §4.5).
pub const CAMERA_LIMIT: (i32, i32) = (1280, 720);

/// How a camera sends its pictures.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Encoding {
    /// Uncompressed.
    Raw,
    /// One JPEG file per picture.
    Jpeg,
}

/// One format of a camera, with the index of its entry in the native list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CameraMode {
    pub index: usize,
    pub encoding: Encoding,
    pub width: i32,
    pub height: i32,
    /// Pictures per second, rounded down.
    pub rate: i32,
}

/// Reads the formats a camera reports. Entries that leave a value open or
/// have an unknown encoding are left out.
pub fn camera_modes(caps: &gst::Caps) -> Vec<CameraMode> {
    caps.iter()
        .enumerate()
        .filter_map(|(index, structure)| {
            let encoding = match structure.name().as_str() {
                "video/x-raw" => Encoding::Raw,
                "image/jpeg" => Encoding::Jpeg,
                _ => return None,
            };
            Some(CameraMode {
                index,
                encoding,
                width: structure.get("width").ok()?,
                height: structure.get("height").ok()?,
                rate: highest_rate(structure)?,
            })
        })
        .filter(|mode| mode.width > 0 && mode.height > 0 && mode.rate > 0)
        .collect()
}

/// Cameras report one rate, a list, or a range.
fn highest_rate(structure: &gst::StructureRef) -> Option<i32> {
    let whole = |rate: gst::Fraction| rate.numer().checked_div(rate.denom());
    if let Ok(rate) = structure.get::<gst::Fraction>("framerate") {
        return whole(rate);
    }
    if let Ok(range) = structure.get::<gst::FractionRange>("framerate") {
        return whole(range.max());
    }
    let list = structure.get::<gst::List>("framerate").ok()?;
    list.iter()
        .filter_map(|value| value.get::<gst::Fraction>().ok().and_then(whole))
        .max()
}

/// The format to record: fluent first, then the largest picture within the
/// limit, then uncompressed before JPEG.
pub fn best_mode(modes: &[CameraMode]) -> Option<CameraMode> {
    let fluent = i32::try_from(FRAMES_PER_SECOND).unwrap_or(i32::MAX);
    modes.iter().copied().max_by_key(|mode| {
        let fits = mode.width <= CAMERA_LIMIT.0 && mode.height <= CAMERA_LIMIT.1;
        let area = i64::from(mode.width) * i64::from(mode.height);
        (
            // Below 24 pictures per second movement visibly stutters.
            mode.rate.min(24),
            fits,
            // Too large: the smallest one is the closest.
            if fits { area } else { -area },
            mode.rate.min(fluent),
            mode.encoding == Encoding::Raw,
            // Do not make the camera work for pictures nobody uses.
            -mode.rate,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(encoding: Encoding, width: i32, height: i32, rate: i32) -> CameraMode {
        CameraMode {
            index: 0,
            encoding,
            width,
            height,
            rate,
        }
    }

    #[test]
    fn the_largest_fluent_picture_within_the_limit_wins() {
        use Encoding::{Jpeg, Raw};
        let full_hd = mode(Jpeg, 1920, 1080, 30);
        let hd_slow = mode(Raw, 1280, 720, 10);
        let hd = mode(Jpeg, 1280, 720, 30);
        let vga = mode(Raw, 640, 480, 30);
        assert_eq!(best_mode(&[full_hd, hd_slow, hd, vga]), Some(hd));
        assert_eq!(best_mode(&[full_hd, hd_slow, vga]), Some(vga));
        assert_eq!(best_mode(&[hd_slow]), Some(hd_slow));
        assert_eq!(best_mode(&[]), None);
    }

    #[test]
    fn equal_pictures_prefer_raw_and_the_wanted_rate() {
        use Encoding::{Jpeg, Raw};
        let raw = mode(Raw, 1280, 720, 30);
        assert_eq!(best_mode(&[mode(Jpeg, 1280, 720, 30), raw]), Some(raw));
        assert_eq!(best_mode(&[mode(Raw, 1280, 720, 60), raw]), Some(raw));
        let slower = mode(Raw, 1280, 720, 25);
        assert_eq!(best_mode(&[slower, raw]), Some(raw));
    }

    #[test]
    fn a_camera_with_only_large_pictures_uses_the_smallest() {
        let large = mode(Encoding::Raw, 1920, 1080, 30);
        let huge = mode(Encoding::Raw, 3840, 2160, 30);
        assert_eq!(best_mode(&[huge, large]), Some(large));
    }

    #[test]
    fn native_lists_are_read_and_unusable_entries_left_out() {
        gst::init().unwrap();
        let caps: gst::Caps =
            "video/x-raw,format=NV12,width=1280,height=720,framerate=30000/1001; \
             image/jpeg,width=1920,height=1080,framerate={ (fraction)15/1, (fraction)30/1 }; \
             video/x-raw,format=YUY2,width=640,height=480,framerate=[ 0/1, 60/1 ]; \
             video/x-h264,width=640,height=480,framerate=30/1; \
             video/x-raw,width=[ 1, 100 ],height=480,framerate=30/1; \
             video/x-raw,width=640,height=480,framerate=0/1"
                .parse()
                .unwrap();
        let modes = camera_modes(&caps);
        assert_eq!(
            modes
                .iter()
                .map(|mode| (mode.index, mode.width, mode.rate))
                .collect::<Vec<_>>(),
            [(0, 1280, 29), (1, 1920, 30), (2, 640, 60)]
        );
        assert_eq!(best_mode(&modes).unwrap().index, 0);
    }
}
