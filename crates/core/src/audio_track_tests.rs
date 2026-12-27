#![forbid(unsafe_code)]
//! Audio runs at 1000 Hz in blocks of 100 frames, so a frame is a millisecond.
//! Recordings start at T0 = 1 s and the clock stands at 60 s.

use framelet_capture_api::AudioBlock;

use super::*;
use crate::data_plane::AudioGap;

const NOW: Duration = Duration::from_secs(60);

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn packet(start: u64) -> AudioPacket {
    AudioPacket {
        block: AudioBlock::new(1000, 1, ms(start), None, vec![0.0_f32; 100]).unwrap(),
        gap_before: None,
    }
}

fn after_loss(start: u64) -> AudioPacket {
    AudioPacket {
        gap_before: Some(AudioGap {
            lost_blocks: 1,
            lost_frames: 100,
        }),
        ..packet(start)
    }
}

fn track() -> AudioTrack {
    AudioTrack::new(ms(1000))
}

/// Places a block and returns `(silence, skip)`.
fn place(track: &mut AudioTrack, packet: &AudioPacket) -> Option<(u64, u64)> {
    track
        .place(packet, NOW)
        .unwrap()
        .map(|placement| (placement.silence_frames, placement.skip_frames))
}

#[test]
fn continuous_blocks_follow_each_other() {
    let mut track = track();
    assert_eq!(track.format(), None);
    for start in [1000, 1100, 1200] {
        assert_eq!(place(&mut track, &packet(start)), Some((0, 0)));
    }
    assert_eq!(track.frames(), 300);
    assert_eq!(
        track.format(),
        Some(AudioTrackFormat {
            sample_rate: 1000,
            channels: 1,
            sample_format: SampleFormat::F32,
        })
    );
}

#[test]
fn the_track_begins_with_the_first_block_after_t0() {
    let mut track = track();
    assert_eq!(place(&mut track, &packet(950)), None, "before T0");
    assert_eq!(track.format(), None);
    assert_eq!(place(&mut track, &packet(1050)), Some((0, 0)));
    assert_eq!(track.frames(), 100);
}

/// Regression: a microphone that took seconds to open left as many seconds of
/// silence at the beginning of the recording.
#[test]
fn waiting_for_the_device_is_not_part_of_the_track() {
    let mut track = track();
    assert_eq!(place(&mut track, &packet(4500)), Some((0, 0)));
    assert_eq!(place(&mut track, &packet(4600)), Some((0, 0)));
    // Later losses and pauses are measured from the first block.
    assert_eq!(place(&mut track, &after_loss(4900)), Some((200, 0)));
    track.pause(ms(5000)).unwrap();
    track.resume(ms(6000)).unwrap();
    assert_eq!(place(&mut track, &packet(6000)), Some((0, 0)));
    assert_eq!(track.frames(), 600);
    // 60 s - 4.5 s, the pause aside, plus one second of slack.
    assert_eq!(track.trailing_silence(u64::MAX, NOW), Ok(55_900));
}

/// With a picture, sound must not move ahead by the time without a block.
#[test]
fn a_track_with_a_fixed_beginning_keeps_the_wait_as_silence() {
    let mut track = AudioTrack::beginning_at(ms(1000));
    assert_eq!(place(&mut track, &packet(950)), None, "before T0");
    assert_eq!(place(&mut track, &packet(1150)), Some((150, 0)));
    assert_eq!(place(&mut track, &packet(1250)), Some((0, 0)));
    assert_eq!(track.frames(), 350);
}

#[test]
fn a_pause_before_the_first_block_leaves_no_silence() {
    let mut track = track();
    track.pause(ms(1500)).unwrap();
    track.resume(ms(2500)).unwrap();
    assert_eq!(place(&mut track, &packet(2000)), None);
    assert_eq!(place(&mut track, &packet(3000)), Some((0, 0)));
    assert_eq!(track.frames(), 100);
}

/// The beginning is measured in active time: earlier pauses neither lengthen
/// nor hide the marked loss.
#[test]
fn loss_after_several_pauses_before_the_first_block_keeps_its_length() {
    let mut track = track();
    for (pause, resume) in [(1500, 2000), (2500, 3000)] {
        track.pause(ms(pause)).unwrap();
        track.resume(ms(resume)).unwrap();
    }
    assert_eq!(place(&mut track, &after_loss(4000)), Some((100, 0)));
    assert_eq!(place(&mut track, &packet(4100)), Some((0, 0)));
    // Later loss is still placed by its timestamp.
    assert_eq!(place(&mut track, &after_loss(4400)), Some((200, 0)));
    assert_eq!(track.frames(), 600);
}

#[test]
fn loss_before_the_first_block_is_still_silence() {
    let mut delayed = track();
    assert_eq!(place(&mut delayed, &after_loss(4000)), Some((100, 0)));
    assert_eq!(delayed.frames(), 200);
    // It never reaches back before T0.
    assert_eq!(place(&mut track(), &after_loss(1050)), Some((50, 0)));
}

#[test]
fn differences_up_to_five_milliseconds_are_jitter() {
    for (start, expected) in [(1105, (0, 0)), (1106, (6, 0))] {
        let mut track = track();
        place(&mut track, &packet(1000));
        assert_eq!(place(&mut track, &after_loss(start)), Some(expected));
    }

    // The same tolerance applies to an overlap after a pause.
    for (pause, expected) in [(1095, (0, 0)), (1094, (0, 6))] {
        let mut track = track();
        place(&mut track, &packet(1000));
        track.pause(ms(pause)).unwrap();
        track.resume(ms(1500)).unwrap();
        assert_eq!(place(&mut track, &packet(1500)), Some(expected));
    }
}

#[test]
fn callback_jitter_inside_a_run_changes_nothing() {
    let mut track = track();
    for start in [1003, 1120, 1200, 1340] {
        assert_eq!(place(&mut track, &packet(start)), Some((0, 0)));
    }
    assert_eq!(track.frames(), 400);
}

#[test]
fn paused_audio_is_absent_and_the_track_stays_continuous() {
    let mut track = track();
    // Both commands arrive while the older blocks are still queued.
    track.pause(ms(1200)).unwrap();
    track.resume(ms(1700)).unwrap();
    let placed: Vec<_> = (1000..2000)
        .step_by(100)
        .map(|start| place(&mut track, &packet(start)))
        .collect();
    let kept = Some((0, 0));
    assert_eq!(
        placed,
        [kept, kept, None, None, None, None, None, kept, kept, kept]
    );
    assert_eq!(track.frames(), 500);
}

/// The block across the pause instant is kept whole, so the first block after
/// the pause loses the overlap and the length stays the active time.
#[test]
fn pause_inside_a_block_keeps_the_active_duration() {
    let mut track = track();
    track.pause(ms(1150)).unwrap();
    track.resume(ms(1500)).unwrap();
    for start in (1000..1500).step_by(100) {
        place(&mut track, &packet(start));
    }
    assert_eq!(place(&mut track, &packet(1500)), Some((0, 50)));
    assert_eq!(place(&mut track, &packet(1600)), Some((0, 0)));
    assert_eq!(track.frames(), 350);
}

#[test]
fn a_block_that_is_covered_completely_is_dropped() {
    let mut track = track();
    place(&mut track, &packet(1000));
    // The track is 100 frames long, but only 1 ms was active.
    track.pause(ms(1001)).unwrap();
    track.resume(ms(1500)).unwrap();
    let short = |start, frames| AudioPacket {
        block: AudioBlock::new(1000, 1, ms(start), None, vec![0.0_f32; frames]).unwrap(),
        gap_before: None,
    };
    assert_eq!(place(&mut track, &short(1500, 99)), None);
    assert_eq!(track.frames(), 100);
    // The block after it is still aligned: 49 ms remain covered.
    assert_eq!(place(&mut track, &short(1550, 100)), Some((0, 49)));
}

#[test]
fn late_commands_apply_after_the_placed_audio() {
    let mut track = track();
    place(&mut track, &packet(1000));
    place(&mut track, &packet(1100));
    track.pause(ms(1050)).unwrap();
    track.resume(ms(1080)).unwrap();
    let pauses = track.timeline.pause_segments();
    assert_eq!(pauses.len(), 1);
    assert_eq!(
        pauses[0].start(),
        MonotonicInstant::from_nanos(1_100_000_001)
    );
    assert_eq!(pauses[0].duration_nanos(), 0);
    // Another pause may begin exactly where the last one ended.
    track.pause(ms(1080)).unwrap();
    assert_eq!(
        track.timeline.open_pause(),
        Some(MonotonicInstant::from_nanos(1_100_000_001))
    );
}

#[test]
fn a_pause_never_begins_before_the_last_one_ended() {
    let mut track = track();
    track.pause(ms(1100)).unwrap();
    track.resume(ms(1300)).unwrap();
    track.pause(ms(1250)).unwrap();
    assert_eq!(
        track.timeline.open_pause(),
        Some(MonotonicInstant::from_nanos(1_300_000_000))
    );
}

#[test]
fn audio_during_an_open_pause_moves_the_resume_behind_it() {
    let mut track = track();
    track.pause(ms(1100)).unwrap();
    assert_eq!(place(&mut track, &packet(1300)), None);
    track.resume(ms(1200)).unwrap();
    assert_eq!(
        track.timeline.pause_segments()[0].end(),
        MonotonicInstant::from_nanos(1_300_000_001)
    );
}

#[test]
fn misplaced_commands_are_errors() {
    assert_eq!(
        track().resume(ms(1100)),
        Err(AudioTrackError::Timeline(TimelineError::NotPaused))
    );
    let mut paused = track();
    paused.pause(ms(1100)).unwrap();
    assert_eq!(
        paused.pause(ms(1200)),
        Err(AudioTrackError::Timeline(TimelineError::AlreadyPaused))
    );
}

#[test]
fn marked_loss_becomes_silence() {
    let mut track = track();
    place(&mut track, &packet(1000));
    assert_eq!(place(&mut track, &after_loss(1300)), Some((200, 0)));
    // Also when it is longer than an unmarked gap may be.
    assert_eq!(place(&mut track, &after_loss(4000)), Some((2600, 0)));
    assert_eq!(track.frames(), 3100);
}

#[test]
fn a_marked_loss_never_cuts_audio() {
    let mut track = track();
    place(&mut track, &packet(1000));
    assert_eq!(place(&mut track, &after_loss(1050)), Some((0, 0)));
}

#[test]
fn unmarked_gap_is_an_error() {
    let mut track = track();
    place(&mut track, &packet(1000));
    assert_eq!(place(&mut track, &packet(2000)), Some((0, 0)));
    assert_eq!(
        track.place(&packet(3001), NOW),
        Err(AudioTrackError::UnmarkedGap)
    );
}

#[test]
fn implausible_blocks_are_errors() {
    assert_eq!(place(&mut track(), &packet(61_000)), Some((0, 0)));
    assert_eq!(
        track().place(&packet(61_001), NOW),
        Err(AudioTrackError::FutureTimestamp)
    );

    let mut backwards = track();
    place(&mut backwards, &packet(1100));
    assert_eq!(
        backwards.place(&packet(1100), NOW),
        Err(AudioTrackError::Regression)
    );

    let blocks = [
        AudioBlock::new(1000, 2, ms(1100), None, vec![0.0_f32; 200]).unwrap(),
        AudioBlock::new(2000, 1, ms(1100), None, vec![0.0_f32; 100]).unwrap(),
        AudioBlock::new(1000, 1, ms(1100), None, vec![0_i16; 100]).unwrap(),
    ];
    for block in blocks {
        let mut changed = track();
        place(&mut changed, &packet(1000));
        let packet = AudioPacket {
            block,
            gap_before: None,
        };
        assert_eq!(
            changed.place(&packet, NOW),
            Err(AudioTrackError::FormatChanged)
        );
    }
}

#[test]
fn empty_blocks_are_ignored_but_keep_their_loss_marker() {
    let mut track = track();
    place(&mut track, &packet(1000));
    let empty = AudioPacket {
        block: AudioBlock::new(1000, 1, ms(1100), None, Vec::<f32>::new()).unwrap(),
        ..after_loss(1100)
    };
    assert_eq!(place(&mut track, &empty), None);
    assert_eq!(place(&mut track, &packet(1300)), Some((200, 0)));
}

#[test]
fn trailing_loss_is_silence_bounded_by_elapsed_time() {
    let mut track = track();
    assert_eq!(track.trailing_silence(50, NOW), Ok(0), "no format yet");
    place(&mut track, &packet(1000));
    assert_eq!(track.trailing_silence(50, NOW), Ok(50));
    assert_eq!(track.frames(), 150);
    // 59 s since T0 plus one second of slack.
    assert_eq!(track.trailing_silence(u64::MAX, NOW), Ok(59_850));
    assert_eq!(track.frames(), 60_000);

    let mut paused = self::track();
    place(&mut paused, &packet(1000));
    paused.pause(ms(1100)).unwrap();
    assert_eq!(paused.trailing_silence(50, NOW), Ok(0));
}

#[test]
fn length_overflow_is_an_error() {
    let mut track = track();
    place(&mut track, &packet(1000));
    track.frames = u64::MAX;
    assert_eq!(
        track.place(&packet(1100), NOW),
        Err(AudioTrackError::Overflow)
    );
}

#[test]
fn errors_become_port_errors_with_their_reason() {
    assert_eq!(
        PortError::from(AudioTrackError::UnmarkedGap),
        PortError::PipelineOverrun { lost_frames: 0 }
    );
    let texts: Vec<String> = [
        AudioTrackError::FutureTimestamp,
        AudioTrackError::Regression,
        AudioTrackError::FormatChanged,
        AudioTrackError::Timeline(TimelineError::TooManyPauses),
        AudioTrackError::Overflow,
    ]
    .into_iter()
    .map(|error| match PortError::from(error) {
        PortError::EncoderFailed(text) => text,
        other => panic!("unexpected {other:?}"),
    })
    .collect();
    assert_eq!(
        texts,
        [
            "audio timestamp lies in the future",
            "audio timestamps do not increase",
            "the audio format changed during the recording",
            "audio timeline failed: too many pause segments",
            "recording length overflows",
        ]
    );
    assert_eq!(
        AudioTrackError::UnmarkedGap.to_string(),
        "audio is missing without a marked loss"
    );
}
