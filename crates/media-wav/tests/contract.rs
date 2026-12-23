#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)] // test helpers
//! Runs the shared `MediaPipelinePort` contract suites (ADR-0021) and
//! file-level checks against `WavMediaPipeline` with real files.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use framelet_core::contract::fakes::{FakeClock, synthetic_block};
use framelet_core::contract::media::{self, MediaSubject};
use framelet_core::ports::{MediaPipelinePort, OutputTarget, PortError};
use framelet_core::{RecordingConfiguration, RecordingId, RecordingMode};
use framelet_media_wav::WavMediaPipeline;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// Pipeline plus a directory it writes to; the directory is removed on drop.
struct WavSubject {
    directory: PathBuf,
    files: u64,
    media: WavMediaPipeline,
}

impl WavSubject {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "framelet-wav-contract-{}-{}-{nonce}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).expect("directory");
        Self {
            directory,
            files: 0,
            media: WavMediaPipeline::new(Arc::new(FakeClock::default())),
        }
    }
}

impl Drop for WavSubject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

impl MediaSubject for WavSubject {
    fn media(&mut self) -> &mut dyn MediaPipelinePort {
        &mut self.media
    }

    fn target(&mut self) -> OutputTarget {
        self.files += 1;
        let path = self.directory.join(format!("candidate-{}", self.files));
        // Storage reserves the candidate before the pipeline opens it.
        fs::write(&path, b"").expect("candidate");
        OutputTarget::new(path).expect("target")
    }

    fn supports(&self, configuration: &RecordingConfiguration) -> bool {
        configuration.mode() == RecordingMode::Microphone
    }
}

fn microphone() -> RecordingConfiguration {
    RecordingConfiguration::new(RecordingMode::Microphone, false).expect("configuration")
}

#[test]
fn wav_pipeline_fulfils_the_media_contract() {
    media::run_all(WavSubject::new);
}

#[test]
fn closed_recording_is_a_complete_wav_file() {
    let mut subject = WavSubject::new();
    let target = subject.target();
    let mut prepared = subject
        .media
        .prepare(RecordingId::new(1), &microphone(), &target)
        .expect("prepare");
    let mut sink = prepared.sinks.take_audio().expect("sink");
    subject.media.start(&prepared.session).expect("start");
    let _ = sink.try_send(synthetic_block(0));
    drop(sink);
    subject.media.drain(&prepared.session).expect("drain");
    subject.media.close(&prepared.session).expect("close");
    let bytes = fs::read(target.as_path()).expect("read");
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(bytes.len(), 92 + 480 * 4);
    assert_eq!(bytes[88..92], 1920_u32.to_le_bytes());
}

#[test]
fn close_without_drain_yields_no_closed_output() {
    let mut subject = WavSubject::new();
    let target = subject.target();
    let prepared = subject
        .media
        .prepare(RecordingId::new(1), &microphone(), &target)
        .expect("prepare");
    subject.media.start(&prepared.session).expect("start");
    assert!(matches!(
        subject.media.close(&prepared.session),
        Err(PortError::InvalidInput(_))
    ));
    assert_eq!(subject.media.abort(&prepared.session), Ok(()));
}

#[test]
fn repeated_pause_or_resume_is_rejected() {
    let mut subject = WavSubject::new();
    let target = subject.target();
    let prepared = subject
        .media
        .prepare(RecordingId::new(1), &microphone(), &target)
        .expect("prepare");
    let session = &prepared.session;
    assert!(subject.media.pause(session).is_err(), "not started");
    subject.media.start(session).expect("start");
    assert!(subject.media.resume(session).is_err(), "not paused");
    subject.media.pause(session).expect("pause");
    assert!(subject.media.pause(session).is_err(), "already paused");
    subject.media.abort(session).expect("abort");
}

#[test]
fn target_must_be_an_existing_regular_file() {
    let mut subject = WavSubject::new();
    let missing = OutputTarget::new(subject.directory.join("missing")).expect("target");
    let directory = OutputTarget::new(subject.directory.clone()).expect("target");
    for target in [&missing, &directory] {
        assert!(
            subject
                .media
                .prepare(RecordingId::new(1), &microphone(), target)
                .is_err()
        );
    }
    assert!(!missing.as_path().exists());
}

#[cfg(unix)]
#[test]
fn symlinked_target_is_not_followed() {
    let mut subject = WavSubject::new();
    let secret = subject.directory.join("secret");
    fs::write(&secret, b"secret").expect("seed");
    let link = subject.directory.join("link");
    std::os::unix::fs::symlink(&secret, &link).expect("symlink");
    let target = OutputTarget::new(link).expect("target");
    assert!(
        subject
            .media
            .prepare(RecordingId::new(1), &microphone(), &target)
            .is_err()
    );
    assert_eq!(fs::read(&secret).expect("read"), b"secret");
}
