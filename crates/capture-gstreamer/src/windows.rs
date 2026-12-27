#![forbid(unsafe_code)]
//! Screens and windows on Windows.
//!
//! Screens are read with the desktop duplication API, windows with Windows
//! Graphics Capture, both through GStreamer's `d3d11screencapturesrc`. The
//! graphics card scales the picture before it is copied to main memory.

use std::sync::Arc;

use framelet_capture_api::{SourceDescriptor, SourceId, SourceKind};
use framelet_core::composition::{FRAMES_PER_SECOND, PictureSize};
use framelet_core::ports::{MonotonicClock, PortError};
use gstreamer as gst;
use gstreamer::prelude::*;
use winsafe::{DwmAttr, HWND, co};

use crate::camera::{devices, distinct_names, property};
use crate::feed::{Backend, PictureSource};
use crate::pictures::{Behaviour, Pictures, failed, require_gstreamer};

const ELEMENT: &str = "d3d11screencapturesrc";
const MONITOR: &str = "monitor:";
const WINDOW: &str = "window:";

pub struct Screens {
    clock: Arc<dyn MonotonicClock>,
    limit: PictureSize,
}

/// A window that is open right now.
struct Window {
    handle: u64,
    title: String,
}

impl Screens {
    pub fn new(clock: Arc<dyn MonotonicClock>, limit: PictureSize) -> Self {
        Self { clock, limit }
    }
}

/// Screens, the primary one first.
fn monitors() -> Result<Vec<(SourceId, gst::Device)>, PortError> {
    let mut monitors: Vec<_> = devices("Source/Monitor", "d3d11")?
        .into_iter()
        .filter_map(|device| {
            let path = property(&device, "device.path")?;
            let id = SourceId::new(format!("{MONITOR}{path}")).ok()?;
            Some((id, device))
        })
        .collect();
    monitors.sort_by_key(|(_, device)| {
        let primary = device
            .properties()
            .and_then(|properties| properties.get::<bool>("device.primary").ok());
        primary != Some(true)
    });
    Ok(monitors)
}

fn monitor_name(index: usize, device: &gst::Device) -> String {
    let number = index.saturating_add(1);
    let size = device.caps().and_then(|caps| {
        let format = caps.structure(0)?;
        Some((
            format.get::<i32>("width").ok()?,
            format.get::<i32>("height").ok()?,
        ))
    });
    match size {
        Some((width, height)) => format!("Bildschirm {number} ({width} × {height})"),
        None => format!("Bildschirm {number}"),
    }
}

/// The windows a user would see in the task switcher, without Framelet's own.
fn windows() -> Vec<Window> {
    let own = std::process::id();
    let mut windows = Vec::new();
    let listed = winsafe::EnumWindows(|window: HWND| {
        if let Some(window) = switchable(&window, own) {
            windows.push(window);
        }
        true
    });
    // Without a list only the screens are offered.
    if listed.is_err() {
        windows.clear();
    }
    windows
}

fn switchable(window: &HWND, own_process: u32) -> Option<Window> {
    if !window.IsWindowVisible() || window.IsIconic() {
        return None;
    }
    let (_, process) = window.GetWindowThreadProcessId();
    let tool = window.style_ex().has(co::WS_EX::TOOLWINDOW);
    let owned = window.GetWindow(co::GW::OWNER).is_ok();
    // Suspended apps and windows on other desktops look visible otherwise.
    let hidden = matches!(
        window.DwmGetWindowAttribute(co::DWMWA::CLOAKED),
        Ok(DwmAttr::Cloaked(reason)) if reason != co::DWM_CLOAKED::default()
    );
    if process == own_process || tool || owned || hidden {
        return None;
    }
    let title = window.GetWindowText().ok()?;
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    Some(Window {
        handle: u64::from_str_radix(&format!("{window:x}"), 16).ok()?,
        title: title.into(),
    })
}

/// Whether this GStreamer can record single windows.
fn windows_supported() -> bool {
    gst::ElementFactory::find(ELEMENT)
        .and_then(|factory| factory.create().build().ok())
        .is_some_and(|element| {
            element.has_property("window-handle") && element.has_property("capture-api")
        })
}

impl Backend for Screens {
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        let mut sources: Vec<SourceDescriptor> = monitors()?
            .into_iter()
            .enumerate()
            .map(|(index, (id, device))| SourceDescriptor {
                id,
                name: monitor_name(index, &device),
                kind: SourceKind::Screen,
            })
            .collect();
        if windows_supported() {
            let windows = windows();
            let titles = windows
                .iter()
                .map(|window| format!("Fenster: {}", window.title))
                .collect();
            for (window, name) in windows.iter().zip(distinct_names(titles)) {
                let id = SourceId::new(format!("{WINDOW}{:x}", window.handle))
                    .map_err(|error| failed(format_args!("{error:?}")))?;
                sources.push(SourceDescriptor {
                    id,
                    name,
                    kind: SourceKind::Screen,
                });
            }
        }
        Ok(sources)
    }

    fn open(&mut self, source: &SourceId) -> Result<Box<dyn PictureSource>, PortError> {
        require_gstreamer()?;
        let element = match source.as_str().strip_prefix(WINDOW) {
            Some(handle) => {
                // Only a window that is still listed is ever opened.
                let window = windows()
                    .into_iter()
                    .find(|window| format!("{:x}", window.handle) == handle)
                    .ok_or(PortError::SourceUnavailable)?;
                gst::ElementFactory::make(ELEMENT)
                    .property_from_str("capture-api", "wgc")
                    .property("window-handle", window.handle)
                    .build()
                    .map_err(failed)?
            }
            None => monitors()?
                .into_iter()
                .find(|(id, _)| id == source)
                .ok_or(PortError::SourceUnavailable)?
                .1
                .create_element(None)
                .map_err(failed)?,
        };
        element.set_property("show-cursor", true);
        let (width, height) = (self.limit.width(), self.limit.height());
        let tail = format!(
            "capsfilter caps=video/x-raw(memory:D3D11Memory),framerate={FRAMES_PER_SECOND}/1 ! d3d11convert \
             ! video/x-raw(memory:D3D11Memory),format=BGRA,width=[2,{width}],height=[2,{height}],pixel-aspect-ratio=1/1 \
             ! d3d11download"
        );
        Pictures::open(
            &element,
            &tail,
            Arc::clone(&self.clock),
            // A window that is minimized shows nothing new.
            Behaviour {
                silence_limit: None,
                timed: false,
            },
            None,
        )
        .map(|pictures| Box::new(pictures) as Box<dyn PictureSource>)
    }
}
