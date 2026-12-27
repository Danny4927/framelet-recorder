#![forbid(unsafe_code)]
//! Application core for the Recording bounded context.
//!
//! [`domain`] holds the aggregate and its invariants, [`settings`] the
//! recording settings value objects and their load/save outcomes, [`ports`] the
//! application-owned outbound contracts, [`data_plane`] the bounded media
//! sinks that connect capture adapters to the media pipeline,
//! [`audio_track`] the placement of captured audio on one track,
//! [`recovery`] what happens to interrupted recordings,
//! [`video_track`] the even picture sequence of a video, [`composition`] the
//! picture geometry, and [`application`] the use cases that coordinate the aggregate through those
//! ports. With the `contract-tests` feature (or in this crate's own tests),
//! [`contract`] provides shared port contract suites and the fakes that pass
//! them.

pub mod application;
pub mod audio_track;
pub mod composition;
pub mod countdown;
pub mod data_plane;
pub mod domain;
pub mod ports;
pub mod recovery;
pub mod settings;
pub mod settings_application;
pub mod timeline;
pub mod video_track;

#[cfg(any(test, feature = "contract-tests"))]
// Test support only: a contract suite reports a violation by panicking.
#[allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]
pub mod contract;

pub use application::*;
pub use domain::*;
pub use recovery::RecoveryApplication;
pub use settings_application::{
    ChooseDirectoryError, RecordingSettingsApplication, SettingsSnapshot,
};
