//! Exclusive cable render bypasses the Windows shared-mode endpoint mixer,
//! keeping the virtual microphone output out of WASAPI loopback and Windows
//! process loopback (such as Discord full-screen share). This cannot exclude
//! microphone audio played through a shared monitor, the headphone path, or
//! captured from the cable's recording side directly. All probing happens
//! during startup, before the real-time loop.

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, PKEY_AudioEngine_DeviceFormat, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use windows::Win32::System::Variant::VT_BLOB;

use super::{EXCLUSIVE_LAYOUTS, OpenMode, exclusive_rate_refusal, open_endpoint};
use crate::cable;
use crate::com::endpoint_id;
use crate::devices::MixFormat;
use crate::pcm::SampleFormat;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AutoCable<'a> {
    /// Steam Streaming Microphone copies raw bytes between its playback and
    /// recording sides without format conversion.
    Steam(&'a str),
    /// VB-Audio Hi-Fi Cable is bit-perfect and requires matching formats across
    /// both sides.
    VbHiFi(&'a str),
    /// Standard VB-Audio Virtual Cable (including Cable A/B/C/D) adapts sample
    /// formats across its internal bus.
    Vb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Negotiation<'a> {
    /// Automatic exclusive trial for a dedicated virtual mic cable under Auto.
    Automatic(AutoCable<'a>),
    /// Explicit exclusive mode requested by the user. Raw-copy cables still
    /// require matching playback and recording device formats.
    Explicit(Option<AutoCable<'a>>),
}

impl<'a> AutoCable<'a> {
    fn paired(name: &str, recording: Option<&'a str>) -> Option<Self> {
        let recording = recording?;
        let device = cable::split_name(name).1.to_ascii_lowercase();
        if device.contains("steam streaming microphone") {
            Some(Self::Steam(recording))
        } else if device.contains("vb-audio")
            && device.contains("cable")
            && !device.contains("voicemeeter")
        {
            if device.contains("hi-fi") {
                Some(Self::VbHiFi(recording))
            } else {
                Some(Self::Vb)
            }
        } else {
            None
        }
    }

    fn required_sample(
        self,
        device: &IMMDevice,
        mix: &MixFormat,
    ) -> Result<Option<SampleFormat>, &'static str> {
        let (recording, open_err, mismatch_err) = match self {
            Self::Vb => return Ok(None),
            Self::Steam(recording) => (
                recording,
                "could not check the Steam recording device",
                "the Steam cable needs matching playback and recording formats",
            ),
            Self::VbHiFi(recording) => (
                recording,
                "could not check the Hi-Fi cable recording device",
                "the Hi-Fi cable needs matching playback and recording formats",
            ),
        };
        // Raw-copy cables hand sample bytes directly across. The mix format is
        // commonly float even when the driver exchanges integer PCM, so never
        // guess the sample layout.
        let input = open_endpoint(eCapture, Some(recording)).map_err(|_| open_err)?;
        matching_sample(
            mix,
            device_format(device),
            device_format(&input),
            mismatch_err,
        )
        .map(Some)
    }
}

impl Negotiation<'_> {
    pub(super) fn check(
        self,
        device: &IMMDevice,
        id: &str,
        mix: &MixFormat,
    ) -> Result<Option<SampleFormat>, &'static str> {
        match self {
            Self::Automatic(cable) => {
                // Exclusive initialization can preempt a shared client. Leave
                // default playback (including a headphone loopback source) and
                // busy cables alone.
                check_not_default(id)?;
                check_idle(device)?;
                cable.required_sample(device, mix)
            }
            Self::Explicit(Some(cable)) => cable.required_sample(device, mix),
            Self::Explicit(None) => Ok(None),
        }
    }
}

pub(super) fn negotiate<T>(
    mode: OpenMode,
    name: &str,
    recording: Option<&str>,
    required_rate: Option<u32>,
    device_rate: u32,
    open: impl FnOnce(Negotiation<'_>) -> Result<T, &'static str>,
) -> (Option<T>, Option<String>) {
    let cable = AutoCable::paired(name, recording);
    let plan = if mode.exclusive {
        Negotiation::Explicit(cable)
    } else if mode.prefer_exclusive_cable
        && let Some(cable) = cable
    {
        Negotiation::Automatic(cable)
    } else {
        return (None, None);
    };
    if let Some(reason) = exclusive_rate_refusal(required_rate, device_rate) {
        return (None, Some(reason));
    }
    match open(plan) {
        Ok(stream) => (Some(stream), None),
        Err(reason) => (None, Some(reason.to_owned())),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefaultLookup<'a> {
    Endpoint(&'a str),
    NotFound,
    Error,
}

fn check_default_lookups(id: &str, lookups: &[DefaultLookup<'_>]) -> Result<(), &'static str> {
    for &lookup in lookups {
        match lookup {
            DefaultLookup::Endpoint(default_id) if default_id.eq_ignore_ascii_case(id) => {
                return Err("the cable is a Windows default playback device");
            }
            DefaultLookup::Endpoint(_) | DefaultLookup::NotFound => {}
            DefaultLookup::Error => return Err("could not check default outputs"),
        }
    }
    Ok(())
}

fn check_not_default(id: &str) -> Result<(), &'static str> {
    // SAFETY: called on the owning stream thread with COM initialized.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|_| "could not check default outputs")?;
        let results = [eConsole, eMultimedia, eCommunications].map(|role| {
            match enumerator.GetDefaultAudioEndpoint(eRender, role) {
                Ok(device) => endpoint_id(&device).map(Some).ok_or(()),
                Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
                Err(_) => Err(()),
            }
        });
        let lookups = results.each_ref().map(|result| match result {
            Ok(Some(default_id)) => DefaultLookup::Endpoint(default_id.as_str()),
            Ok(None) => DefaultLookup::NotFound,
            Err(()) => DefaultLookup::Error,
        });
        check_default_lookups(id, &lookups)
    }
}

fn check_idle(device: &IMMDevice) -> Result<(), &'static str> {
    match idle(device) {
        Some(true) => Ok(()),
        Some(false) => Err("the cable is already in use for playback"),
        None => Err("could not check whether the cable is in use"),
    }
}

fn idle(device: &IMMDevice) -> Option<bool> {
    // SAFETY: called on the owning stream thread with COM initialized.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
        let sessions = manager.GetSessionEnumerator().ok()?;
        for index in 0..sessions.GetCount().ok()? {
            if sessions.GetSession(index).ok()?.GetState().ok()? == AudioSessionStateActive {
                return Some(false);
            }
        }
    }
    Some(true)
}

pub(crate) type DeviceFormat = (u32, u16, SampleFormat);

fn matching_sample(
    mix: &MixFormat,
    playback: Option<DeviceFormat>,
    recording: Option<DeviceFormat>,
    mismatch_err: &'static str,
) -> Result<SampleFormat, &'static str> {
    if let Some((rate, channels, sample)) = playback
        && playback == recording
        && rate == mix.sample_rate
        && channels == mix.channels
    {
        return Ok(sample);
    }
    Err(mismatch_err)
}

pub(crate) fn device_format(device: &IMMDevice) -> Option<DeviceFormat> {
    // SAFETY: check the PROPVARIANT tag before reading the union. The slice
    // borrows the blob owned by `value` for the duration of `parse_device_format`.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = store.GetValue(&PKEY_AudioEngine_DeviceFormat).ok()?;
        let property = &value.Anonymous.Anonymous;
        if property.vt != VT_BLOB {
            return None;
        }
        let blob = property.Anonymous.blob;
        if blob.pBlobData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(blob.pBlobData, blob.cbSize as usize);
        parse_device_format(bytes)
    }
}

fn parse_device_format(bytes: &[u8]) -> Option<DeviceFormat> {
    if bytes.len() < size_of::<WAVEFORMATEX>() {
        return None;
    }
    // SAFETY: length checked above; read_unaligned handles any alignment.
    let base = unsafe { bytes.as_ptr().cast::<WAVEFORMATEX>().read_unaligned() };
    let (valid, float) = match u32::from(base.wFormatTag) {
        1 => (base.wBitsPerSample, false), // WAVE_FORMAT_PCM
        3 => (base.wBitsPerSample, true),  // WAVE_FORMAT_IEEE_FLOAT
        WAVE_FORMAT_EXTENSIBLE
            if bytes.len() >= size_of::<WAVEFORMATEXTENSIBLE>()
                && usize::from(base.cbSize)
                    >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>() =>
        {
            // SAFETY: length checked above; read_unaligned handles any alignment.
            let ext = unsafe {
                bytes
                    .as_ptr()
                    .cast::<WAVEFORMATEXTENSIBLE>()
                    .read_unaligned()
            };
            let subtype = ext.SubFormat;
            if subtype != KSDATAFORMAT_SUBTYPE_PCM && subtype != KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                return None;
            }
            // SAFETY: `ext` is an uncompressed PCM/float WAVEFORMATEXTENSIBLE,
            // where the union carries `wValidBitsPerSample`.
            let valid_bits = unsafe { ext.Samples.wValidBitsPerSample };
            let valid = if valid_bits == 0 {
                base.wBitsPerSample
            } else {
                valid_bits
            };
            (valid, subtype == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)
        }
        _ => return None,
    };
    let (sample, _, _) = EXCLUSIVE_LAYOUTS
        .into_iter()
        .find(|(sample, bits, is_float)| {
            sample.bytes() * 8 == usize::from(base.wBitsPerSample)
                && *bits == valid
                && *is_float == float
        })?;
    Some((base.nSamplesPerSec, base.nChannels, sample))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE_0;

    fn mode(exclusive: bool, prefer_exclusive_cable: bool) -> OpenMode {
        OpenMode {
            low_latency: true,
            exclusive,
            prefer_exclusive_cable,
            asio: false,
            loopback: false,
        }
    }

    fn mix(sample_rate: u32, channels: u16) -> MixFormat {
        MixFormat {
            sample_rate,
            channels,
            bits_per_sample: 32,
            float: true,
        }
    }

    fn raw_bytes<T>(value: &T) -> Vec<u8> {
        // SAFETY: `value` is a plain-old-data Win32 format struct.
        unsafe { std::slice::from_raw_parts((&raw const *value).cast::<u8>(), size_of::<T>()) }
            .to_vec()
    }

    fn wfex(tag: u16, rate: u32, channels: u16, bits: u16) -> Vec<u8> {
        let block_align = channels * (bits / 8);
        let format = WAVEFORMATEX {
            wFormatTag: tag,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: bits,
            cbSize: 0,
        };
        raw_bytes(&format)
    }

    fn wfext(
        rate: u32,
        channels: u16,
        container_bits: u16,
        valid_bits: u16,
        subtype: windows::core::GUID,
    ) -> Vec<u8> {
        let block_align = channels * (container_bits / 8);
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(block_align),
                nBlockAlign: block_align,
                wBitsPerSample: container_bits,
                cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: valid_bits,
            },
            dwChannelMask: 0x3,
            SubFormat: subtype,
        };
        raw_bytes(&format)
    }

    #[test]
    fn auto_cable_classifies_steam_vb_and_rejects_others() {
        assert_eq!(
            AutoCable::paired("Speakers (Steam Streaming Microphone)", Some("rec-steam")),
            Some(AutoCable::Steam("rec-steam"))
        );
        assert_eq!(
            AutoCable::paired("CABLE Input (VB-Audio Virtual Cable)", Some("rec-vb")),
            Some(AutoCable::Vb)
        );
        assert_eq!(
            AutoCable::paired("CABLE-A Input (2- VB-Audio Cable A)", Some("rec-vba")),
            Some(AutoCable::Vb)
        );
        assert_eq!(
            AutoCable::paired("Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)", Some("rec-hifi")),
            Some(AutoCable::VbHiFi("rec-hifi"))
        );
        // Without a paired active recording side, never auto-exclusify.
        assert_eq!(
            AutoCable::paired("Speakers (Steam Streaming Microphone)", None),
            None
        );
        // Mixers, non-loopback Steam speakers, generic cables, and physical outputs stay out.
        assert_eq!(
            AutoCable::paired(
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                Some("rec-vm")
            ),
            None
        );
        assert_eq!(
            AutoCable::paired("Speakers (Steam Streaming Speakers)", Some("rec-aux")),
            None
        );
        assert_eq!(
            AutoCable::paired("Line 1 (Virtual Audio Cable)", Some("rec-vac")),
            None
        );
        assert_eq!(
            AutoCable::paired("Headphones (USB DAC)", Some("rec-dac")),
            None
        );
    }

    #[test]
    fn custom_shared_mode_never_attempts_automatic_cable_exclusive() {
        let mut called = false;
        let (stream, fallback) = negotiate(
            mode(false, false),
            "Speakers (Steam Streaming Microphone)",
            Some("rec-steam"),
            Some(48_000),
            48_000,
            |_| {
                called = true;
                Ok(())
            },
        );
        assert!(!called);
        assert_eq!(stream, None);
        assert_eq!(fallback, None);
    }

    #[test]
    fn auto_skips_non_cables_without_fallback_notice() {
        let mut called = false;
        let (stream, fallback) = negotiate(
            mode(false, true),
            "Headphones (Audient EVO8)",
            None,
            Some(48_000),
            48_000,
            |_| {
                called = true;
                Ok(())
            },
        );
        assert!(!called);
        assert_eq!(stream, None);
        assert_eq!(fallback, None);
    }

    #[test]
    fn auto_tries_steam_and_vb_and_reports_rate_mismatch_fallback() {
        let (stream, fallback) = negotiate(
            mode(false, true),
            "CABLE Input (VB-Audio Virtual Cable)",
            Some("rec-vb"),
            Some(48_000),
            48_000,
            |plan| {
                assert_eq!(plan, Negotiation::Automatic(AutoCable::Vb));
                Ok("exclusive-vb")
            },
        );
        assert_eq!(stream, Some("exclusive-vb"));
        assert_eq!(fallback, None);

        let mut called = false;
        let (stream, fallback) = negotiate(
            mode(false, true),
            "Speakers (Steam Streaming Microphone)",
            Some("rec-steam"),
            Some(44_100),
            48_000,
            |_| {
                called = true;
                Ok(())
            },
        );
        assert!(!called);
        assert_eq!(stream, None);
        let reason = fallback.expect("rate mismatch explains shared fallback");
        assert!(
            reason.contains("44.1 kHz") && reason.contains("48 kHz"),
            "{reason}"
        );
    }

    #[test]
    fn auto_reports_check_and_driver_fallbacks_cleanly() {
        let (stream, fallback) = negotiate::<()>(
            mode(false, true),
            "Speakers (Steam Streaming Microphone)",
            Some("rec-steam"),
            Some(48_000),
            48_000,
            |plan| {
                assert_eq!(plan, Negotiation::Automatic(AutoCable::Steam("rec-steam")));
                Err("the cable is already in use for playback")
            },
        );
        assert_eq!(stream, None);
        assert_eq!(
            fallback.as_deref(),
            Some("the cable is already in use for playback")
        );
    }

    #[test]
    fn explicit_exclusive_still_carries_steam_cable_for_format_guard() {
        let (stream, fallback) = negotiate(
            mode(true, false),
            "Speakers (Steam Streaming Microphone)",
            Some("rec-steam"),
            Some(48_000),
            48_000,
            |plan| {
                assert_eq!(
                    plan,
                    Negotiation::Explicit(Some(AutoCable::Steam("rec-steam")))
                );
                Ok("explicit-steam")
            },
        );
        assert_eq!(stream, Some("explicit-steam"));
        assert_eq!(fallback, None);
    }

    #[test]
    fn default_check_rejects_any_matching_role_or_error_but_allows_missing_role() {
        assert!(
            check_default_lookups(
                "{cable}",
                &[
                    DefaultLookup::Endpoint("{speakers}"),
                    DefaultLookup::Endpoint("{speakers}"),
                    DefaultLookup::NotFound,
                ]
            )
            .is_ok()
        );

        for lookups in [
            [
                DefaultLookup::Endpoint("{CABLE}"),
                DefaultLookup::Endpoint("{speakers}"),
                DefaultLookup::NotFound,
            ],
            [
                DefaultLookup::Endpoint("{speakers}"),
                DefaultLookup::Endpoint("{cable}"),
                DefaultLookup::NotFound,
            ],
            [
                DefaultLookup::Endpoint("{speakers}"),
                DefaultLookup::Endpoint("{speakers}"),
                DefaultLookup::Endpoint("{cable}"),
            ],
        ] {
            assert_eq!(
                check_default_lookups("{cable}", &lookups),
                Err("the cable is a Windows default playback device")
            );
        }

        assert_eq!(
            check_default_lookups(
                "{cable}",
                &[
                    DefaultLookup::Endpoint("{speakers}"),
                    DefaultLookup::Error,
                    DefaultLookup::NotFound,
                ]
            ),
            Err("could not check default outputs")
        );
    }

    #[test]
    fn matching_sample_requires_exact_agreement_across_mix_playback_and_recording() {
        let m = mix(48_000, 2);
        let ok = Some((48_000, 2, SampleFormat::Int16));
        assert_eq!(
            matching_sample(&m, ok, ok, "mismatch"),
            Ok(SampleFormat::Int16)
        );
        assert_eq!(
            matching_sample(&m, ok, Some((48_000, 1, SampleFormat::Int16)), "mismatch"),
            Err("mismatch")
        );
        assert_eq!(
            matching_sample(&m, ok, Some((44_100, 2, SampleFormat::Int16)), "mismatch"),
            Err("mismatch")
        );
        assert_eq!(
            matching_sample(&m, ok, Some((48_000, 2, SampleFormat::Int24)), "mismatch"),
            Err("mismatch")
        );
        assert_eq!(
            matching_sample(&mix(44_100, 2), ok, ok, "mismatch"),
            Err("mismatch")
        );
        assert_eq!(matching_sample(&m, ok, None, "mismatch"), Err("mismatch"));
    }

    #[test]
    fn parse_device_format_handles_pcm_float_and_extensible_blobs() {
        assert_eq!(
            parse_device_format(&wfex(1, 48_000, 2, 16)),
            Some((48_000, 2, SampleFormat::Int16))
        );
        assert_eq!(
            parse_device_format(&wfex(3, 48_000, 2, 32)),
            Some((48_000, 2, SampleFormat::Float32))
        );
        assert_eq!(
            parse_device_format(&wfext(48_000, 2, 32, 24, KSDATAFORMAT_SUBTYPE_PCM)),
            Some((48_000, 2, SampleFormat::Int24In32))
        );
        // wValidBitsPerSample == 0 means all container bits are valid.
        assert_eq!(
            parse_device_format(&wfext(48_000, 2, 16, 0, KSDATAFORMAT_SUBTYPE_PCM)),
            Some((48_000, 2, SampleFormat::Int16))
        );
        assert_eq!(
            parse_device_format(&wfext(96_000, 1, 32, 32, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)),
            Some((96_000, 1, SampleFormat::Float32))
        );
        // Truncated or unsupported formats fail closed.
        assert_eq!(parse_device_format(&[0u8; 4]), None);
        assert_eq!(parse_device_format(&wfex(1, 48_000, 2, 8)), None);
        assert_eq!(
            parse_device_format(&wfext(48_000, 2, 16, 16, windows::core::GUID::zeroed())),
            None
        );
    }
}
