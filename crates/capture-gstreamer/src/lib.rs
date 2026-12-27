#![forbid(unsafe_code)]
//! Screen, window, and camera capture with GStreamer (ADR-0037).
//!
//! Implements the core's [`ScreenCapturePort`], [`CameraCapturePort`], and
//! [`CameraPreviewPort`]. On Windows, screens come from the desktop
//! duplication API, windows from Windows Graphics Capture, and cameras from
//! Media Foundation. On Linux, the XDG desktop portal lets the user pick a
//! screen or window that PipeWire then delivers, and cameras come from V4L2.
//! No GStreamer type crosses a port.
//!
//! GStreamer must already have been started under the plugin rules of
//! ADR-0031. This crate never starts it: every call then fails with
//! [`PortError::CaptureFailed`].
//!
//! Threading: methods block until the source delivers its first picture (at
//! most ten seconds) and belong on a worker. One thread per open source moves
//! pictures into the core's bounded sinks; stopping joins it.
//!
//! [`ScreenCapturePort`]: framelet_core::ports::ScreenCapturePort
//! [`CameraCapturePort`]: framelet_core::ports::CameraCapturePort
//! [`CameraPreviewPort`]: framelet_core::ports::CameraPreviewPort
//! [`PortError::CaptureFailed`]: framelet_core::ports::PortError::CaptureFailed

mod camera;
mod feed;
mod frame;
mod modes;
mod pictures;
#[cfg(target_os = "linux")]
mod portal;
mod screen;
#[cfg(windows)]
mod windows;

pub use camera::Cameras;
pub use screen::ScreenCapture;

#[cfg(test)]
mod tests;
