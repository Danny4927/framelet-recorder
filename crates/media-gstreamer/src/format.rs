#![forbid(unsafe_code)]
//! The file formats of ADR-0030 and the GStreamer elements each one needs.

use gstreamer as gst;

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
    }
}
