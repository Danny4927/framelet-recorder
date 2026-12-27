#![forbid(unsafe_code)]
//! The file formats of ADR-0030 and the GStreamer elements each one needs.

use framelet_core::composition::{FRAMES_PER_SECOND, VideoQuality};
use gstreamer as gst;
use gstreamer::prelude::*;

/// Longest time the trial of a video encoder may take.
const PROBE_TIMEOUT: gst::ClockTime = gst::ClockTime::from_seconds(5);

/// Elements every microphone recording uses.
const COMMON: [&str; 5] = [
    "appsrc",
    "audioconvert",
    "audioresample",
    "capsfilter",
    "filesink",
];

/// File format of a microphone recording.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MicrophoneFormat {
    /// AAC in a fragmented MP4 file, encoded by Windows.
    M4a,
    /// Opus in WebM.
    WebmOpus,
}

impl MicrophoneFormat {
    /// In order of preference: the system's AAC encoder exists only on
    /// Windows, so everything else gets WebM (ADR-0030).
    const PREFERENCE: [Self; 2] = [Self::M4a, Self::WebmOpus];

    /// File extension of the recordings, without a dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::M4a => "m4a",
            Self::WebmOpus => "webm",
        }
    }

    /// Encoder and container, from raw audio to the bytes of the file. An MP4
    /// fragment per second bounds what a crash can cost (ADR-0031).
    pub(crate) const fn encoding(self) -> &'static str {
        match self {
            Self::M4a => "mfaacenc bitrate=128000 ! aacparse ! mp4mux fragment-duration=1000",
            Self::WebmOpus => "opusenc bitrate=128000 ! webmmux",
        }
    }

    const fn elements(self) -> &'static [&'static str] {
        match self {
            Self::M4a => &["mfaacenc", "aacparse", "mp4mux"],
            Self::WebmOpus => &["opusenc", "webmmux"],
        }
    }

    /// The preferred format whose elements `exists` reports, or the name of
    /// the first element that is missing for the last resort.
    pub(crate) fn choose(exists: impl Fn(&str) -> bool) -> Result<Self, &'static str> {
        if let Some(missing) = COMMON.into_iter().find(|name| !exists(name)) {
            return Err(missing);
        }
        let mut missing = "";
        for format in Self::PREFERENCE {
            match format.elements().iter().find(|name| !exists(name)) {
                None => return Ok(format),
                Some(name) => missing = name,
            }
        }
        Err(missing)
    }

    /// Chooses from the elements GStreamer has registered.
    pub(crate) fn installed() -> Result<Self, &'static str> {
        Self::choose(|name| gst::ElementFactory::find(name).is_some())
    }
}

/// Elements every video recording uses.
const VIDEO_COMMON: [&str; 6] = [
    "appsrc",
    "audioconvert",
    "audioresample",
    "filesink",
    "queue",
    "videoconvert",
];

/// File format of a video recording.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoFormat {
    /// H.264 and AAC in a fragmented MP4 file, encoded by Windows.
    Mp4,
    /// VP9 and Opus in WebM.
    Webm,
}

impl VideoFormat {
    /// In order of preference, as for microphone recordings (ADR-0030).
    pub(crate) const PREFERENCE: [Self; 2] = [Self::Mp4, Self::Webm];

    /// File extension of the recordings, without a dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
        }
    }

    /// Encoder for raw pictures. A complete picture every two seconds keeps
    /// jumping within the video quick.
    pub(crate) fn video_encoding(self, kilobits_per_second: u32) -> String {
        let distance = FRAMES_PER_SECOND.saturating_mul(2);
        match self {
            Self::Mp4 => format!(
                "video/x-raw,format=NV12,colorimetry=bt709 ! mfh264enc bitrate={kilobits_per_second} \
                 gop-size={distance} ! h264parse"
            ),
            // Fast enough for a live recording at the cost of larger files.
            Self::Webm => format!(
                "video/x-raw,format=I420,colorimetry=bt709 ! vp9enc deadline=1 cpu-used=8 \
                 row-mt=true threads=4 lag-in-frames=0 end-usage=vbr \
                 target-bitrate={} keyframe-max-dist={distance}",
                u64::from(kilobits_per_second).saturating_mul(1000)
            ),
        }
    }

    pub(crate) const fn audio_encoding(self) -> &'static str {
        match self {
            Self::Mp4 => "mfaacenc bitrate=128000 ! aacparse",
            Self::Webm => "opusenc bitrate=128000",
        }
    }

    pub(crate) const fn container(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4mux fragment-duration=1000",
            Self::Webm => "webmmux",
        }
    }

    const fn elements(self) -> &'static [&'static str] {
        match self {
            Self::Mp4 => &["mfh264enc", "h264parse", "mfaacenc", "aacparse", "mp4mux"],
            Self::Webm => &["vp9enc", "opusenc", "webmmux"],
        }
    }

    /// The preferred format whose elements `exists` reports and for which
    /// `works` holds. `None` when this system cannot record video.
    pub(crate) fn choose(
        exists: impl Fn(&str) -> bool,
        works: impl Fn(Self) -> bool,
    ) -> Option<Self> {
        if !VIDEO_COMMON.into_iter().all(&exists) {
            return None;
        }
        Self::PREFERENCE
            .into_iter()
            .find(|format| format.elements().iter().all(|name| exists(name)) && works(*format))
    }

    /// Chooses from the elements GStreamer has registered.
    pub(crate) fn installed() -> Option<Self> {
        Self::choose(
            |name| gst::ElementFactory::find(name).is_some(),
            Self::encodes,
        )
    }

    /// Whether the encoder takes a few pictures of the largest size. Video
    /// encoders of the system depend on the graphics card and its driver, so
    /// their presence alone promises nothing.
    fn encodes(self) -> bool {
        let limit = VideoQuality::High.picture_limit();
        let description = format!(
            "videotestsrc num-buffers=3 pattern=black \
             ! video/x-raw,width={},height={},framerate={FRAMES_PER_SECOND}/1 ! videoconvert ! {} ! fakesink",
            limit.width(),
            limit.height(),
            self.video_encoding(VideoQuality::High.kilobits_per_second())
        );
        let Ok(pipeline) = gst::parse::launch(&description) else {
            return false;
        };
        let started = pipeline.set_state(gst::State::Playing).is_ok();
        let encoded = started
            && pipeline
                .bus()
                .and_then(|bus| {
                    bus.timed_pop_filtered(
                        PROBE_TIMEOUT,
                        &[gst::MessageType::Eos, gst::MessageType::Error],
                    )
                })
                .is_some_and(|message| message.type_() == gst::MessageType::Eos);
        let _ = pipeline.set_state(gst::State::Null);
        encoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(missing: &[&str]) -> Result<MicrophoneFormat, &'static str> {
        MicrophoneFormat::choose(|name| !missing.contains(&name))
    }

    #[test]
    fn system_aac_is_preferred_and_webm_is_the_fallback() {
        assert_eq!(choose(&[]), Ok(MicrophoneFormat::M4a));
        for missing in ["mfaacenc", "aacparse", "mp4mux"] {
            assert_eq!(choose(&[missing]), Ok(MicrophoneFormat::WebmOpus));
        }
    }

    #[test]
    fn a_missing_element_is_named() {
        assert_eq!(choose(&["filesink"]), Err("filesink"));
        assert_eq!(choose(&["mfaacenc", "opusenc"]), Err("opusenc"));
        assert_eq!(choose(&["mp4mux", "webmmux"]), Err("webmmux"));
    }

    #[test]
    fn extensions_match_the_container() {
        assert_eq!(MicrophoneFormat::M4a.extension(), "m4a");
        assert_eq!(MicrophoneFormat::WebmOpus.extension(), "webm");
        assert_eq!(VideoFormat::Mp4.extension(), "mp4");
        assert_eq!(VideoFormat::Webm.extension(), "webm");
    }

    #[test]
    fn video_uses_the_first_format_that_is_complete_and_works() {
        let choose = |missing: &[&str], broken: &[VideoFormat]| {
            VideoFormat::choose(
                |name| !missing.contains(&name),
                |format| !broken.contains(&format),
            )
        };
        assert_eq!(choose(&[], &[]), Some(VideoFormat::Mp4));
        for missing in ["mfh264enc", "h264parse", "mfaacenc", "mp4mux"] {
            assert_eq!(choose(&[missing], &[]), Some(VideoFormat::Webm));
        }
        assert_eq!(choose(&[], &[VideoFormat::Mp4]), Some(VideoFormat::Webm));
        assert_eq!(choose(&["vp9enc"], &[VideoFormat::Mp4]), None);
        assert_eq!(choose(&["videoconvert"], &[]), None);
        assert_eq!(choose(&[], &VideoFormat::PREFERENCE), None);
    }

    /// The probe tells working encoders from broken ones.
    #[test]
    fn the_installed_format_really_encodes() {
        gst::init().unwrap();
        assert!(VideoFormat::installed().is_some());
    }
}
