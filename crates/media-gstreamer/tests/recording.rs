#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)] // test helpers
//! Shared `MediaPipelinePort` contract (ADR-0021) and inspection of synthetic
//! recordings (roadmap D-2) with real GStreamer and real files.

mod support;

use std::f32::consts::TAU;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use framelet_capture_api::{AudioBlock, AudioSamples};
use framelet_core::contract::fakes::FakeClock;
use framelet_core::contract::media::{self, MediaSubject};
use framelet_core::data_plane::{AudioDelivery, AudioSink};
use framelet_core::ports::{
    MediaPipelinePort, MediaSessionId, MonotonicClock, OutputTarget, PortError,
};
use framelet_core::{RecordingConfiguration, RecordingId, RecordingMode};
use framelet_media_gstreamer::{GStreamerMediaPipeline, MediaRuntime, MicrophoneFormat};
use support::{
    declared_duration, decode, in_prepared_process, prepared, probe, without_system_encoder,
};

/// Encoded files may start or end with a little padding of the codec.
const PADDING: f64 = 0.06;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

struct Subject {
    folder: PathBuf,
    media: GStreamerMediaPipeline,
}

impl Subject {
    fn new(runtime: MediaRuntime, folder: &Path) -> Self {
        Self::with_clock(runtime, folder, FakeClock::default())
    }

    fn with_clock(runtime: MediaRuntime, folder: &Path, clock: FakeClock) -> Self {
        Self {
            folder: folder.to_path_buf(),
            media: GStreamerMediaPipeline::new(Arc::new(clock), runtime),
        }
    }
}

impl MediaSubject for Subject {
    fn media(&mut self) -> &mut dyn MediaPipelinePort {
        &mut self.media
    }

    fn target(&mut self) -> OutputTarget {
        static FILES: AtomicU64 = AtomicU64::new(0);
        let number = FILES.fetch_add(1, Ordering::Relaxed);
        let path = self.folder.join(format!("candidate-{number}"));
        // Storage reserves the candidate before the pipeline opens it.
        fs::write(&path, b"").unwrap();
        OutputTarget::new(path).unwrap()
    }

    fn supports(&self, configuration: &RecordingConfiguration) -> bool {
        configuration.mode() == RecordingMode::Microphone
    }
}

fn microphone() -> RecordingConfiguration {
    RecordingConfiguration::new(RecordingMode::Microphone, false).unwrap()
}

/// A running recording that is fed with a 440 Hz tone.
struct Take {
    subject: Subject,
    clock: FakeClock,
    session: MediaSessionId,
    sink: AudioSink,
    target: PathBuf,
}

const BLOCK_MS: u64 = 10;

/// Ten milliseconds of the tone, captured at `start` ms.
fn tone(start: u64, rate: u32, channels: u16, integers: bool) -> AudioBlock {
    let first = start * u64::from(rate) / 1000;
    let last = (start + BLOCK_MS) * u64::from(rate) / 1000;
    let samples: Vec<f32> = (first..last)
        .flat_map(|frame| {
            let value = 0.5 * (TAU * 440.0 * frame as f32 / rate as f32).sin();
            std::iter::repeat_n(value, usize::from(channels))
        })
        .collect();
    let samples = if integers {
        AudioSamples::I16(samples.iter().map(|s| (s * 32_767.0) as i16).collect())
    } else {
        AudioSamples::F32(samples)
    };
    AudioBlock::new(rate, channels, ms(start), None, samples).unwrap()
}

impl Take {
    fn start(runtime: MediaRuntime, folder: &Path) -> Self {
        let clock = FakeClock::default();
        let mut subject = Subject::with_clock(runtime, folder, clock.clone());
        let target = subject.target();
        let mut prepared = subject
            .media
            .prepare(RecordingId::new(1), &microphone(), &target)
            .unwrap();
        subject.media.start(&prepared.session).unwrap();
        Self {
            sink: prepared.sinks.take_audio().unwrap(),
            session: prepared.session,
            target: target.as_path().to_path_buf(),
            subject,
            clock,
        }
    }

    /// Advances the clock to `at` ms after the start.
    fn clock_at(&self, at: u64) {
        self.clock.advance(ms(at).saturating_sub(self.clock.now()));
    }

    /// Sends the tone from `from` to `to`, never faster than it is encoded.
    fn play(&mut self, from: u64, to: u64, rate: u32, channels: u16, integers: bool) {
        for start in (from..to).step_by(BLOCK_MS as usize) {
            self.clock_at(start + BLOCK_MS);
            while self.sink.monitor().stats().queued > 100 {
                std::thread::sleep(ms(1));
            }
            assert_eq!(
                self.sink.try_send(tone(start, rate, channels, integers)),
                AudioDelivery::Accepted
            );
        }
    }

    fn stop(mut self) -> Result<PathBuf, PortError> {
        drop(self.sink);
        let drained = self.subject.media.drain(&self.session);
        let closed = self.subject.media.close(&self.session);
        drained?;
        closed.map(|_| self.target)
    }
}

/// Loudness of the part from `from` to `to` ms.
fn level(samples: &[f32], from: usize, to: usize) -> f32 {
    let part = &samples[from * 48..to * 48];
    (part.iter().map(|sample| sample * sample).sum::<f32>() / part.len() as f32).sqrt()
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= PADDING,
        "{actual} s instead of {expected} s"
    );
}

fn assert_format(file: &Path, format: MicrophoneFormat, channels: u16) {
    let (container, codec) = match format {
        MicrophoneFormat::M4a => ("mov,mp4,m4a,3gp,3g2,mj2", "aac"),
        MicrophoneFormat::WebmOpus => ("matroska,webm", "opus"),
    };
    let mut found = probe(file);
    found.sort();
    let mut expected = [
        format!("channels={channels}"),
        format!("codec_name={codec}"),
        "codec_type=audio".into(),
        format!("format_name={container}"),
        "nb_streams=1".into(),
        "sample_rate=48000".into(),
    ];
    expected.sort();
    assert_eq!(found, expected);
}

#[test]
fn gstreamer_pipeline_fulfils_the_media_contract() {
    in_prepared_process(
        "gstreamer_pipeline_fulfils_the_media_contract",
        |runtime, folder| media::run_all(|| Subject::new(runtime, folder)),
    );
}

/// D-2: container, codec, duration, and stream count, for every kind of input
/// a microphone may deliver.
#[test]
fn recording_is_well_formed_for_every_input_layout() {
    in_prepared_process(
        "recording_is_well_formed_for_every_input_layout",
        |runtime, folder| {
            let format = runtime.microphone_format();
            assert_eq!(
                format,
                if cfg!(windows) {
                    MicrophoneFormat::M4a
                } else {
                    MicrophoneFormat::WebmOpus
                }
            );
            for (rate, channels, integers) in [
                (48_000, 2, false),
                (44_100, 1, true),
                (96_000, 2, false),
                (16_000, 1, false),
                (48_000, 8, false),
            ] {
                let mut take = Take::start(runtime, folder);
                take.play(0, 3000, rate, channels, integers);
                let file = take.stop().unwrap();
                assert_format(&file, format, if channels == 2 { 2 } else { 1 });
                assert_close(declared_duration(&file), 3.0);
                let samples = decode(&file);
                assert_close(samples.len() as f64 / 48_000.0, 3.0);
                let level = level(&samples, 100, 2900);
                assert!(
                    (0.3..0.4).contains(&level),
                    "{rate} Hz, {channels} channels: level {level}"
                );
            }
        },
    );
}

/// C-2 and REQ-FLOW-03 in the target format: the pause is absent, the marked
/// loss is silence of the same length.
#[test]
fn pause_is_removed_and_loss_is_silent() {
    in_prepared_process("pause_is_removed_and_loss_is_silent", |runtime, folder| {
        let mut take = Take::start(runtime, folder);
        take.play(0, 1000, 48_000, 1, false);
        take.subject.media.pause(&take.session).unwrap();
        take.play(1000, 3000, 48_000, 1, false);
        take.subject.media.resume(&take.session).unwrap();
        take.play(3000, 4000, 48_000, 1, false);
        take.sink.report_lost_frames(48_000);
        take.play(5000, 6000, 48_000, 1, false);
        take.sink.report_lost_frames(24_000);
        take.clock_at(6500);
        let samples = decode(&take.stop().unwrap());

        // 1 s, pause, 1 s, 1 s lost, 1 s, 0.5 s lost at the end.
        assert_close(samples.len() as f64 / 48_000.0, 4.5);
        for (from, to, audible) in [
            (50, 1950, true),
            (2050, 2950, false),
            (3050, 3950, true),
            (4050, 4400, false),
        ] {
            let level = level(&samples, from, to);
            assert!(
                if audible { level > 0.3 } else { level < 0.01 },
                "{from} to {to} ms: level {level}"
            );
        }
    });
}

/// Regression: the time a microphone needed to open was silence at the start.
#[test]
fn a_slow_microphone_leaves_no_silence_at_the_start() {
    in_prepared_process(
        "a_slow_microphone_leaves_no_silence_at_the_start",
        |runtime, folder| {
            let mut take = Take::start(runtime, folder);
            take.play(3000, 5000, 48_000, 1, false);
            let samples = decode(&take.stop().unwrap());
            assert_close(samples.len() as f64 / 48_000.0, 2.0);
            let level = level(&samples, 100, 500);
            assert!(level > 0.3, "level {level}");
        },
    );
}

/// Without the system's AAC encoder, as on Windows N, WebM is written.
#[test]
fn webm_is_the_fallback_without_a_system_encoder() {
    without_system_encoder(
        "webm_is_the_fallback_without_a_system_encoder",
        |runtime, folder| {
            assert_eq!(runtime.microphone_format(), MicrophoneFormat::WebmOpus);
            let mut take = Take::start(runtime, folder);
            take.play(0, 1000, 48_000, 2, false);
            let file = take.stop().unwrap();
            assert_format(&file, MicrophoneFormat::WebmOpus, 2);
            assert_close(declared_duration(&file), 1.0);
        },
    );
}

/// ADR-0031 decision 6: a recording whose process is killed keeps everything
/// but about the last second.
#[test]
fn a_killed_recording_stays_readable() {
    const NAME: &str = "a_killed_recording_stays_readable";
    const VICTIM: &str = "FRAMELET_TEST_VICTIM";
    in_prepared_process(NAME, |runtime, folder| {
        if std::env::var_os(VICTIM).is_some() {
            let mut take = Take::start(runtime, folder);
            take.play(0, 10_000, 48_000, 2, false);
            while take.sink.monitor().stats().queued > 0 {
                std::thread::sleep(ms(1));
            }
            // The encoder has at most the last second in its own queue.
            std::thread::sleep(ms(1000));
            println!("\nrecorded {}", take.target.display());
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let work = folder.join("victim");
        fs::create_dir_all(&work).unwrap();
        fs::rename(folder.join("plugins"), work.join("plugins")).unwrap();
        let mut victim = prepared(NAME, &work)
            .env(VICTIM, "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let file = BufReader::new(victim.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .find_map(|line| line.strip_prefix("recorded ").map(PathBuf::from));
        victim.kill().unwrap();
        victim.wait().unwrap();
        let seconds = decode(&file.unwrap()).len() as f64 / 48_000.0;
        assert!((8.0..=10.1).contains(&seconds), "{seconds} s of 10 s");
    });
}

/// The input fails, not the encoder: the error is reported and the audio
/// before it stays playable for recovery.
#[test]
fn unmarked_loss_fails_and_keeps_a_playable_candidate() {
    in_prepared_process(
        "unmarked_loss_fails_and_keeps_a_playable_candidate",
        |runtime, folder| {
            let mut take = Take::start(runtime, folder);
            take.play(0, 1000, 48_000, 1, false);
            take.play(3000, 3010, 48_000, 1, false);
            let target = take.target.clone();
            assert_eq!(
                take.stop().unwrap_err(),
                PortError::PipelineOverrun { lost_frames: 0 }
            );
            assert_close(declared_duration(&target), 1.0);
        },
    );
}

#[test]
fn a_recording_without_audio_fails() {
    in_prepared_process("a_recording_without_audio_fails", |runtime, folder| {
        let take = Take::start(runtime, folder);
        assert_eq!(
            take.stop().unwrap_err(),
            PortError::EncoderFailed("no audio was received".into())
        );
    });
}

#[test]
fn target_must_be_an_existing_regular_file() {
    in_prepared_process(
        "target_must_be_an_existing_regular_file",
        |runtime, folder| {
            let mut subject = Subject::new(runtime, folder);
            let secret = folder.join("secret");
            fs::write(&secret, b"secret").unwrap();
            let mut paths = vec![folder.join("missing"), folder.to_path_buf()];
            #[cfg(unix)]
            {
                let link = folder.join("link");
                std::os::unix::fs::symlink(&secret, &link).unwrap();
                paths.push(link);
            }
            paths.retain(|path| {
                let target = OutputTarget::new(path.clone()).unwrap();
                subject
                    .media
                    .prepare(RecordingId::new(1), &microphone(), &target)
                    .is_ok()
            });
            assert_eq!(paths, Vec::<PathBuf>::new());
            assert!(!folder.join("missing").exists());
            assert_eq!(fs::read(&secret).unwrap(), b"secret");
        },
    );
}

/// A full disk ends the recording at once, with the reason, and releases the
/// producer.
#[cfg(target_os = "linux")]
#[test]
fn full_storage_is_reported_as_such() {
    in_prepared_process("full_storage_is_reported_as_such", |runtime, folder| {
        let mut take = Take::start(runtime, folder);
        // Opened only with the first block, so it can still be exchanged.
        fs::remove_file(&take.target).unwrap();
        std::os::unix::fs::symlink("/dev/full", &take.target).unwrap();
        let mut closed = false;
        for start in (0..60_000).step_by(BLOCK_MS as usize) {
            take.clock_at(start);
            let delivery = take.sink.try_send(tone(start, 48_000, 1, false));
            closed = delivery == AudioDelivery::Closed;
            if closed {
                break;
            }
            std::thread::sleep(ms(1));
        }
        assert!(closed, "the producer must learn that the recording ended");
        assert_eq!(take.stop().unwrap_err(), PortError::StorageExhausted);
    });
}

#[test]
fn abort_ends_the_recording_while_the_producer_lives() {
    in_prepared_process(
        "abort_ends_the_recording_while_the_producer_lives",
        |runtime, folder| {
            let mut take = Take::start(runtime, folder);
            take.play(0, 500, 48_000, 1, false);
            take.subject.media.abort(&take.session).unwrap();
            assert_eq!(
                take.sink.try_send(tone(500, 48_000, 1, false)),
                AudioDelivery::Closed
            );
        },
    );
}
