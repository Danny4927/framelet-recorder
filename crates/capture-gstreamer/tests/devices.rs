#![forbid(unsafe_code)]
//! Opens the real screen, windows, and camera of this computer. Needs a
//! desktop and a camera, so it runs only on request:
//!
//! ```sh
//! cargo test -p framelet-capture-gstreamer --test devices -- --ignored --nocapture
//! ```
//!
//! Prints sizes and rates only, never contents or titles.

use std::sync::Arc;
use std::time::{Duration, Instant};

use framelet_capture_gstreamer::{Cameras, ScreenCapture};
use framelet_core::composition::PictureSize;
use framelet_core::data_plane::{Received, VideoStream, video_channel};
use framelet_core::ports::{
    CameraCapturePort, CaptureSessionId, MonotonicClock, PortError, ScreenCapturePort,
    SelectedSource,
};

struct Clock(Instant);

impl MonotonicClock for Clock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// Counts pictures for two seconds and checks their times.
fn watch(name: &str, clock: &Clock, stream: &mut VideoStream) {
    let start = Instant::now();
    let mut count = 0_u32;
    let mut size = (0, 0);
    let mut previous = Duration::ZERO;
    let mut largest_gap = Duration::ZERO;
    let mut oldest = Duration::ZERO;
    while start.elapsed() < Duration::from_secs(2) {
        if let Received::Item(frame) = stream.recv_timeout(Duration::from_millis(100)) {
            size = (frame.metadata.width, frame.metadata.height);
            assert!(frame.metadata.timestamp >= previous);
            if count > 0 {
                largest_gap = largest_gap.max(frame.metadata.timestamp - previous);
                oldest = oldest.max(clock.now().saturating_sub(frame.metadata.timestamp));
            }
            previous = frame.metadata.timestamp;
            count += 1;
        }
    }
    println!(
        "{name}: {count} pictures in 2 s, {size:?}, largest gap {largest_gap:?}, oldest {oldest:?}, {:?}",
        stream.stats()
    );
    assert!(count > 0);
}

#[test]
#[ignore = "needs a desktop and a camera"]
fn real_sources_deliver_pictures() {
    let clock = Arc::new(Clock(Instant::now()));
    let limit = PictureSize::new(1280, 720).unwrap();
    let mut screens = ScreenCapture::new(clock.clone(), limit);
    assert_eq!(
        screens.list_sources(),
        Err(PortError::CaptureFailed("GStreamer is not running".into())),
        "nothing works before GStreamer was started under the plugin rules"
    );
    gstreamer::init().unwrap();
    let listed = Instant::now();
    let sources = screens.list_sources().unwrap();
    println!(
        "{} screens and windows in {:?}",
        sources.len(),
        listed.elapsed()
    );
    let mut session: Option<CaptureSessionId> = None;
    // The first screen and up to two windows.
    let windows = sources.iter().skip(1).take(2);
    for (index, source) in sources.iter().take(1).chain(windows).enumerate() {
        let selected = SelectedSource {
            id: source.id.clone(),
            display_name: source.name.clone(),
        };
        let (sink, mut stream) = video_channel(8).unwrap();
        let opened = Instant::now();
        let id = screens.start(&selected, sink).unwrap();
        println!("opened in {:?}", opened.elapsed());
        watch(&format!("screen source {index}"), &clock, &mut stream);
        let stopped = Instant::now();
        screens.stop(&id).unwrap();
        println!("stopped in {:?}", stopped.elapsed());
        assert_ne!(session.replace(id.clone()), Some(id));
    }

    let mut cameras = Cameras::new(clock.clone());
    let listed = Instant::now();
    let sources = cameras.list_sources().unwrap();
    println!("{} cameras in {:?}", sources.len(), listed.elapsed());
    for source in sources {
        let selected = SelectedSource {
            id: source.id,
            display_name: source.name,
        };
        let (sink, mut stream) = video_channel(8).unwrap();
        let opened = Instant::now();
        let id = cameras.start(&selected, sink).unwrap();
        println!("opened in {:?}", opened.elapsed());
        watch("camera", &clock, &mut stream);
        cameras.stop(&id).unwrap();
    }
}
