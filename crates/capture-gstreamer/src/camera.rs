#![forbid(unsafe_code)]
//! The camera port and the camera preview.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use framelet_capture_api::{SourceDescriptor, SourceId, SourceKind};
use framelet_core::data_plane::VideoSink;
use framelet_core::ports::{
    CameraCapturePort, CameraPreviewPort, CaptureSessionId, MonotonicClock, PortError,
    PreviewViewer, SelectedSource,
};
use gstreamer as gst;
use gstreamer::prelude::*;

use crate::feed::{Backend, Feeds, PictureSource, Taker};
use crate::modes::{CAMERA_LIMIT, Encoding, best_mode, camera_modes};
use crate::pictures::{Behaviour, Pictures, failed, require_gstreamer};

/// A camera sends pictures all the time, so this silence means it is gone.
const SILENCE_LIMIT: Duration = Duration::from_secs(5);
/// Name of the native interface whose cameras are used. Others list the same
/// devices again.
const INTERFACE: &str = if cfg!(windows) {
    "mediafoundation"
} else {
    "v4l2"
};

struct Shared {
    feeds: Feeds,
    preview: Option<CaptureSessionId>,
}

/// Captures and previews cameras. Clones share their devices, so a camera
/// can be previewed and recorded at the same time.
#[derive(Clone)]
pub struct Cameras(Arc<Mutex<Shared>>);

impl Cameras {
    /// Creates the adapter. `clock` must be the instance the media pipeline
    /// uses. No device is touched before a port method is called.
    #[must_use]
    pub fn new(clock: Arc<dyn MonotonicClock>) -> Self {
        Self::with_backend(Box::new(SystemCameras { clock }))
    }

    pub(crate) fn with_backend(backend: Box<dyn Backend>) -> Self {
        Self(Arc::new(Mutex::new(Shared {
            feeds: Feeds::new("camera", backend),
            preview: None,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl CameraCapturePort for Cameras {
    fn list_sources(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        self.lock().feeds.list()
    }

    fn start(
        &mut self,
        source: &SelectedSource,
        sink: VideoSink,
    ) -> Result<CaptureSessionId, PortError> {
        self.lock().feeds.attach(&source.id, Taker::Recording(sink))
    }

    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        self.lock().feeds.detach(session)
    }
}

impl CameraPreviewPort for Cameras {
    fn start_preview(
        &mut self,
        source: &SelectedSource,
        viewer: Arc<dyn PreviewViewer>,
    ) -> Result<(), PortError> {
        self.stop_preview();
        let mut shared = self.lock();
        let session = shared.feeds.attach(&source.id, Taker::Preview(viewer))?;
        shared.preview = Some(session);
        Ok(())
    }

    fn stop_preview(&mut self) {
        let mut shared = self.lock();
        if let Some(session) = shared.preview.take() {
            // Only a panicked worker fails here, and it shows nothing more.
            let _ = shared.feeds.detach(&session);
        }
    }
}

struct SystemCameras {
    clock: Arc<dyn MonotonicClock>,
}

/// Devices of `class` that belong to `interface`.
pub fn devices(class: &str, interface: &str) -> Result<Vec<gst::Device>, PortError> {
    require_gstreamer()?;
    let monitor = gst::DeviceMonitor::new();
    monitor
        .add_filter(Some(class), None)
        .ok_or_else(|| failed("this system lists no such devices"))?;
    monitor.start().map_err(failed)?;
    let devices = monitor.devices();
    monitor.stop();
    Ok(devices
        .into_iter()
        .filter(|device| property(device, "device.api").as_deref() == Some(interface))
        .collect())
}

pub fn property(device: &gst::Device, name: &str) -> Option<String> {
    device.properties()?.get::<String>(name).ok()
}

/// Devices with a readable path, which identifies them.
fn cameras() -> Result<Vec<(SourceId, gst::Device)>, PortError> {
    Ok(devices("Video/Source", INTERFACE)?
        .into_iter()
        .filter_map(|device| {
            let id = SourceId::new(property(&device, "device.path")?).ok()?;
            Some((id, device))
        })
        .collect())
}

/// Tells equal names apart: "Camera", "Camera (2)".
pub fn distinct_names(names: Vec<String>) -> Vec<String> {
    let mut result: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        let mut candidate = name.clone();
        let mut number = 2_u32;
        while result.contains(&candidate) {
            candidate = format!("{name} ({number})");
            number = number.saturating_add(1);
        }
        result.push(candidate);
    }
    result
}

impl Backend for SystemCameras {
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        let (ids, names): (Vec<_>, Vec<_>) = cameras()?
            .into_iter()
            .map(|(id, device)| (id, device.display_name().to_string()))
            .unzip();
        Ok(ids
            .into_iter()
            .zip(distinct_names(names))
            .map(|(id, name)| SourceDescriptor {
                id,
                name,
                kind: SourceKind::Camera,
            })
            .collect())
    }

    fn open(&mut self, source: &SourceId) -> Result<Box<dyn PictureSource>, PortError> {
        let (_, device) = cameras()?
            .into_iter()
            .find(|(id, _)| id == source)
            .ok_or(PortError::SourceUnavailable)?;
        let caps = device.caps().ok_or(PortError::SourceUnavailable)?;
        let mode = best_mode(&camera_modes(&caps))
            .ok_or_else(|| PortError::Unsupported("the camera's picture format".into()))?;
        let mut format = caps
            .structure(mode.index)
            .ok_or(PortError::SourceUnavailable)?
            .to_owned();
        format.fixate_field_nearest_fraction("framerate", gst::Fraction::new(30, 1));
        let decoder = match mode.encoding {
            Encoding::Raw => "",
            Encoding::Jpeg => "jpegdec ! ",
        };
        let (width, height) = CAMERA_LIMIT;
        let tail = format!(
            "{decoder}videoconvertscale \
             ! capsfilter caps=\"video/x-raw,format=BGRA,width=[2,{width}],height=[2,{height}],pixel-aspect-ratio=1/1\""
        );
        let element = device.create_element(None).map_err(failed)?;
        let filter = gst::ElementFactory::make("capsfilter")
            .property("caps", gst::Caps::from_iter([format]))
            .build()
            .map_err(failed)?;
        let camera = gst::Bin::new();
        camera.add_many([&element, &filter]).map_err(failed)?;
        element.link(&filter).map_err(failed)?;
        let pad = filter
            .static_pad("src")
            .ok_or_else(|| failed("the camera has no output"))?;
        let pad = gst::GhostPad::with_target(&pad).map_err(failed)?;
        camera.add_pad(&pad).map_err(failed)?;
        Pictures::open(
            camera.upcast_ref(),
            &tail,
            Arc::clone(&self.clock),
            Behaviour {
                silence_limit: Some(SILENCE_LIMIT),
                timed: true,
            },
            None,
        )
        .map(|pictures| Box::new(pictures) as Box<dyn PictureSource>)
    }
}

#[cfg(test)]
mod tests {
    use super::distinct_names;

    #[test]
    fn equal_names_get_a_number() {
        let names = ["Cam", "Cam", "Cam (2)", "Other", "Cam"].map(String::from);
        assert_eq!(
            distinct_names(names.into()),
            ["Cam", "Cam (2)", "Cam (2) (2)", "Other", "Cam (3)"]
        );
    }
}
