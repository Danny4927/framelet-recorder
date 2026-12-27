#![forbid(unsafe_code)]
//! Screens and windows on a Wayland desktop.
//!
//! A program cannot list them. The desktop portal asks the user which one may
//! be recorded and hands out a PipeWire stream of exactly that one.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;

use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use ashpd::{Error, PortalError};
use framelet_capture_api::{SourceDescriptor, SourceId, SourceKind};
use framelet_core::composition::{FRAMES_PER_SECOND, PictureSize};
use framelet_core::ports::{MonotonicClock, PortError, SelectedSource};
use gstreamer as gst;

use crate::feed::{Backend, PictureSource};
use crate::pictures::{Behaviour, Pictures, failed, require_gstreamer};

/// The only entry: what it stands for is decided in the system's dialog.
const SOURCE: &str = "portal";

pub struct PortalScreens {
    clock: Arc<dyn MonotonicClock>,
    limit: PictureSize,
    /// The user's answer, used by the next recording only.
    granted: Option<Grant>,
}

/// A stream the user allowed. Dropping it ends the permission.
struct Grant {
    session: Session<Screencast>,
    remote: OwnedFd,
    node: u32,
}

impl Drop for Grant {
    fn drop(&mut self) {
        // The desktop also ends it when the program ends.
        let _ = pollster::block_on(self.session.close());
    }
}

impl PortalScreens {
    pub fn new(clock: Arc<dyn MonotonicClock>, limit: PictureSize) -> Self {
        Self {
            clock,
            limit,
            granted: None,
        }
    }
}

fn map_error(error: Error) -> PortError {
    match error {
        Error::Response(ResponseError::Cancelled) | Error::Portal(PortalError::Cancelled(_)) => {
            PortError::SelectionCancelled
        }
        Error::Portal(PortalError::NotAllowed(_)) => PortError::PermissionDenied,
        Error::PortalNotFound(_) => {
            PortError::Unsupported("this desktop has no screen capture portal".into())
        }
        other => failed(other),
    }
}

async fn ask() -> Result<Grant, Error> {
    let portal = Screencast::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let result = async {
        portal
            .select_sources(
                &session,
                SelectSourcesOptions::default()
                    .set_cursor_mode(CursorMode::EMBEDDED)
                    .set_sources(SourceType::MONITOR | SourceType::WINDOW)
                    .set_multiple(false)
                    .set_persist_mode(PersistMode::DoNot),
            )
            .await?
            .response()?;
        let answer = portal
            .start(&session, None, Default::default())
            .await?
            .response()?;
        let node = answer
            .streams()
            .first()
            .ok_or(Error::NoResponse)?
            .pipe_wire_node_id();
        let remote = portal
            .open_pipe_wire_remote(&session, Default::default())
            .await?;
        Ok::<_, Error>((node, remote))
    }
    .await;
    match result {
        Ok((node, remote)) => Ok(Grant {
            session,
            remote,
            node,
        }),
        Err(error) => {
            // The refusal is what gets reported.
            let _ = session.close().await;
            Err(error)
        }
    }
}

/// Only Wayland is supported (ADR-0038).
fn require_wayland() -> Result<(), PortError> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Ok(())
    } else {
        Err(PortError::Unsupported(
            "screen recording needs a Wayland session".into(),
        ))
    }
}

impl Backend for PortalScreens {
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        require_wayland()?;
        Ok(vec![SourceDescriptor {
            id: SourceId::new(SOURCE).map_err(|error| failed(format_args!("{error:?}")))?,
            name: "Bildschirm oder Fenster (Auswahl beim Start)".into(),
            kind: SourceKind::Screen,
        }])
    }

    fn select(&mut self, source: &SelectedSource) -> Result<SelectedSource, PortError> {
        if source.id.as_str() != SOURCE {
            return Err(PortError::SourceUnavailable);
        }
        require_wayland()?;
        require_gstreamer()?;
        self.granted = None;
        self.granted = Some(pollster::block_on(ask()).map_err(map_error)?);
        Ok(source.clone())
    }

    fn open(&mut self, source: &SourceId) -> Result<Box<dyn PictureSource>, PortError> {
        require_gstreamer()?;
        let grant = self
            .granted
            .take()
            .filter(|_| source.as_str() == SOURCE)
            .ok_or(PortError::SourceUnavailable)?;
        // Sends pictures only when something changed, but the last one again
        // every second.
        let element = gst::ElementFactory::make("pipewiresrc")
            .property("fd", grant.remote.as_raw_fd())
            .property("path", grant.node.to_string())
            .property("do-timestamp", true)
            .property("always-copy", true)
            .property("keepalive-time", 1000_i32)
            .build()
            .map_err(failed)?;
        let (width, height) = (self.limit.width(), self.limit.height());
        let tail = format!(
            "capsfilter caps=video/x-raw ! videorate drop-only=true max-rate={FRAMES_PER_SECOND} \
             ! videoconvertscale \
             ! capsfilter caps=\"video/x-raw,format=BGRA,width=[2,{width}],height=[2,{height}],pixel-aspect-ratio=1/1\""
        );
        Pictures::open(
            &element,
            &tail,
            Arc::clone(&self.clock),
            Behaviour {
                silence_limit: None,
                timed: false,
            },
            Some(Box::new(grant)),
        )
        .map(|pictures| Box::new(pictures) as Box<dyn PictureSource>)
    }
}
