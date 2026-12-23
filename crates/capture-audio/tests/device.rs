#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)] // test helpers
//! Opt-in check against the audio devices of this machine.
//!
//! Records two seconds from a microphone, so it runs only on request:
//! `FRAMELET_MICROPHONE_TEST=<part of a device name>`; `any` takes the first.
//! Without the variable the test reports that it was skipped. Captured audio
//! is neither stored nor printed.

use std::sync::Arc;
use std::time::{Duration, Instant};

use framelet_capture_audio::MicrophoneCapture;
use framelet_core::data_plane::{Received, StreamEnd, audio_channel};
use framelet_core::ports::{MicrophoneCapturePort, MonotonicClock, SelectedSource};

struct Clock(Instant);

impl MonotonicClock for Clock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[test]
fn records_from_a_device_without_loss() {
    let Ok(wanted) = std::env::var("FRAMELET_MICROPHONE_TEST") else {
        eprintln!("skipped: FRAMELET_MICROPHONE_TEST is not set");
        return;
    };
    let mut port = MicrophoneCapture::new(Arc::new(Clock(Instant::now())));
    let sources = port.list_sources().expect("list microphones");
    for source in &sources {
        println!("microphone: {} [{}]", source.name, source.id.as_str());
    }
    let chosen = sources
        .iter()
        .find(|source| wanted == "any" || source.name.contains(&wanted))
        .expect("no matching microphone");
    let source = SelectedSource {
        id: chosen.id.clone(),
        display_name: chosen.name.clone(),
    };
    let (sink, mut stream) = audio_channel(1024).expect("channel");
    let session = port.start(&source, sink).expect("start");
    std::thread::sleep(Duration::from_secs(2));
    port.stop(&session).expect("stop");

    let mut frames = 0_u64;
    let mut span = None;
    let mut layout = None;
    let end = loop {
        match stream.try_recv() {
            Received::Item(packet) => {
                let block = packet.block;
                frames += block.frame_count() as u64;
                layout = Some((block.sample_rate, block.channels));
                let first = span.map_or(block.timestamp, |(first, _)| first);
                span = Some((first, block.timestamp));
            }
            Received::Ended(end) => break end,
            Received::Empty => panic!("stream did not end after stop"),
        }
    };
    let (rate, channels) = layout.expect("no audio received");
    let (first, last) = span.expect("no audio received");
    let seconds = frames as f64 / f64::from(rate);
    println!(
        "{rate} Hz, {channels} channel(s), {frames} frames = {seconds:.3} s, timestamps span {:.3} s",
        (last - first).as_secs_f64()
    );
    assert_eq!(end, StreamEnd::Stopped);
    assert_eq!(stream.stats().lost_audio_frames, 0);
    assert!((1.0..2.5).contains(&seconds), "{seconds} s in two seconds");
}
