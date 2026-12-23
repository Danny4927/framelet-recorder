#![forbid(unsafe_code)]
//! Checks that need no running pipeline; recordings are in `tests/recording.rs`.

use gstreamer::glib;

use super::*;

fn block(channels: u16, samples: impl Into<AudioSamples>) -> AudioBlock {
    AudioBlock::new(48_000, channels, Duration::ZERO, None, samples).unwrap()
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect()
}

#[test]
fn mono_and_stereo_samples_are_kept() {
    let mono = block(1, vec![0.25_f32, -0.5, 1.0]);
    assert_eq!(floats(&encoded_bytes(&mono, 1)), [-0.5, 1.0]);
    let stereo = block(2, vec![i16::MIN, 0, 16_384, i16::MAX]);
    assert_eq!(
        floats(&encoded_bytes(&stereo, 0)),
        [-1.0, 0.0, 0.5, 32_767.0 / 32_768.0]
    );
    assert_eq!(
        floats(&encoded_bytes(&stereo, 1)),
        [0.5, 32_767.0 / 32_768.0]
    );
}

#[test]
fn more_channels_are_mixed_to_mono() {
    let block = block(4, vec![1.0_f32, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 0.5]);
    assert_eq!(floats(&encoded_bytes(&block, 0)), [0.25, 0.5]);
    assert_eq!(floats(&encoded_bytes(&block, 1)), [0.5]);
}

#[test]
fn errors_keep_the_reason_the_user_can_act_on() {
    let map = |kind| map_error(&glib::Error::new(kind, "text"));
    assert_eq!(
        map(gst::ResourceError::NoSpaceLeft),
        PortError::StorageExhausted
    );
    assert_eq!(
        map(gst::ResourceError::NotAuthorized),
        PortError::PermissionDenied
    );
    assert_eq!(
        map(gst::ResourceError::Write),
        PortError::EncoderFailed("the media pipeline failed: text".into())
    );
    assert_eq!(
        map_error(&glib::Error::new(gst::StreamError::Encode, "text")),
        PortError::EncoderFailed("the media pipeline failed: text".into())
    );
    assert_eq!(
        map_io_error(&io::ErrorKind::StorageFull.into()),
        PortError::StorageExhausted
    );
    assert_eq!(
        map_io_error(&io::ErrorKind::PermissionDenied.into()),
        PortError::PermissionDenied
    );
}
