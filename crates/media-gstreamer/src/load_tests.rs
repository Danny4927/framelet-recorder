#![forbid(unsafe_code)]
//! Roadmap D-4: an encoder that cannot keep up costs neither unbounded memory
//! nor control over the recording. `identity` slows the encoder down.

use std::time::{Duration, Instant};

use framelet_capture_api::AudioBlock;
use framelet_core::data_plane::{AudioDelivery, StreamMonitor};
use framelet_core::ports::MonotonicClock;
use framelet_core::{
    ApplicationError, RecordingApplication, RecordingState, RecordingUseCases, Recoverability,
};

use super::MAX_AUDIO_QUEUE_CAPACITY;
use crate::MicrophoneFormat;
use crate::failure_tests::{Folder, ID, Take, files, format, playable_seconds};

const FRAMES_PER_BLOCK: u64 = 480;

/// Encoder that needs this long for every 10 ms block.
macro_rules! slow_encoder {
    ($microseconds:literal) => {
        match format() {
            MicrophoneFormat::M4a => concat!(
                "identity sleep-time=",
                $microseconds,
                " ! mfaacenc ! aacparse ! mp4mux fragment-duration=1000"
            ),
            MicrophoneFormat::WebmOpus => {
                concat!(
                    "identity sleep-time=",
                    $microseconds,
                    " ! opusenc ! webmmux"
                )
            }
        }
    };
}

fn monitor(take: &Take) -> StreamMonitor {
    take.microphone.with_sink(|sink| sink.monitor()).unwrap()
}

/// Offers blocks without ever waiting for the pipeline, like a microphone
/// does, and returns how many were rejected.
fn flood(take: &Take, blocks: u64) -> u64 {
    let mut rejected = 0;
    for _ in 0..blocks {
        let block = AudioBlock::new(48_000, 1, take.clock.now(), None, vec![0.25; 480]).unwrap();
        take.clock.advance(Duration::from_millis(10));
        let (delivery, queued) = take
            .microphone
            .with_sink(|sink| (sink.try_send(block), sink.monitor().stats().queued))
            .unwrap();
        assert!(queued <= MAX_AUDIO_QUEUE_CAPACITY);
        match delivery {
            AudioDelivery::Accepted => {}
            AudioDelivery::Discontinuity { .. } => rejected += 1,
            AudioDelivery::Closed => panic!("the pipeline gave up"),
        }
    }
    rejected
}

fn timed<T>(limit: Duration, action: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = action();
    let elapsed = started.elapsed();
    assert!(elapsed < limit, "{elapsed:?} instead of {limit:?}");
    result
}

#[test]
fn repeated_overload_is_bounded_and_every_lost_block_is_reported() {
    const ROUNDS: u64 = 3;
    const BLOCKS: u64 = 1_500;
    let folder = Folder::new();
    let mut take = Take::start(&folder.0, slow_encoder!("1000"));
    let monitor = monitor(&take);
    let mut rejected = 0;
    for _ in 0..ROUNDS {
        let lost = flood(&take, BLOCKS);
        assert!(lost > 0, "the load must exceed what the encoder can take");
        rejected += lost;
        while monitor.stats().queued > 100 {
            assert!(!monitor.stats().consumer_closed);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let state = timed(Duration::from_secs(20), || take.application.stop(ID));
    assert_eq!(state, Ok(RecordingState::Completed));

    let stats = monitor.stats();
    println!("high water {} of {}", stats.high_water, stats.capacity);
    assert_eq!(stats.capacity, MAX_AUDIO_QUEUE_CAPACITY);
    assert_eq!(stats.high_water, stats.capacity);
    assert_eq!(stats.dropped, rejected);
    assert_eq!(stats.accepted + rejected, ROUNDS * BLOCKS);
    let session = take.application.session(ID).unwrap();
    let loss = session.audio_loss().expect("the user must be told");
    assert_eq!(loss.lost_frames, rejected * FRAMES_PER_BLOCK);
    assert!(loss.discontinuities >= ROUNDS);
    assert!(session.is_degraded());

    // The lost audio is silent; the recording keeps its full length.
    let published = files(&folder.0);
    assert_eq!(published.len(), 1);
    let seconds = playable_seconds(&published[0]);
    assert!((seconds - 45.0).abs() < 0.2, "{seconds} s");
}

/// A third of real time: what waits at stop would need half a minute.
fn overloaded(folder: &Folder) -> Take {
    let take = Take::start(&folder.0, slow_encoder!("30000"));
    assert!(flood(&take, 1_500) > 0);
    take
}

fn command(
    take: &mut Take,
    step: fn(&mut RecordingApplication) -> Result<RecordingState, ApplicationError>,
) {
    timed(Duration::from_secs(1), || step(&mut take.application)).unwrap();
}

#[test]
fn stop_ends_in_time_although_the_encoder_is_too_slow() {
    let folder = Folder::new();
    let mut take = overloaded(&folder);
    command(&mut take, |application| application.pause(ID));
    take.clock.advance(Duration::from_secs(1));
    command(&mut take, |application| application.resume(ID));

    let error = timed(Duration::from_secs(20), || take.application.stop(ID)).unwrap_err();
    assert!(
        matches!(
            &error,
            ApplicationError::CapabilityFailed { failure, .. }
                if matches!(failure.error, super::PortError::PipelineOverrun { .. })
        ),
        "{error:?}"
    );
    let (file, recoverability) = take.assert_failed(&error);
    assert_eq!(recoverability, Recoverability::Possible);
    let seconds = playable_seconds(&file);
    assert!(seconds > 1.0, "{seconds} s");
}

#[test]
fn discard_does_not_wait_for_a_slow_encoder() {
    let folder = Folder::new();
    let mut take = overloaded(&folder);
    let state = timed(Duration::from_secs(2), || take.application.cancel(ID));
    assert_eq!(state, Ok(RecordingState::Cancelled));
    assert!(files(&folder.0).is_empty());
}
