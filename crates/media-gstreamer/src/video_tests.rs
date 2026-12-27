#![forbid(unsafe_code)]
//! Records synthetic pictures and sound with the installed encoders, decodes
//! the finished file with GStreamer, and checks what is seen and heard when.
//! Time is a stand-in clock, so the expected moments are exact.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use framelet_capture_api::{AudioBlock, PixelFormat, VideoFrame, VideoFrameMetadata};
use framelet_core::composition::{BubbleCorner, BubbleSize, CameraBubble};
use framelet_core::contract::fakes::FakeClock;
use framelet_core::data_plane::{AudioDelivery, AudioSink, VideoSink};
use framelet_core::ports::{MediaPipelinePort, MediaSessionId, OutputTarget};
use framelet_core::{RecordingConfiguration, RecordingId, RecordingMode, SourceKind};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSink;

use super::*;
use crate::GStreamerMediaPipeline;
use crate::failure_tests::{Folder, format};

const RED: [u8; 3] = [0, 0, 220];
const GREEN: [u8; 3] = [0, 200, 0];
const BLUE: [u8; 3] = [220, 0, 0];
const STEP: u64 = 20;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn frame((width, height): (u32, u32), color: [u8; 3], at: u64) -> VideoFrame {
    let pixel = [color[0], color[1], color[2], 255];
    let metadata = VideoFrameMetadata {
        width,
        height,
        stride: width * 4,
        pixel_format: PixelFormat::Bgra8,
        timestamp: ms(at),
        sequence: at,
    };
    VideoFrame::new(metadata, pixel.repeat((width * height) as usize)).unwrap()
}

/// A recording that is driven in steps of 20 ms.
struct Shot {
    media: GStreamerMediaPipeline,
    session: MediaSessionId,
    screen: Option<VideoSink>,
    camera: Option<VideoSink>,
    microphone: Option<AudioSink>,
    clock: FakeClock,
    now: u64,
    path: PathBuf,
}

impl Shot {
    fn start(folder: &Path, format: VideoFormat, configuration: &RecordingConfiguration) -> Self {
        let clock = FakeClock::default();
        let mut media = GStreamerMediaPipeline {
            clock: Arc::new(clock.clone()),
            encoding: self::format().encoding(),
            video: Some(format),
            next_session: 1,
            sessions: std::collections::HashMap::new(),
        };
        let path = folder.join("candidate");
        fs::write(&path, b"").unwrap();
        let target = OutputTarget::new(path.clone()).unwrap();
        let mut prepared = media
            .prepare(RecordingId::new(1), configuration, &target)
            .unwrap();
        media.start(&prepared.session).unwrap();
        Self {
            media,
            session: prepared.session,
            screen: prepared.sinks.take_video(SourceKind::Screen),
            camera: prepared.sinks.take_video(SourceKind::Camera),
            microphone: prepared.sinks.take_audio(),
            clock,
            now: 0,
            path,
        }
    }

    /// Goes on by one step after the worker took everything sent so far.
    fn tick(&mut self) {
        let waiting = |shot: &Self| {
            [&shot.screen, &shot.camera]
                .into_iter()
                .flatten()
                .any(|sink| sink.monitor().stats().queued > 0)
                || shot
                    .microphone
                    .as_ref()
                    .is_some_and(|sink| sink.monitor().stats().queued > 8)
        };
        let started = Instant::now();
        while waiting(self) {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the worker hangs"
            );
            std::thread::sleep(ms(1));
        }
        // A source that sends nothing does not set the pace. The encoder needs
        // a moment to start.
        std::thread::sleep(ms(if self.now == 0 { 1000 } else { STEP }));
        self.now += STEP;
        self.clock.advance(ms(STEP));
    }

    fn screen(&mut self, size: (u32, u32), color: [u8; 3]) {
        let _ = self
            .screen
            .as_mut()
            .unwrap()
            .try_send(frame(size, color, self.now));
    }

    fn camera(&mut self, size: (u32, u32), color: [u8; 3]) {
        let _ = self
            .camera
            .as_mut()
            .unwrap()
            .try_send(frame(size, color, self.now));
    }

    /// A step of a loud square wave or of silence.
    fn sound(&mut self, loud: bool) {
        self.long_sound(loud, STEP);
    }

    fn long_sound(&mut self, loud: bool, length: u64) {
        let samples: Vec<f32> = (0..length * 48)
            .map(|index| match (loud, index / 24 % 2) {
                (false, _) => 0.0,
                (true, 0) => 0.5,
                (true, _) => -0.5,
            })
            .collect();
        let block = AudioBlock::new(48_000, 1, ms(self.now), None, samples).unwrap();
        assert_eq!(
            self.microphone.as_mut().unwrap().try_send(block),
            AudioDelivery::Accepted
        );
    }

    fn finish(mut self) -> PathBuf {
        self.screen = None;
        self.camera = None;
        self.microphone = None;
        self.media.drain(&self.session).unwrap();
        self.media.close(&self.session).unwrap();
        self.path
    }
}

/// A decoded recording.
struct Film {
    size: (u32, u32),
    /// Time in ms and pixels of every picture.
    pictures: Vec<(u64, Vec<u8>)>,
    /// Loudness of every 10 ms.
    sound: Vec<f32>,
}

impl Film {
    fn decode(path: &Path, with_sound: bool) -> Self {
        let sound = if with_sound {
            "decoder. ! queue max-size-time=0 max-size-bytes=0 max-size-buffers=0 ! audioconvert \
             ! audioresample ! audio/x-raw,format=F32LE,channels=1,rate=48000,layout=interleaved \
             ! appsink name=sound sync=false"
        } else {
            ""
        };
        let pipeline = gst::parse::launch(&format!(
            "filesrc name=file ! decodebin name=decoder decoder. \
             ! queue max-size-time=0 max-size-bytes=0 max-size-buffers=0 ! videoconvert \
             ! video/x-raw,format=BGRx ! appsink name=pictures sync=false {sound}"
        ))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let named = |name: &str| pipeline.by_name(name);
        named("file").unwrap().set_property("location", path);
        pipeline.set_state(gst::State::Playing).unwrap();
        let sink = |name: &str| named(name).unwrap().downcast::<AppSink>().unwrap();
        let mut film = Self {
            size: (0, 0),
            pictures: Vec::new(),
            sound: Vec::new(),
        };
        let pictures = sink("pictures");
        while let Some(sample) = pictures.try_pull_sample(gst::ClockTime::from_seconds(10)) {
            let caps = sample.caps().unwrap().structure(0).unwrap();
            let side = |name| u32::try_from(caps.get::<i32>(name).unwrap()).unwrap();
            film.size = (side("width"), side("height"));
            let buffer = sample.buffer().unwrap();
            let data = buffer.map_readable().unwrap().to_vec();
            film.pictures.push((buffer.pts().unwrap().mseconds(), data));
        }
        let error = pipeline
            .bus()
            .unwrap()
            .pop_filtered(&[gst::MessageType::Error]);
        assert!(
            pictures.is_eos(),
            "the file does not end after {} pictures: {error:?}",
            film.pictures.len()
        );
        if with_sound {
            let sink = sink("sound");
            let mut samples = Vec::new();
            while let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_seconds(10)) {
                let data = sample.buffer().unwrap().map_readable().unwrap().to_vec();
                samples.extend(data.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)));
            }
            film.sound = samples
                .chunks(480)
                .map(|part| {
                    part.iter()
                        .fold(0.0, |peak: f32, value| peak.max(value.abs()))
                })
                .collect();
        }
        pipeline.set_state(gst::State::Null).unwrap();
        film
    }

    fn pixel(&self, index: usize, x: u32, y: u32) -> [u8; 3] {
        let start = ((y * self.size.0 + x) * 4) as usize;
        self.pictures[index].1[start..start + 3].try_into().unwrap()
    }

    /// The colour at `x`, `y` over time as (first ms, colour).
    fn colors(&self, x: u32, y: u32) -> Vec<(u64, [u8; 3])> {
        let mut result: Vec<(u64, [u8; 3])> = Vec::new();
        for index in 0..self.pictures.len() {
            let color = nearest(self.pixel(index, x, y));
            if result.last().is_none_or(|(_, last)| *last != color) {
                result.push((self.pictures[index].0, color));
            }
        }
        result
    }

    /// First 10 ms piece from `from` ms on that is loud (or quiet).
    fn sound_changes(&self, from: u64, loud: bool) -> u64 {
        let start = (from / 10) as usize;
        let found = self.sound[start..]
            .iter()
            .position(|peak| (*peak > 0.2) == loud);
        from + 10 * found.unwrap() as u64
    }

    /// Thirty pictures per second without a gap, `length` ms long.
    fn assert_even(&self, length: u64) {
        assert_near("length", self.pictures.len() as u64 * 100 / 3, length);
        for (index, (time, _)) in self.pictures.iter().enumerate() {
            assert!(
                time.abs_diff(index as u64 * 100 / 3) <= 1,
                "{index}: {time}"
            );
        }
    }
}

/// Compression changes colours slightly.
fn nearest(pixel: [u8; 3]) -> [u8; 3] {
    let near = |color: &[u8; 3]| color.iter().zip(pixel).all(|(a, b)| a.abs_diff(b) < 40);
    [RED, GREEN, BLUE, [0; 3]]
        .into_iter()
        .find(near)
        .unwrap_or_else(|| panic!("unexpected colour {pixel:?}"))
}

fn assert_near(what: &str, actual: u64, expected: u64) {
    assert!(
        actual.abs_diff(expected) <= 40,
        "{what}: {actual} ms instead of {expected} ms"
    );
}

/// One recording at a time, as in the application. Several at once compete for
/// the graphics card, and their pictures are then rightly skipped.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static RECORDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    RECORDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Runs `test` with every format this computer can encode.
fn with_formats(test: impl Fn(VideoFormat)) {
    let _alone = alone();
    gst::init().unwrap();
    let mut tested = 0;
    for format in VideoFormat::PREFERENCE {
        if VideoFormat::choose(
            |name| gst::ElementFactory::find(name).is_some(),
            |candidate| candidate == format,
        )
        .is_some()
        {
            test(format);
            tested += 1;
        }
    }
    assert!(tested > 0);
}

fn configuration(mode: RecordingMode, microphone: bool) -> RecordingConfiguration {
    RecordingConfiguration::new(mode, microphone).unwrap()
}

const SCREEN: (u32, u32) = (640, 360);

#[test]
fn picture_and_sound_stay_together_and_a_pause_leaves_no_trace() {
    with_formats(|format| {
        let folder = Folder::new();
        let mut shot = Shot::start(
            &folder.0,
            format,
            &configuration(RecordingMode::Screen, true),
        );
        // The microphone starts 200 ms after the screen: that is T0.
        // Red and quiet, at 1000 green and loud, paused from 2000 to 3000
        // while blue is shown, green again and quiet, until 4000.
        for now in (0..4000).step_by(STEP as usize) {
            if now == 2000 {
                shot.media.pause(&shot.session).unwrap();
            }
            if now == 3000 {
                shot.media.resume(&shot.session).unwrap();
            }
            shot.screen(
                SCREEN,
                match now {
                    0..1000 => RED,
                    2000..3000 => BLUE,
                    _ => GREEN,
                },
            );
            if now >= 200 {
                shot.sound((1000..3000).contains(&now));
            }
            shot.tick();
        }
        let film = Film::decode(&shot.finish(), true);
        assert_eq!(film.size, SCREEN);
        film.assert_even(2800);
        let colors = film.colors(320, 180);
        assert_eq!(
            colors.iter().map(|(_, color)| *color).collect::<Vec<_>>(),
            [RED, GREEN],
            "{format:?}: nothing of the pause is visible"
        );
        assert_near("green", colors[1].0, 800);
        assert_near("loud", film.sound_changes(100, true), 800);
        assert_near("quiet", film.sound_changes(900, false), 1800);
        assert_near("sound", film.sound.len() as u64 * 10, 2800);
    });
}

#[test]
fn the_camera_covers_its_corner_of_the_screen() {
    with_formats(|format| {
        let folder = Folder::new();
        let bubble = CameraBubble {
            corner: BubbleCorner::TopRight,
            size: BubbleSize::Large,
        };
        let configuration =
            configuration(RecordingMode::ScreenAndWebcam, false).with_camera_bubble(bubble);
        let mut shot = Shot::start(&folder.0, format, &configuration);
        // The screen never changes, so it sends a single picture.
        shot.screen(SCREEN, GREEN);
        for now in (0..1000).step_by(STEP as usize) {
            shot.camera((320, 240), if now < 500 { RED } else { BLUE });
            shot.tick();
        }
        let film = Film::decode(&shot.finish(), false);
        film.assert_even(1000);
        let area = bubble.area(
            PictureSize::new(640, 360).unwrap(),
            PictureSize::new(320, 240).unwrap(),
        );
        let (left, top) = (area.left, area.top);
        let (right, bottom) = (left + area.size.width(), top + area.size.height());
        for (x, y) in [(left + 4, top + 4), (right - 4, bottom - 4)] {
            let colors = film.colors(x, y);
            assert_eq!(colors[0], (0, RED));
            assert_eq!(colors[1].1, BLUE);
            assert_near("blue", colors[1].0, 500);
            assert_eq!(colors.len(), 2);
        }
        for (x, y) in [(left - 8, top + 4), (right - 4, bottom + 8), (10, 350)] {
            assert_eq!(film.colors(x, y), [(0, GREEN)]);
        }
    });
}

#[test]
fn an_odd_camera_picture_is_padded_and_a_lost_microphone_does_not_end_it() {
    with_formats(|format| {
        let folder = Folder::new();
        let mut shot = Shot::start(
            &folder.0,
            format,
            &configuration(RecordingMode::Webcam, true),
        );
        for now in (0..1500).step_by(STEP as usize) {
            shot.camera((321, 241), RED);
            if now < 700 {
                shot.sound(true);
            } else if let Some(microphone) = shot.microphone.take() {
                microphone.report_source_lost();
            }
            shot.tick();
        }
        let film = Film::decode(&shot.finish(), true);
        assert_eq!(film.size, (322, 242));
        film.assert_even(1500);
        assert_eq!(film.colors(160, 120), [(0, RED)]);
        assert_near("sound", film.sound.len() as u64 * 10, 700);
    });
}

#[test]
fn a_window_that_changes_its_size_stays_complete() {
    with_formats(|format| {
        let folder = Folder::new();
        let mut shot = Shot::start(
            &folder.0,
            format,
            &configuration(RecordingMode::Screen, false),
        );
        for now in (0..1000).step_by(STEP as usize) {
            // Half as wide: black bars on both sides.
            shot.screen(if now < 500 { SCREEN } else { (320, 360) }, RED);
            shot.tick();
        }
        let film = Film::decode(&shot.finish(), false);
        assert_eq!(film.size, SCREEN);
        assert_eq!(film.colors(320, 180), [(0, RED)]);
        let colors = film.colors(60, 180);
        assert_eq!(colors[1].1, [0; 3]);
        assert_near("bars", colors[1].0, 500);
    });
}

/// A still picture from a pause is shown afterwards if it is what the screen
/// still looks like, and only then.
#[test]
fn a_screen_that_changed_during_a_pause_is_current_afterwards() {
    with_formats(|format| {
        let folder = Folder::new();
        let mut shot = Shot::start(
            &folder.0,
            format,
            &configuration(RecordingMode::Screen, false),
        );
        shot.screen(SCREEN, RED);
        for now in (0..1500).step_by(STEP as usize) {
            match now {
                500 => shot.media.pause(&shot.session).unwrap(),
                700 => shot.screen(SCREEN, BLUE),
                800 => shot.screen(SCREEN, GREEN),
                1000 => shot.media.resume(&shot.session).unwrap(),
                _ => {}
            }
            shot.tick();
        }
        let film = Film::decode(&shot.finish(), false);
        film.assert_even(1000);
        let colors = film.colors(320, 180);
        assert_eq!(colors.len(), 2);
        assert_eq!((colors[0].1, colors[1].1), (RED, GREEN));
        assert_near("green", colors[1].0, 500);
    });
}

#[test]
fn a_recording_stopped_at_once_has_a_picture_and_a_smallest_size() {
    with_formats(|format| {
        let folder = Folder::new();
        let mut shot = Shot::start(
            &folder.0,
            format,
            &configuration(RecordingMode::Screen, false),
        );
        shot.screen((3, 2), GREEN);
        let film = Film::decode(&shot.finish(), false);
        assert_eq!(film.pictures.len(), 1);
        assert_eq!(film.size, (SMALLEST_SIDE, SMALLEST_SIDE));
        assert_eq!(film.colors(80, 80), [(0, GREEN)]);
    });
}

/// The first picture falls into a long block of sound, which is left out. What
/// follows must not move ahead of the picture.
#[test]
fn sound_waits_for_a_picture_that_comes_later() {
    with_formats(|format| {
        let folder = Folder::new();
        let mut shot = Shot::start(
            &folder.0,
            format,
            &configuration(RecordingMode::Screen, true),
        );
        for now in (0..2000).step_by(STEP as usize) {
            if now % 200 == 0 {
                shot.long_sound(now < 1000, 200);
            }
            if now >= 40 {
                shot.screen(SCREEN, if now < 1000 { RED } else { GREEN });
            }
            shot.tick();
        }
        let film = Film::decode(&shot.finish(), true);
        assert_near("first sound", film.sound_changes(0, true), 160);
        assert_near("end of the sound", film.sound_changes(300, false), 960);
        let colors = film.colors(10, 10);
        assert_near("change of the picture", colors[1].0, 960);
    });
}

#[test]
fn without_a_picture_nothing_is_recorded() {
    let folder = Folder::new();
    gst::init().unwrap();
    let mut shot = Shot::start(
        &folder.0,
        VideoFormat::installed().unwrap(),
        &configuration(RecordingMode::Screen, false),
    );
    shot.screen = None;
    assert_eq!(
        shot.media.drain(&shot.session),
        Err(PortError::EncoderFailed("no picture was received".into()))
    );
}

#[test]
fn a_silent_microphone_fails_instead_of_waiting_forever() {
    let folder = Folder::new();
    gst::init().unwrap();
    let mut shot = Shot::start(
        &folder.0,
        VideoFormat::installed().unwrap(),
        &configuration(RecordingMode::Screen, true),
    );
    shot.screen(SCREEN, GREEN);
    std::thread::sleep(MICROPHONE_START + Duration::from_millis(500));
    shot.screen = None;
    assert_eq!(
        shot.media.drain(&shot.session),
        Err(PortError::EncoderFailed(
            "the microphone delivers no sound".into()
        ))
    );
}
