#![forbid(unsafe_code)]
//! Synthetic timeline, loss, and failure tests with a manual clock.
//!
//! Audio runs at 1000 Hz in blocks of 100 frames, so a frame is a
//! millisecond and every sample can carry its own capture time.

use std::io::{Cursor, Seek, SeekFrom, Write};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Mutex, PoisonError};

use framelet_capture_api::AudioBlock;
use framelet_core::contract::fakes::FakeClock;
use framelet_core::data_plane::{AudioDelivery, AudioSink, audio_channel};

use super::*;
use crate::wav::HEADER_BYTES;

const RATE: u32 = 1000;
const BLOCK: u64 = 100;

/// In-memory file that becomes full at `limit` bytes.
#[derive(Clone)]
struct SharedOutput {
    file: Arc<Mutex<Cursor<Vec<u8>>>>,
    limit: u64,
    error: io::ErrorKind,
}

impl SharedOutput {
    fn new() -> Self {
        Self {
            file: Arc::default(),
            limit: u64::MAX,
            error: io::ErrorKind::StorageFull,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.get_ref().clone()
    }

    fn samples(&self) -> Vec<f32> {
        self.bytes()[usize::try_from(HEADER_BYTES).unwrap()..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect()
    }

    fn declared_data_bytes(&self) -> u32 {
        u32::from_le_bytes(self.bytes()[88..92].try_into().unwrap())
    }
}

impl Write for SharedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if file.position() + bytes.len() as u64 > self.limit {
            return Err(self.error.into());
        }
        file.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for SharedOutput {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(position)
    }
}

impl MediaOutput for SharedOutput {
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Setup {
    sink: AudioSink,
    commands: SyncSender<Command>,
    clock: FakeClock,
    output: SharedOutput,
    worker: Worker,
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// Recording that starts at T0 = 1 s; the clock then stands at 60 s, so every
/// timestamp used below is plausible.
fn setup(output: SharedOutput) -> Setup {
    let (sink, stream) = audio_channel(64).unwrap();
    let (commands, receiver) = sync_channel(16);
    let clock = FakeClock::default();
    clock.advance(ms(60_000));
    let worker = Worker {
        stream,
        commands: receiver,
        abort: Arc::default(),
        clock: Arc::new(clock.clone()),
        origin: ms(1000),
        output: Box::new(output.clone()),
    };
    Setup {
        sink,
        commands,
        clock,
        output,
        worker,
    }
}

/// Block captured at `start` ms on the clock; each sample is its own time.
fn block(start: u64) -> AudioBlock {
    let samples: Vec<f32> = (start..start + BLOCK).map(|time| time as f32).collect();
    AudioBlock::new(RATE, 1, ms(start), None, samples).unwrap()
}

fn send(sink: &mut AudioSink, start: u64) {
    assert_eq!(sink.try_send(block(start)), AudioDelivery::Accepted);
}

fn times(range: std::ops::Range<u64>) -> Vec<f32> {
    range.map(|time| time as f32).collect()
}

fn failure(result: Result<Drained, PortError>) -> PortError {
    match result {
        Ok(_) => panic!("the recording must fail"),
        Err(error) => error,
    }
}

#[test]
fn continuous_audio_is_written_unchanged() {
    let mut setup = setup(SharedOutput::new());
    for start in [1000, 1100, 1200] {
        send(&mut setup.sink, start);
    }
    drop(setup.sink);
    setup.worker.run().unwrap().finalize().unwrap();
    assert_eq!(setup.output.samples(), times(1000..1300));
    assert_eq!(setup.output.declared_data_bytes(), 1200);
}

#[test]
fn late_first_block_is_preceded_by_silence() {
    let mut setup = setup(SharedOutput::new());
    // Starts before T0 and is therefore not part of the recording.
    send(&mut setup.sink, 950);
    send(&mut setup.sink, 1050);
    drop(setup.sink);
    setup.worker.run().unwrap();
    let samples = setup.output.samples();
    assert_eq!(samples[..50], [0.0; 50]);
    assert_eq!(samples[50..], times(1050..1150));
}

#[test]
fn callback_jitter_neither_pads_nor_trims() {
    let mut setup = setup(SharedOutput::new());
    for (start, jitter) in [(1000, 3), (1100, 20), (1200, 0), (1300, 40)] {
        let mut block = block(start);
        block.timestamp += ms(jitter);
        assert_eq!(setup.sink.try_send(block), AudioDelivery::Accepted);
    }
    drop(setup.sink);
    setup.worker.run().unwrap();
    assert_eq!(setup.output.samples(), times(1000..1400));
}

/// C-2 / REQ-TIME-08: the paused span is absent, nothing before or after it is
/// lost, and presentation time continues without a jump.
#[test]
fn paused_audio_is_removed_and_the_timeline_stays_continuous() {
    let mut setup = setup(SharedOutput::new());
    setup.commands.send(Command::Pause(ms(1200))).unwrap();
    setup.commands.send(Command::Resume(ms(1700))).unwrap();
    for start in (1000..2000).step_by(100) {
        send(&mut setup.sink, start);
    }
    drop(setup.sink);
    let recording = setup.worker.run().unwrap();
    assert_eq!(recording.frames(), 500);
    assert_eq!(
        setup.output.samples(),
        [times(1000..1200), times(1700..2000)].concat()
    );
}

/// The block that spans the pause instant is kept whole, so the first block
/// after the pause loses exactly the overlap: total length stays the active
/// time.
#[test]
fn pause_inside_a_block_keeps_the_active_duration() {
    let mut setup = setup(SharedOutput::new());
    setup.commands.send(Command::Pause(ms(1150))).unwrap();
    setup.commands.send(Command::Resume(ms(1500))).unwrap();
    for start in (1000..1800).step_by(100) {
        send(&mut setup.sink, start);
    }
    drop(setup.sink);
    setup.worker.run().unwrap();
    // Active time is 150 ms before and 300 ms after the pause.
    assert_eq!(
        setup.output.samples(),
        [times(1000..1200), times(1550..1800)].concat()
    );
}

#[test]
fn repeated_pauses_are_all_removed() {
    let mut setup = setup(SharedOutput::new());
    for (pause, resume) in [(1100, 1300), (1400, 1600), (1700, 1700)] {
        setup.commands.send(Command::Pause(ms(pause))).unwrap();
        setup.commands.send(Command::Resume(ms(resume))).unwrap();
    }
    for start in (1000..1900).step_by(100) {
        send(&mut setup.sink, start);
    }
    drop(setup.sink);
    setup.worker.run().unwrap();
    assert_eq!(
        setup.output.samples(),
        [times(1000..1100), times(1300..1400), times(1600..1900)].concat()
    );
}

/// A command that arrives after newer audio was already written takes effect
/// right after that audio instead of failing the recording.
#[test]
fn late_pause_command_applies_after_the_written_audio() {
    let Setup {
        mut sink,
        commands,
        output,
        worker,
        ..
    } = setup(SharedOutput::new());
    let monitor = sink.monitor();
    let handle = std::thread::spawn(move || worker.run().map(|writer| writer.frames()));
    send(&mut sink, 1000);
    send(&mut sink, 1100);
    while monitor.stats().queued > 0 || output.bytes().len() < 92 + 800 {
        std::thread::yield_now();
    }
    commands.send(Command::Pause(ms(1050))).unwrap();
    commands.send(Command::Resume(ms(1080))).unwrap();
    drop(sink);
    assert_eq!(handle.join().unwrap(), Ok(200));
}

#[test]
fn marked_loss_becomes_silence_of_the_same_length() {
    let mut setup = setup(SharedOutput::new());
    send(&mut setup.sink, 1000);
    setup.sink.report_lost_frames(200);
    send(&mut setup.sink, 1300);
    setup.sink.report_lost_frames(50);
    drop(setup.sink);
    setup.worker.run().unwrap();
    assert_eq!(
        setup.output.samples(),
        [
            times(1000..1100),
            vec![0.0; 200],
            times(1300..1400),
            vec![0.0; 50]
        ]
        .concat()
    );
}

#[test]
fn unmarked_gap_fails_instead_of_hiding_the_loss() {
    let mut setup = setup(SharedOutput::new());
    send(&mut setup.sink, 1000);
    send(&mut setup.sink, 2600);
    let monitor = setup.sink.monitor();
    assert_eq!(
        failure(setup.worker.run()),
        PortError::PipelineOverrun { lost_frames: 0 }
    );
    assert!(monitor.stats().consumer_closed);
    // The audio before the gap stays playable in the kept candidate.
    assert_eq!(setup.output.declared_data_bytes(), 400);
}

#[test]
fn implausible_input_is_rejected() {
    let mut future = setup(SharedOutput::new());
    send(&mut future.sink, 500_000);
    assert!(matches!(
        failure(future.worker.run()),
        PortError::EncoderFailed(_)
    ));

    let mut backwards = setup(SharedOutput::new());
    send(&mut backwards.sink, 1100);
    send(&mut backwards.sink, 1100);
    assert!(matches!(
        failure(backwards.worker.run()),
        PortError::EncoderFailed(_)
    ));

    let mut changed = setup(SharedOutput::new());
    send(&mut changed.sink, 1000);
    let other = AudioBlock::new(RATE, 2, ms(1100), None, vec![0.0_f32; 200]).unwrap();
    assert_eq!(changed.sink.try_send(other), AudioDelivery::Accepted);
    assert!(matches!(
        failure(changed.worker.run()),
        PortError::EncoderFailed(_)
    ));
}

#[test]
fn excessive_trailing_loss_is_bounded_by_elapsed_time() {
    let mut setup = setup(SharedOutput::new());
    send(&mut setup.sink, 1000);
    setup.sink.report_lost_frames(u64::MAX);
    drop(setup.sink);
    // 59 s since T0 plus one second of slack.
    assert_eq!(setup.worker.run().unwrap().frames(), 60_000);
}

#[test]
fn a_recording_without_audio_fails() {
    let setup = setup(SharedOutput::new());
    drop(setup.sink);
    assert!(matches!(
        failure(setup.worker.run()),
        PortError::EncoderFailed(_)
    ));
}

#[test]
fn write_failures_are_typed_release_the_sink_and_keep_a_playable_file() {
    for (kind, expected) in [
        (io::ErrorKind::StorageFull, PortError::StorageExhausted),
        (io::ErrorKind::QuotaExceeded, PortError::StorageExhausted),
        (io::ErrorKind::PermissionDenied, PortError::PermissionDenied),
    ] {
        let mut setup = setup(SharedOutput {
            limit: HEADER_BYTES + 900,
            error: kind,
            ..SharedOutput::new()
        });
        for start in [1000, 1100, 1200] {
            send(&mut setup.sink, start);
        }
        assert_eq!(failure(setup.worker.run()), expected);
        assert_eq!(setup.sink.try_send(block(1300)), AudioDelivery::Closed);
        assert_eq!(setup.output.declared_data_bytes(), 800);
        assert_eq!(setup.output.samples(), times(1000..1200));
    }
}

/// REQ-STOR-12: a crash between blocks leaves a file whose header already
/// covers the audio written up to the last refresh.
#[test]
fn header_is_refreshed_while_recording() {
    let Setup {
        mut sink,
        clock,
        output,
        worker,
        ..
    } = setup(SharedOutput::new());
    let handle = std::thread::spawn(move || worker.run().map(|writer| writer.frames()));
    send(&mut sink, 1000);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while output.bytes().len() < 92 || output.declared_data_bytes() != 400 {
        assert!(std::time::Instant::now() < deadline, "header not refreshed");
        clock.advance(HEADER_INTERVAL);
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(sink);
    assert_eq!(handle.join().unwrap(), Ok(100));
}

#[test]
fn abort_ends_the_worker_while_the_producer_lives() {
    let Setup { sink, worker, .. } = setup(SharedOutput::new());
    let abort = Arc::clone(&worker.abort);
    let handle = std::thread::spawn(move || worker.run().map(|writer| writer.frames()));
    abort.store(true, Ordering::Release);
    assert!(handle.join().unwrap().is_err());
    assert!(sink.monitor().stats().consumer_closed);
}
