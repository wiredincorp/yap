//! Setting up and checking virtual cables: whether each side is turned on, its
//! format and its level, and putting right what stops other apps from hearing
//! yap through it.
//!
//! Reading uses the documented MMDevice API and changes nothing. Turning an
//! endpoint on and changing its format have no documented API; they go through
//! IPolicyConfig, the interface the Windows Sound control panel uses, and only
//! when the user picks a cable or presses Fix. A refusal is reported, so the
//! same change can be made in Windows' sound settings.
//!
//! Every call blocks on COM; none may run on an audio thread.

use serde::Serialize;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_EXCLUSIVE, DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED,
    EDataFlow, ERole, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eCapture, eCommunications,
    eConsole, eMultimedia, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::cable::{copies_raw, is_cable_device, split_name};
use crate::com::{ComApartment, describe, endpoint_id, friendly_name};
use crate::passthrough::device_format;
use crate::windows_output::{IPolicyConfig, POLICY_CONFIG_CLIENT};

/// One side of a cable, as Windows has it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CableSide {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// 0 when Windows does not say.
    pub sample_rate: u32,
    pub channels: u16,
    pub bits: u16,
    /// How far the level is from passing sound unchanged. `None` when it could
    /// not be read, such as while the side is turned off.
    pub level_db: Option<f32>,
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProblemKind {
    /// Turned off in Windows.
    Off,
    /// The sides have different formats, which garbles the sound.
    Format,
    Muted,
    Level,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub kind: ProblemKind,
    pub message: String,
}

/// A virtual cable: what is played into `playback` comes out of `recording`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CableState {
    pub name: String,
    pub playback: CableSide,
    pub recording: CableSide,
    /// What stops other apps from hearing yap clearly, worst first.
    pub problems: Vec<Problem>,
}

/// Every installed cable, also ones turned off in Windows. Changes nothing.
pub fn list() -> Result<Vec<CableState>, String> {
    let _apartment = ComApartment::enter()?;
    Windows::open()?.cables()
}

/// Turns the cable of `playback_id` on, gives both sides a format they share
/// and resets their levels, each only when needed. The Windows default devices
/// stay what they were. `keep` are the defaults from before the cable was
/// installed: where its setup made the cable the default instead, they return.
pub fn prepare(playback_id: &str, keep: &[String]) -> Result<CableState, String> {
    let _apartment = ComApartment::enter()?;
    prepare_on(&Windows::open()?, playback_id, keep)
}

type Defaults = Vec<(EDataFlow, ERole, String)>;

/// What setting up a cable asks of Windows, so it can be tested without it.
trait Endpoints {
    fn cables(&self) -> Result<Vec<CableState>, String>;
    fn enable(&self, side: &CableSide) -> Result<(), String>;
    fn match_formats(&self, cable: &CableState) -> Result<(), String>;
    fn reset_level(&self, side: &CableSide) -> Result<(), String>;
    fn defaults(&self) -> Defaults;
    fn set_default(&self, role: ERole, id: &str) -> Result<(), String>;
}

fn prepare_on(
    windows: &impl Endpoints,
    playback_id: &str,
    keep: &[String],
) -> Result<CableState, String> {
    let find = || {
        windows
            .cables()?
            .into_iter()
            .find(|cable| cable.playback.id.eq_ignore_ascii_case(playback_id))
            .ok_or_else(|| "the cable is not installed any more".to_owned())
    };
    let mut cable = find()?;
    if !(cable.playback.enabled && cable.recording.enabled) {
        // Windows tends to make a device that appears its default, and a cable
        // as the default speakers or microphone would surprise the user.
        let before = windows.defaults();
        let turned_on = [&cable.playback, &cable.recording]
            .into_iter()
            .filter(|side| !side.enabled)
            .try_for_each(|side| windows.enable(side));
        let after = windows.defaults();
        for (flow, role, id) in before {
            let moved = after
                .iter()
                .any(|(f, r, now)| *f == flow && *r == role && *now != id);
            if moved {
                windows.set_default(role, &id)?;
            }
        }
        turned_on?;
        cable = find()?;
    }
    if !keep.is_empty() {
        let ours = [&cable.playback.id, &cable.recording.id];
        for (flow, role, id) in windows.defaults() {
            // An ID says which way it goes: "{0.0.0..." plays, "{0.0.1..." records.
            let before = keep
                .iter()
                .find(|kept| records(kept) == (flow == eCapture) && !ours.contains(kept));
            if ours.contains(&&id)
                && let Some(before) = before
            {
                windows.set_default(role, before)?;
            }
        }
    }
    if has(&cable, ProblemKind::Format) {
        windows.match_formats(&cable)?;
        cable = find()?;
    }
    for side in [&cable.playback, &cable.recording] {
        if side.muted || side.level_db.is_some_and(level_is_off) {
            windows.reset_level(side)?;
        }
    }
    find()
}

fn records(id: &str) -> bool {
    id.starts_with("{0.0.1.")
}

fn has(cable: &CableState, kind: ProblemKind) -> bool {
    cable.problems.iter().any(|problem| problem.kind == kind)
}

/// Any boost distorts; a small cut may be on purpose.
fn level_is_off(level: f32) -> bool {
    !(-6.0..=0.5).contains(&level)
}

fn problems(name: &str, playback: &CableSide, recording: &CableSide) -> Vec<Problem> {
    let mut found = Vec::new();
    let mut add = |kind, message| found.push(Problem { kind, message });
    if !(playback.enabled && recording.enabled) {
        add(
            ProblemKind::Off,
            format!("{name} is turned off in Windows, so other apps can't hear yap"),
        );
    }
    let format = |side: &CableSide| (side.sample_rate, side.channels, side.bits);
    if copies_raw(split_name(&playback.name).1)
        && playback.sample_rate > 0
        && recording.sample_rate > 0
    {
        if format(playback) != format(recording) {
            add(
                ProblemKind::Format,
                format!(
                    "The two sides of {name} have different formats ({} and {}), which garbles your voice",
                    describe_format(playback),
                    describe_format(recording)
                ),
            );
        } else if playback.channels != 2 {
            add(
                ProblemKind::Format,
                format!(
                    "{name} is set to {}, and it needs stereo",
                    describe_format(playback)
                ),
            );
        }
    }
    for (side, which) in [(playback, "playback"), (recording, "microphone")] {
        if side.muted {
            add(
                ProblemKind::Muted,
                format!("The {which} side of {name} is muted in Windows"),
            );
        } else if let Some(level) = side.level_db.filter(|level| level_is_off(*level)) {
            let (how, what) = if level > 0.0 {
                ("high", "distorts your voice")
            } else {
                ("low", "makes you quiet")
            };
            add(
                ProblemKind::Level,
                format!(
                    "The {which} level of {name} is {:.0} dB too {how}, which {what}",
                    level.abs()
                ),
            );
        }
    }
    found
}

fn describe_format(side: &CableSide) -> String {
    let layout = match side.channels {
        1 => "mono".to_owned(),
        2 => "stereo".to_owned(),
        count => format!("{count} channels"),
    };
    format!(
        "{} kHz {}-bit {layout}",
        f64::from(side.sample_rate) / 1000.0,
        side.bits
    )
}

/// Pairs the sides that belong to one cable.
fn pair(playback: Vec<CableSide>, recording: &[CableSide]) -> Vec<CableState> {
    let recordings: Vec<(String, String)> = recording
        .iter()
        .map(|side| (side.id.clone(), side.name.clone()))
        .collect();
    let mut cables: Vec<CableState> = Vec::new();
    for side in playback {
        let Some(other) = crate::cable::recording_side(&side.name, &recordings)
            .and_then(|id| recording.iter().find(|other| other.id == id))
        else {
            continue;
        };
        let (label, device) = split_name(&side.name);
        // Windows numbers a second device of the same name: "2- Cable".
        let device = match device.split_once("- ") {
            Some((number, rest)) if number.bytes().all(|b| b.is_ascii_digit()) => rest,
            _ => device,
        };
        let lines = recording
            .iter()
            .filter(|other| split_name(&other.name).1 == split_name(&side.name).1)
            .count();
        let name = if lines > 1 {
            format!("{device} · {label}")
        } else {
            device.to_owned()
        };
        cables.push(CableState {
            problems: problems(&name, &side, other),
            name,
            playback: side,
            recording: other.clone(),
        });
    }
    cables
}

struct Windows {
    enumerator: IMMDeviceEnumerator,
}

impl Windows {
    /// COM must be initialized on the calling thread.
    fn open() -> Result<Self, String> {
        // SAFETY: COM is initialized, as the caller promises.
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map(|enumerator| Self { enumerator })
            .map_err(|error| format!("the device list is unavailable: {}", describe(&error)))
    }

    fn policy() -> Result<IPolicyConfig, String> {
        // SAFETY: COM is initialized on this thread; see `open`.
        unsafe { CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }
            .map_err(|error| format!("Windows' sound settings are closed: {}", describe(&error)))
    }

    fn device(&self, id: &str) -> Result<IMMDevice, String> {
        // SAFETY: COM call on the thread that owns the enumerator.
        unsafe { self.enumerator.GetDevice(&HSTRING::from(id)) }
            .map_err(|error| format!("the device is gone: {}", describe(&error)))
    }

    fn sides(&self, flow: EDataFlow) -> Result<Vec<CableSide>, String> {
        let states = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0);
        // SAFETY: COM calls on the thread that owns the enumerator.
        unsafe {
            let devices = self
                .enumerator
                .EnumAudioEndpoints(flow, states)
                .map_err(|error| format!("the device list is unavailable: {}", describe(&error)))?;
            let count = devices.GetCount().unwrap_or(0);
            Ok((0..count)
                .filter_map(|index| read_side(&devices.Item(index).ok()?))
                .collect())
        }
    }

    fn supports(&self, id: &str, format: &WAVEFORMATEXTENSIBLE) -> bool {
        let Ok(device) = self.device(id) else {
            return false;
        };
        // SAFETY: COM calls on this thread; `format` outlives them. Exclusive
        // mode asks the driver, as the Sound control panel does for its list.
        unsafe {
            device
                .Activate::<IAudioClient>(CLSCTX_ALL, None)
                .is_ok_and(|client| {
                    client
                        .IsFormatSupported(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            (&raw const *format).cast(),
                            None,
                        )
                        .is_ok()
                })
        }
    }

    fn volume(&self, id: &str) -> Result<IAudioEndpointVolume, String> {
        let device = self.device(id)?;
        // SAFETY: COM call on the thread that owns the device.
        unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|error| format!("the level is unavailable: {}", describe(&error)))
    }
}

impl Endpoints for Windows {
    fn cables(&self) -> Result<Vec<CableState>, String> {
        Ok(pair(self.sides(eRender)?, &self.sides(eCapture)?))
    }

    fn enable(&self, side: &CableSide) -> Result<(), String> {
        let id = HSTRING::from(side.id.as_str());
        // SAFETY: `id` is NUL-terminated and outlives the call.
        unsafe { Self::policy()?.SetEndpointVisibility(PCWSTR(id.as_ptr()), 1) }
            .ok()
            .map_err(|error| {
                format!(
                    "Windows did not turn on {}: {}",
                    side.name,
                    describe(&error)
                )
            })
    }

    fn match_formats(&self, cable: &CableState) -> Result<(), String> {
        let format = wave_format(48_000, 2, 16);
        let sides = [&cable.playback, &cable.recording];
        if !sides.iter().all(|side| self.supports(&side.id, &format)) {
            return Err(format!(
                "{} does not take 48 kHz 16-bit stereo. Give both sides the same format in Windows' sound settings",
                cable.name
            ));
        }
        // Windows mixes in 32-bit float at the device's rate and layout.
        let mix = wave_format(48_000, 2, 32);
        let policy = Self::policy()?;
        for side in sides {
            let id = HSTRING::from(side.id.as_str());
            // SAFETY: the ID and both formats outlive the call.
            unsafe {
                policy.SetDeviceFormat(
                    PCWSTR(id.as_ptr()),
                    (&raw const format).cast(),
                    (&raw const mix).cast(),
                )
            }
            .ok()
            .map_err(|error| {
                format!(
                    "Windows did not change the format of {}: {}",
                    side.name,
                    describe(&error)
                )
            })?;
        }
        Ok(())
    }

    fn reset_level(&self, side: &CableSide) -> Result<(), String> {
        let volume = self.volume(&side.id)?;
        let normal = normal_level(&volume);
        // SAFETY: COM calls on the thread that activated the interface.
        unsafe {
            volume
                .SetMasterVolumeLevel(normal, &GUID::zeroed())
                .and_then(|()| volume.SetMute(false, &GUID::zeroed()))
        }
        .map_err(|error| {
            format!(
                "Windows did not reset the level of {}: {}",
                side.name,
                describe(&error)
            )
        })
    }

    fn defaults(&self) -> Defaults {
        let mut found = Vec::new();
        for flow in [eRender, eCapture] {
            for role in [eConsole, eMultimedia, eCommunications] {
                // Fails when there is no device at all.
                // SAFETY: COM call on the thread that owns the enumerator.
                if let Some(id) = unsafe { self.enumerator.GetDefaultAudioEndpoint(flow, role) }
                    .ok()
                    .and_then(|device| endpoint_id(&device))
                {
                    found.push((flow, role, id));
                }
            }
        }
        found
    }

    fn set_default(&self, role: ERole, id: &str) -> Result<(), String> {
        let id = HSTRING::from(id);
        // SAFETY: `id` is NUL-terminated and outlives the call.
        unsafe { Self::policy()?.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role) }
            .ok()
            .map_err(|error| {
                format!(
                    "Windows changed your default device and did not change it back: {}",
                    describe(&error)
                )
            })
    }
}

/// The level that passes sound unchanged, within what the device can do.
fn normal_level(volume: &IAudioEndpointVolume) -> f32 {
    let (mut min, mut max, mut step) = (0.0f32, 0.0f32, 0.0f32);
    // SAFETY: COM call on the thread that activated the interface.
    match unsafe { volume.GetVolumeRange(&mut min, &mut max, &mut step) } {
        Ok(()) if min <= max => 0.0f32.clamp(min, max),
        _ => 0.0,
    }
}

fn read_side(device: &IMMDevice) -> Option<CableSide> {
    let name = friendly_name(device)?;
    if !is_cable_device(split_name(&name).1) {
        return None;
    }
    // SAFETY: COM calls on the thread that owns `device`.
    let enabled = unsafe { device.GetState() }.ok()? == DEVICE_STATE_ACTIVE;
    let (sample_rate, channels, bits) = device_format(device)
        .map_or((0, 0, 0), |(rate, channels, sample)| {
            (rate, channels, sample.bytes() as u16 * 8)
        });
    let (mut level_db, mut muted) = (None, false);
    // SAFETY: as above.
    if enabled
        && let Ok(volume) = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
    {
        // SAFETY: as above.
        unsafe {
            level_db = volume
                .GetMasterVolumeLevel()
                .ok()
                .map(|level| level - normal_level(&volume));
            muted = volume.GetMute().is_ok_and(|muted| muted.as_bool());
        }
    }
    Some(CableSide {
        id: endpoint_id(device)?,
        name,
        enabled,
        sample_rate,
        channels,
        bits,
        level_db,
        muted,
    })
}

/// 16-bit integer, or 32-bit float.
fn wave_format(rate: u32, channels: u16, bits: u16) -> WAVEFORMATEXTENSIBLE {
    let block = channels * bits / 8;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: bits,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: bits,
        },
        dwChannelMask: 0x3,
        SubFormat: if bits == 32 {
            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            KSDATAFORMAT_SUBTYPE_PCM
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn side(name: &str) -> CableSide {
        CableSide {
            id: name.into(),
            name: name.into(),
            enabled: true,
            sample_rate: 48_000,
            channels: 2,
            bits: 16,
            level_db: Some(0.0),
            muted: false,
        }
    }

    const PLAY: &str = "Speakers (Steam Streaming Microphone)";
    const RECORD: &str = "Microphone (Steam Streaming Microphone)";

    /// Stand-in endpoints: these tests change nothing in Windows.
    struct Fake {
        sides: RefCell<(CableSide, CableSide)>,
        defaults: RefCell<Defaults>,
        refuse_format: bool,
    }

    impl Fake {
        fn new(playback: CableSide, recording: CableSide) -> Self {
            Self {
                sides: RefCell::new((playback, recording)),
                defaults: RefCell::new(vec![
                    (eRender, eConsole, "headphones".into()),
                    (eCapture, eConsole, "mic".into()),
                ]),
                refuse_format: false,
            }
        }

        fn change(&self, id: &str, change: impl Fn(&mut CableSide)) {
            let mut sides = self.sides.borrow_mut();
            let (playback, recording) = &mut *sides;
            for side in [playback, recording] {
                if side.id == id {
                    change(side);
                }
            }
        }
    }

    impl Endpoints for Fake {
        fn cables(&self) -> Result<Vec<CableState>, String> {
            let (playback, recording) = self.sides.borrow().clone();
            Ok(pair(vec![playback], &[recording]))
        }
        fn enable(&self, side: &CableSide) -> Result<(), String> {
            self.change(&side.id, |side| side.enabled = true);
            // Windows makes the new device its default.
            for (flow, _, id) in &mut *self.defaults.borrow_mut() {
                if (*flow == eRender) == (side.id == PLAY) {
                    *id = side.id.clone();
                }
            }
            Ok(())
        }
        fn match_formats(&self, cable: &CableState) -> Result<(), String> {
            if self.refuse_format {
                return Err("refused".into());
            }
            for side in [&cable.playback, &cable.recording] {
                self.change(&side.id, |side| {
                    (side.sample_rate, side.channels, side.bits) = (48_000, 2, 16);
                });
            }
            Ok(())
        }
        fn reset_level(&self, side: &CableSide) -> Result<(), String> {
            self.change(&side.id, |side| {
                (side.level_db, side.muted) = (Some(0.0), false);
            });
            Ok(())
        }
        fn defaults(&self) -> Defaults {
            self.defaults.borrow().clone()
        }
        fn set_default(&self, role: ERole, id: &str) -> Result<(), String> {
            let flow = if id == "mic" { eCapture } else { eRender };
            for (f, r, now) in &mut *self.defaults.borrow_mut() {
                if *f == flow && *r == role {
                    *now = id.to_owned();
                }
            }
            Ok(())
        }
    }

    #[test]
    fn a_broken_cable_is_put_right_and_the_defaults_stay() {
        let mut playback = side(PLAY);
        playback.enabled = false;
        playback.sample_rate = 44_100;
        let mut recording = side(RECORD);
        recording.channels = 1;
        recording.level_db = Some(30.0);
        let fake = Fake::new(playback, recording);
        let before = fake.cables().unwrap().remove(0);
        let kinds: Vec<_> = before.problems.iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            [ProblemKind::Off, ProblemKind::Format, ProblemKind::Level]
        );
        assert!(before.problems[1].message.contains("44.1 kHz"));

        let after = prepare_on(&fake, PLAY, &[]).unwrap();
        assert!(after.problems.is_empty(), "{:?}", after.problems);
        let defaults: Vec<_> = fake.defaults().into_iter().map(|d| d.2).collect();
        assert_eq!(defaults, ["headphones", "mic"]);
    }

    #[test]
    fn a_new_cable_gives_the_defaults_back() {
        let fake = Fake::new(side(PLAY), side(RECORD));
        *fake.defaults.borrow_mut() = vec![
            (eRender, eConsole, PLAY.into()),
            (eCapture, eConsole, "other".into()),
        ];
        let keep = ["{0.0.1.0}.mic".to_owned(), "{0.0.0.0}.phones".to_owned()];
        prepare_on(&fake, PLAY, &keep).unwrap();
        // Only what the cable took goes back.
        let defaults: Vec<_> = fake.defaults().into_iter().map(|d| d.2).collect();
        assert_eq!(defaults, ["{0.0.0.0}.phones", "other"]);
    }

    #[test]
    fn a_working_cable_is_left_as_it_is() {
        // Both sides at another rate work, and so does a slightly lower level.
        let mut playback = side(PLAY);
        playback.sample_rate = 96_000;
        playback.level_db = Some(-3.0);
        let mut recording = side(RECORD);
        recording.sample_rate = 96_000;
        let fake = Fake::new(playback, recording);
        let after = prepare_on(&fake, PLAY, &[]).unwrap();
        assert_eq!(after.playback.sample_rate, 96_000);
        assert_eq!(after.playback.level_db, Some(-3.0));
        assert!(after.problems.is_empty());
    }

    #[test]
    fn a_refusal_and_a_missing_cable_are_reported() {
        let mut playback = side(PLAY);
        playback.sample_rate = 44_100;
        let mut fake = Fake::new(playback, side(RECORD));
        fake.refuse_format = true;
        assert_eq!(prepare_on(&fake, PLAY, &[]).unwrap_err(), "refused");
        assert!(prepare_on(&fake, "gone", &[]).is_err());
    }

    #[test]
    fn cables_that_convert_may_differ_and_new_vb_cables_pair() {
        let mut input = side("CABLE Input (2- VB-Audio Virtual Cable)");
        input.sample_rate = 44_100;
        let wide = side("CABLE In 16 Ch (2- VB-Audio Virtual Cable)");
        let output = side("CABLE Output (2- VB-Audio Virtual Cable)");
        let cables = pair(vec![input, wide], &[output]);
        assert_eq!(cables.len(), 2);
        assert_eq!(cables[0].name, "VB-Audio Virtual Cable");
        assert!(cables[0].problems.is_empty(), "{:?}", cables[0].problems);
    }

    /// Reads the real cables, if there are any; it changes nothing.
    #[test]
    fn real_cables_can_be_listed() {
        for cable in list().expect("Windows lists its devices") {
            assert!(!cable.playback.id.is_empty() && !cable.recording.id.is_empty());
        }
    }
}
