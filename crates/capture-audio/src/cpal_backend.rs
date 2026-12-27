#![forbid(unsafe_code)]
//! CPAL implementation of the input backend.
//!
//! Only real microphones are offered. CPAL's PipeWire host also lists sinks
//! (opening one for input records what the computer *plays*), other
//! applications' capture streams, and a pseudo default device that may be
//! routed to an output monitor. Recording system audio is out of scope
//! (REQ-SCOPE-01), so all of these are filtered out, both when listing and
//! again when opening.

use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, DeviceDescription, DeviceDirection, ErrorKind, HostId, InputCallbackInfo,
    SampleFormat, StreamConfig, SupportedStreamConfig, SupportedStreamConfigRange,
};
use framelet_capture_api::{SourceDescriptor, SourceId, SourceKind};
use framelet_core::ports::PortError;

use crate::tap::{AudioTap, DeviceSample, StreamStatus};
use crate::{InputBackend, InputFormat};

/// Rate used when the device offers it: the common video and speech rate.
const PREFERRED_RATE: u32 = 48_000;
const RATES: std::ops::RangeInclusive<u32> = 8_000..=384_000;
const MAX_CHANNELS: u16 = 32;
/// How long opening a device may take where the backend supports a limit.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// Opens microphones through the platform's default audio host.
#[derive(Debug, Default)]
pub struct CpalBackend;

/// Properties that decide whether a device is a microphone.
struct Candidate<'a> {
    host_is_pipewire: bool,
    host_is_alsa: bool,
    id: &'a str,
    description: &'a DeviceDescription,
}

fn is_microphone(candidate: &Candidate<'_>) -> bool {
    let direction = candidate.description.direction();
    if candidate.host_is_pipewire {
        // `input_default` follows the default source, which may be a monitor.
        // Device nodes are created by a factory; client streams are not.
        return direction == DeviceDirection::Input
            && candidate.id != "input_default"
            && candidate.description.driver().is_some();
    }
    if candidate.host_is_alsa {
        // Hardware with playback and capture is one duplex device in ALSA;
        // opening it for input records its capture side. Virtual duplex
        // devices (`default`, `pulse`, ...) can be routed anywhere.
        return candidate.id.starts_with("plughw:")
            && matches!(direction, DeviceDirection::Input | DeviceDirection::Duplex);
    }
    // WASAPI opens a render endpoint for input as loopback capture.
    direction == DeviceDirection::Input
}

#[cfg(target_os = "linux")]
fn is_host(host: HostId, name: &str) -> bool {
    host.name().eq_ignore_ascii_case(name)
}

#[cfg(not(target_os = "linux"))]
fn is_host(_host: HostId, _name: &str) -> bool {
    false
}

fn microphones() -> Result<Vec<(SourceId, String, cpal::Device)>, PortError> {
    let host = cpal::default_host();
    let default = host
        .default_input_device()
        .and_then(|device| device.id().ok())
        .map(|id| id.to_string());
    let mut found = Vec::new();
    for device in host.input_devices().map_err(|error| map_error(&error))? {
        // A device that vanished while listing is simply not offered.
        let (Ok(id), Ok(description)) = (device.id(), device.description()) else {
            continue;
        };
        let candidate = Candidate {
            host_is_pipewire: is_host(id.host(), "PipeWire"),
            host_is_alsa: is_host(id.host(), "ALSA"),
            id: id.id(),
            description: &description,
        };
        if !is_microphone(&candidate) || !device.supports_input() {
            continue;
        }
        let Ok(source) = SourceId::new(id.to_string()) else {
            continue;
        };
        if found.iter().any(|(known, _, _)| *known == source) {
            continue;
        }
        found.push((source, display_name(description.name()), device));
    }
    // The system default first, as the natural preselection.
    if let Some(default) = default {
        found.sort_by_key(|(id, _, _)| id.as_str() != default);
    }
    Ok(found)
}

/// Makes an untrusted device name safe to display on one line.
fn display_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(120)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "Mikrofon".to_owned()
    } else {
        name.to_owned()
    }
}

fn find(source: &SourceId) -> Result<cpal::Device, PortError> {
    microphones()?
        .into_iter()
        .find(|(id, _, _)| id == source)
        .map(|(_, _, device)| device)
        .ok_or(PortError::SourceUnavailable)
}

/// Translates a CPAL failure while listing or opening devices.
fn map_error(error: &cpal::Error) -> PortError {
    match error.kind() {
        ErrorKind::PermissionDenied => PortError::PermissionDenied,
        ErrorKind::DeviceNotAvailable => PortError::SourceUnavailable,
        ErrorKind::UnsupportedConfig | ErrorKind::UnsupportedOperation => {
            PortError::Unsupported(format!("microphone format: {error}"))
        }
        _ => PortError::CaptureFailed(format!("{error}")),
    }
}

/// Applies a runtime stream error to the recording. Runs on a device thread.
fn report(kind: ErrorKind, status: &StreamStatus) {
    match kind {
        ErrorKind::Xrun => status.report_overrun(),
        // The stream keeps running; it is merely less protected from load, or
        // was moved, which cannot happen for a specifically chosen device.
        ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged | ErrorKind::DeviceBusy => {}
        _ => status.report_lost(),
    }
}

const fn accepted(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32 | SampleFormat::U16
    )
}

/// Chooses the device's default layout, at 48 kHz when the device offers it.
/// `ranges` is only asked when the default does not settle it: WASAPI probes
/// every format there, which can take seconds and delays the recording.
fn choose<R>(
    default: SupportedStreamConfig,
    ranges: impl FnOnce() -> Result<R, PortError>,
) -> Result<SupportedStreamConfig, PortError>
where
    R: IntoIterator<Item = SupportedStreamConfigRange>,
{
    if default.sample_rate() == PREFERRED_RATE && accepted(default.sample_format()) {
        return validated(default);
    }
    let ranges: Vec<_> = ranges()?
        .into_iter()
        .filter(|range| accepted(range.sample_format()) && range.channels() == default.channels())
        .collect();
    let preferred = |format: Option<SampleFormat>| {
        ranges
            .iter()
            .filter(|range| format.is_none_or(|format| range.sample_format() == format))
            .find_map(|range| range.try_with_sample_rate(PREFERRED_RATE))
    };
    let chosen = preferred(Some(default.sample_format()))
        .or_else(|| preferred(Some(SampleFormat::F32)))
        .or_else(|| preferred(None))
        .or_else(|| accepted(default.sample_format()).then_some(default))
        .or_else(|| {
            ranges
                .iter()
                .find_map(|range| range.try_with_sample_rate(default.sample_rate()))
        })
        .ok_or_else(|| PortError::Unsupported("microphone sample format".into()))?;
    validated(chosen)
}

/// Rejects layouts no recording can use.
fn validated(chosen: SupportedStreamConfig) -> Result<SupportedStreamConfig, PortError> {
    if !RATES.contains(&chosen.sample_rate()) || !(1..=MAX_CHANNELS).contains(&chosen.channels()) {
        return Err(PortError::Unsupported(format!(
            "microphone layout: {} Hz, {} channel(s)",
            chosen.sample_rate(),
            chosen.channels()
        )));
    }
    Ok(chosen)
}

fn negotiate(device: &cpal::Device) -> Result<SupportedStreamConfig, PortError> {
    let default = device
        .default_input_config()
        .map_err(|error| map_error(&error))?;
    choose(default, || {
        device
            .supported_input_configs()
            .map_err(|error| map_error(&error))
    })
}

fn open<S>(
    device: &cpal::Device,
    config: StreamConfig,
    mut tap: AudioTap,
    status: Arc<StreamStatus>,
) -> Result<cpal::Stream, cpal::Error>
where
    S: cpal::SizedSample + DeviceSample + Send + 'static,
{
    device.build_input_stream::<S, _, _>(
        config,
        move |samples: &[S], info: &InputCallbackInfo| {
            let times = info.timestamp();
            let latency = times
                .callback
                .checked_duration_since(times.capture)
                .unwrap_or_default();
            tap.deliver(samples, latency);
        },
        move |error| report(error.kind(), &status),
        Some(OPEN_TIMEOUT),
    )
}

impl InputBackend for CpalBackend {
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        Ok(microphones()?
            .into_iter()
            .map(|(id, name, _)| SourceDescriptor {
                id,
                name,
                kind: SourceKind::Microphone,
            })
            .collect())
    }

    fn open(
        &mut self,
        source: &SourceId,
        connect: &mut dyn FnMut(InputFormat) -> Result<(AudioTap, Arc<StreamStatus>), PortError>,
    ) -> Result<Box<dyn Send>, PortError> {
        let device = find(source)?;
        let chosen = negotiate(&device)?;
        let config = StreamConfig {
            channels: chosen.channels(),
            sample_rate: chosen.sample_rate(),
            buffer_size: BufferSize::Default,
        };
        let (tap, status) = connect(InputFormat {
            sample_rate: config.sample_rate,
            channels: config.channels,
        })?;
        let stream = match chosen.sample_format() {
            SampleFormat::F32 => open::<f32>(&device, config, tap, status),
            SampleFormat::I16 => open::<i16>(&device, config, tap, status),
            SampleFormat::I32 => open::<i32>(&device, config, tap, status),
            SampleFormat::U16 => open::<u16>(&device, config, tap, status),
            other => {
                return Err(PortError::Unsupported(format!(
                    "microphone sample format {other}"
                )));
            }
        }
        .map_err(|error| map_error(&error))?;
        stream.play().map_err(|error| map_error(&error))?;
        Ok(Box::new(stream))
    }
}

#[cfg(test)]
mod tests {
    use cpal::{DeviceDescriptionBuilder, SupportedBufferSize};

    use super::*;

    fn description(direction: DeviceDirection, driver: Option<&str>) -> DeviceDescription {
        let builder = DeviceDescriptionBuilder::new("device").direction(direction);
        match driver {
            Some(driver) => builder.driver(driver).build(),
            None => builder.build(),
        }
    }

    fn pipewire(id: &str, direction: DeviceDirection, driver: Option<&str>) -> bool {
        is_microphone(&Candidate {
            host_is_pipewire: true,
            host_is_alsa: false,
            id,
            description: &description(direction, driver),
        })
    }

    /// REQ-SCOPE-01: nothing that could carry system audio is offered.
    #[test]
    fn pipewire_offers_only_source_nodes() {
        let source = Some("api.alsa.pcm.source");
        assert!(pipewire("alsa_input.usb", DeviceDirection::Input, source));
        assert!(!pipewire(
            "alsa_output.pci",
            DeviceDirection::Duplex,
            source
        ));
        assert!(!pipewire(
            "alsa_output.pci",
            DeviceDirection::Output,
            source
        ));
        assert!(!pipewire("input_default", DeviceDirection::Input, None));
        assert!(!pipewire("input_default", DeviceDirection::Input, source));
        assert!(!pipewire("Browser", DeviceDirection::Input, None));
    }

    #[test]
    fn alsa_offers_only_hardware() {
        let alsa = |id: &str, direction| {
            is_microphone(&Candidate {
                host_is_pipewire: false,
                host_is_alsa: true,
                id,
                description: &description(direction, None),
            })
        };
        assert!(alsa("plughw:CARD=1,DEV=0", DeviceDirection::Duplex));
        assert!(alsa("plughw:CARD=1,DEV=0", DeviceDirection::Input));
        assert!(!alsa("plughw:CARD=1,DEV=0", DeviceDirection::Output));
        assert!(!alsa("default", DeviceDirection::Duplex));
        assert!(!alsa("pulse", DeviceDirection::Input));
    }

    #[test]
    fn wasapi_never_offers_render_endpoints() {
        let wasapi = |direction| {
            is_microphone(&Candidate {
                host_is_pipewire: false,
                host_is_alsa: false,
                id: "{0.0.1.00000000}",
                description: &description(direction, None),
            })
        };
        assert!(wasapi(DeviceDirection::Input));
        assert!(!wasapi(DeviceDirection::Output));
        assert!(!wasapi(DeviceDirection::Duplex));
        assert!(!wasapi(DeviceDirection::Unknown));
    }

    fn range(
        channels: u16,
        min: u32,
        max: u32,
        format: SampleFormat,
    ) -> SupportedStreamConfigRange {
        SupportedStreamConfigRange::new(channels, min, max, SupportedBufferSize::Unknown, format)
    }

    fn config(channels: u16, rate: u32, format: SampleFormat) -> SupportedStreamConfig {
        range(channels, rate, rate, format).with_max_sample_rate()
    }

    fn choose(
        default: SupportedStreamConfig,
        ranges: impl IntoIterator<Item = SupportedStreamConfigRange>,
    ) -> Result<SupportedStreamConfig, PortError> {
        super::choose(default, || Ok(ranges))
    }

    /// Asking a WASAPI device for all formats takes seconds.
    #[test]
    fn a_suitable_default_is_used_without_asking_for_all_formats() {
        let never = || -> Result<Vec<SupportedStreamConfigRange>, PortError> {
            panic!("the formats must not be queried")
        };
        let default = config(2, 48_000, SampleFormat::F32);
        assert_eq!(super::choose(default, never), Ok(default));
        // The limits still apply.
        let default = config(MAX_CHANNELS + 1, 48_000, SampleFormat::F32);
        assert!(matches!(
            super::choose(default, never),
            Err(PortError::Unsupported(_))
        ));
    }

    #[test]
    fn negotiation_prefers_48_khz_in_the_default_layout() {
        let chosen = choose(
            config(2, 44_100, SampleFormat::I16),
            [
                range(1, 8_000, 96_000, SampleFormat::I16),
                range(2, 8_000, 96_000, SampleFormat::F32),
                range(2, 8_000, 96_000, SampleFormat::I16),
            ],
        )
        .unwrap();
        assert_eq!(
            (
                chosen.channels(),
                chosen.sample_rate(),
                chosen.sample_format()
            ),
            (2, 48_000, SampleFormat::I16)
        );
    }

    #[test]
    fn negotiation_keeps_the_device_rate_when_48_khz_is_missing() {
        let default = config(1, 16_000, SampleFormat::F32);
        let chosen = choose(default, [range(1, 8_000, 16_000, SampleFormat::F32)]).unwrap();
        assert_eq!(chosen.sample_rate(), 16_000);
    }

    #[test]
    fn negotiation_replaces_an_unusable_default_format() {
        let default = config(1, 44_100, SampleFormat::U8);
        let ranges = [range(1, 44_100, 44_100, SampleFormat::I32)];
        assert_eq!(
            choose(default, ranges).unwrap().sample_format(),
            SampleFormat::I32
        );
        assert!(matches!(
            choose(default, []),
            Err(PortError::Unsupported(_))
        ));
    }

    #[test]
    fn negotiation_rejects_implausible_layouts() {
        for (channels, rate) in [(33, 48_000), (0, 48_000), (1, 7_999), (1, 384_001)] {
            assert!(matches!(
                choose(config(channels, rate, SampleFormat::F32), []),
                Err(PortError::Unsupported(_))
            ));
        }
    }

    #[test]
    fn runtime_errors_become_loss_overrun_or_nothing() {
        let outcome = |kind| {
            let status = StreamStatus::default();
            report(kind, &status);
            (status.is_lost(), status.take_overrun())
        };
        assert_eq!(outcome(ErrorKind::Xrun), (false, true));
        for kind in [
            ErrorKind::RealtimeDenied,
            ErrorKind::DeviceChanged,
            ErrorKind::DeviceBusy,
        ] {
            assert_eq!(outcome(kind), (false, false), "{kind:?}");
        }
        for kind in [
            ErrorKind::DeviceNotAvailable,
            ErrorKind::StreamInvalidated,
            ErrorKind::HostUnavailable,
            ErrorKind::PermissionDenied,
            ErrorKind::BackendError,
            ErrorKind::Other,
        ] {
            assert_eq!(outcome(kind), (true, false), "{kind:?}");
        }
    }

    #[test]
    fn open_errors_are_typed() {
        let map = |kind: ErrorKind| map_error(&kind.into());
        assert_eq!(
            map(ErrorKind::PermissionDenied),
            PortError::PermissionDenied
        );
        assert_eq!(
            map(ErrorKind::DeviceNotAvailable),
            PortError::SourceUnavailable
        );
        assert!(matches!(
            map(ErrorKind::UnsupportedConfig),
            PortError::Unsupported(_)
        ));
        assert!(matches!(
            map(ErrorKind::HostUnavailable),
            PortError::CaptureFailed(_)
        ));
    }

    #[test]
    fn device_names_are_sanitized() {
        assert_eq!(display_name("USB\nMic\u{7}"), "USB Mic");
        assert_eq!(display_name(" \t"), "Mikrofon");
        assert_eq!(display_name(&"x".repeat(500)).len(), 120);
    }
}
