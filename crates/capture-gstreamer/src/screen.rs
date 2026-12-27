#![forbid(unsafe_code)]
//! The screen capture port.

use std::sync::Arc;

use framelet_capture_api::SourceDescriptor;
use framelet_core::composition::PictureSize;
use framelet_core::data_plane::VideoSink;
use framelet_core::ports::{
    CaptureSessionId, MonotonicClock, PortError, ScreenCapturePort, SelectedSource,
};

use crate::feed::{Backend, Feeds, Taker};

/// Captures screens and windows.
pub struct ScreenCapture(Feeds);

impl ScreenCapture {
    /// Creates the adapter. `clock` must be the instance the media pipeline
    /// uses. Pictures larger than `limit` are scaled down by the graphics
    /// card where possible, so that less has to be copied.
    #[must_use]
    pub fn new(clock: Arc<dyn MonotonicClock>, limit: PictureSize) -> Self {
        Self::with_backend(system_screens(clock, limit))
    }

    pub(crate) fn with_backend(backend: Box<dyn Backend>) -> Self {
        Self(Feeds::new("screen", backend))
    }
}

#[cfg(windows)]
fn system_screens(clock: Arc<dyn MonotonicClock>, limit: PictureSize) -> Box<dyn Backend> {
    Box::new(crate::windows::Screens::new(clock, limit))
}

#[cfg(target_os = "linux")]
fn system_screens(clock: Arc<dyn MonotonicClock>, limit: PictureSize) -> Box<dyn Backend> {
    Box::new(crate::portal::PortalScreens::new(clock, limit))
}

impl ScreenCapturePort for ScreenCapture {
    fn list_sources(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        self.0.list()
    }

    fn select(&mut self, source: &SelectedSource) -> Result<SelectedSource, PortError> {
        self.0.select(source)
    }

    fn start(
        &mut self,
        source: &SelectedSource,
        sink: VideoSink,
    ) -> Result<CaptureSessionId, PortError> {
        self.0.attach(&source.id, Taker::Recording(sink))
    }

    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        self.0.detach(session)
    }
}
