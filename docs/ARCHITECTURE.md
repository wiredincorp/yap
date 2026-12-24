# yap architecture and milestone plan

Product name is yap; legacy identifiers/data paths remain compatible.

Status: M2 implemented (2026-11-16); see [M2 operation and validation](M2.md). M1 hardware acceptance gates remain open. Platform facts below were checked
against primary documentation on that date; each has its source next to it.

## 1. Shape of the system

Three components, three failure domains. Audio never leaves the engine process
except through Windows audio endpoints.

```
┌──────────────────────┐   control pipe    ┌───────────────────────────────────────────┐
│ yap.exe              │  JSON lines, v2   │ yap-engine.exe (Rust)                     │
│ GPUI / Rust          │◄─────────────────►│                                           │
│ UI only, no audio    │   meters: shared  │  mic ─► capture ─► DSP chain ─► sinks     │
└──────────────────────┘   memory (M2)     │  (WASAPI)        EQ, VST3…     │          │
                                           └────────────────────────────────┼──────────┘
                                                        monitor (headphones)◄┤
                                                                             ▼
                                              ┌──────────────────────────────────────┐
                                              │ Virtual audio device (separate       │
                                              │ component, kernel driver)            │──► Discord, OBS, games…
                                              │ M3: existing cable  M6: yap's        │    pick it as a microphone
                                              └──────────────────────────────────────┘
```

| Decision | Choice | Why |
|---|---|---|
| UI | GPUI, Rust, one executable | Draws on the GPU and opens about twice as fast as the WinUI app it replaced in 1.6.0-a, with no runtime to install. Shares the language and toolchain of the engine. |
| Engine boundary | Separate **process**, not a DLL in the UI | A crashing plugin must not take the UI down, and the UI must not take the mic down. The real-time thread stays out of a garbage-collected process. The engine can keep running when the window is closed. Cost: one IPC seam, which only carries control traffic. |
| Control IPC | Named pipe, one JSON object per line, request/response plus server events | Trivial to debug and to speak from any language. Not on the audio path, so its speed does not matter. |
| Meter data | Lock-free shared-memory block the UI polls at display rate (M2) | Keeps high-rate data off the pipe and keeps the audio thread from ever waiting on the UI. |
| Audio I/O | WASAPI shared mode, event-driven, `IAudioClient3`; exclusive mode as a later per-device option | Shared mode coexists with other apps. `IAudioClient3` gets below 10 ms where the driver allows it. |
| Plugins | VST3 via the `vst3` crate, hosted in the engine process; scanning in a throwaway child process | In-process hosting has no per-buffer IPC cost. Scanning is where plugins crash most, so it is isolated. Per-plugin sandbox processes are an option to measure in M4, not a default. |
| Plugin editors | Windows owned by the engine process, embedded as child windows of the UI's window or opened separately | A VST3 editor must live in the process that hosts the plugin. The engine parents it to the UI's window and clips it to the space the UI reserves, as plugin bridges do; see [VST3-HOSTING.md](VST3-HOSTING.md). |
| Virtual microphone | An `OutputSink` in the engine. First sink renders to any existing virtual cable; a yap driver replaces it later | Proves the whole product before taking on a kernel driver and its signing cost. |

### Real-time rules (apply from M1)

The audio thread never allocates, locks, logs, or makes a blocking call. It
talks to the rest of the engine through lock-free queues and atomics. Chain
edits build a new chain off-thread and hand it over by pointer swap. The thread
runs under MMCSS (`Pro Audio`), as Microsoft recommends for low-latency WASAPI
clients.

**Vocal effects** ([`space`](../engine/micchain-core/src/space/mod.rs),
[`saturation`](../engine/micchain-core/src/saturation.rs),
[`character`](../engine/micchain-core/src/character.rs)). Reverb, delay and doubler are sends:
the output is the untouched voice plus the wet sound times `mix`, so none of them adds latency.
Neighbours marked `parallel` each hear the voice from before the first of them. Their buffers are
far too large to build twice for one moved slider, so an edit hands the running effect to the new
chain and its tail goes on. Saturation uses first-order antiderivative antialiasing instead of
oversampling: a sixth of a sample of delay, and folded tones below 20 kHz stay 50 dB under a loud
5 kHz tone. The six vocal chains are data
([`vocal-chains.json`](../assets/vocal-chains.json)), tested against the loudness of the
Clean voice preset. `cargo run --release -p micchain-core --example vocal_report` prints what each
costs.

Capture and render endpoints on different hardware run on different clocks, so
any sink on another device needs drift compensation (adaptive resampling). It uses a windowed-sinc resampler (flat to 18 kHz) steered by measured delay; see section 9. A
driver we own can follow the engine's clock instead, which removes that
resampler from the virtual-mic path. That is a concrete latency and quality
argument for M6.

## 2. Verified platform facts

### Windows audio

- Shared-mode clients get a 10 ms buffer by default. `IAudioClient3`
  (`GetSharedModeEnginePeriod`, `InitializeSharedAudioStream`) lets a client ask
  for a smaller period **only if the device driver reports one**. The inbox HD
  Audio driver supports 128 to 480 frames at 48 kHz (2.67 to 10 ms).
  [Low latency audio](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio)
- If one client requests a small period, every client on that endpoint and mode
  moves to it, and Windows returns to 10 ms when that client stops. Same source.
- The Windows 10+ audio engine itself adds about 1.3 ms on render and about 0 ms
  on capture. Same source.
- Raw mode (`AUDCLNT_STREAMOPTIONS_RAW`) bypasses OEM capture effects and can
  lower latency, but Microsoft advises against it unless the consequences are
  understood. It will be a per-device option, off by default. Same source.
- Microsoft recommends tagging low-latency work as `Audio` or `ProAudio` through
  MMCSS / the real-time work queue API. Same source.
- **Measured on the development machine:** a Focusrite USB interface at 192 kHz
  reports minimum = default = 1920 frames, exactly 10 ms. On devices like this,
  shared mode cannot go below 10 ms per direction no matter what MicChain does.
  The engine already reports this per device (`sharedPeriod`), and the
  benchmarks must record it.

### VST3

- The VST 3 SDK is **MIT licensed since 3.8** (October 2025). No agreement to
  sign, no fee. The GPLv3 / proprietary dual license is gone. Using the VST name
  or logo is optional and subject to Steinberg's trademark guidelines.
  [VST 3 license](https://steinbergmedia.github.io/vst3_dev_portal/pages/VST+3+Licensing/VST3+License.html)
- Windows scan locations, in priority order: `%LOCALAPPDATA%\Programs\Common\VST3`,
  `%ProgramFiles%\Common Files\VST3`, then `<app folder>\VST3`. First match per
  processor UID wins. Folders may contain links and shortcuts.
  [Plug-in locations](https://steinbergmedia.github.io/vst3_dev_portal/pages/Technical+Documentation/Locations+Format/Plugin+Locations.html)
- Rust bindings: the [`vst3`](https://github.com/coupler-rs/vst3-rs) crate,
  0.3.0 (2025-12-07), MIT OR Apache-2.0, generated from the C++ headers. It is
  unsafe, low-level COM, with no hosting layer, so MicChain writes its own host.
  0.3.0 tracks VST 3 SDK 3.8.0: its generated `src/bindings.rs` sets
  `SDKVersionString` to `"VST 3.8.0"` (`SDKVersionMajor` 3, `SDKVersionMinor`
  8, `SDKVersionSub` 0). It needs neither the SDK nor libclang at build time:
  the bindings ship pregenerated in the crate source, its packaged `Cargo.toml`
  has `build = false`, and its only dependency is `com-scrape-types` 0.1.1,
  which has none. Its CHANGELOG for 0.3.0 says "It is no longer necessary for
  users to supply a copy of the VST 3 SDK when building the crate"; 0.2.0 still
  ran bindgen from `build.rs`. Source: `Cargo.lock` (vst3 0.3.0, checksum
  `e31e3fe7…b6bf`) and the registry copy of the crate (git `2d86c81`), checked
  2026-11-17.
- The ASIO SDK is GPLv3 and is therefore excluded by the dependency policy.

### Virtual audio drivers and signing

- There is no user-mode way to add an audio endpoint. ACX, Microsoft's current
  audio driver framework, is "built using the Kernel Mode Driver Framework
  (KMDF) and not the User Mode Driver Framework (UMDF)".
  [ACX overview](https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/acx-audio-class-extensions-overview)
- A kernel driver loads on stock Windows 11 only with a Microsoft signature from
  the Hardware Dev Center. Both routes need a Hardware Developer Program account
  with an **EV code-signing certificate**.
  [Code signing requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/code-signing-reqs)
- **Attestation signing** needs no HLK testing, but Microsoft's page (dated
  2026-03-23) now describes it as "for testing purposes only". Attested drivers
  cannot go to Windows Update for retail audiences. The same page's table still
  lists attestation-signed drivers as accepted by Windows 10 and later desktop.
  So an attested driver installs from our own installer today, but this is not
  a route Microsoft documents for retail distribution.
  [Driver signing options](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings)
- The supported retail route is **WHCP certification**: pass the HLK test suite,
  then get dashboard-signed. Same source.
- Not verified here: SignPath-style open-source signing gives Authenticode
  signatures, which suit the app and installer but do not make a kernel driver
  loadable. HVCI (memory integrity) compatibility requirements also need
  checking in M6.

## 3. Virtual microphone plan

**M3: use an existing virtual cable.** The engine renders the processed signal
to the cable's playback endpoint. Other apps select the cable's recording
endpoint as their microphone. yap identifies installed cables by device name,
sets one up in a single step (enable, match formats where the cable copies
without converting, reset levels, route) and keeps checking it; it uses actual
Windows device names. When the microphone, the cable's two sides and the
48 kHz most apps use differ, the card names each conversion and its cost
(`RateMatch`). It never changes a Windows format for that; its only button
switches yap's output to a cable that already matches. No cable is bundled.

| Candidate | License | Notes |
|---|---|---|
| [VB-CABLE](https://vb-audio.com/Cable/) | Donationware, closed source | Production-signed and widely installed. Its [licensing page](https://vb-audio.com/Services/licensing.htm) allows passing the package on unchanged with its name, origin and donation notice, so the app downloads VB-Audio's own package (pinned by SHA-256), opens VB-Audio's own setup and shows the notice. A+B and C+D may not be passed on: link only. |
| [Virtual-Audio-Driver](https://github.com/VirtualDrivers/Virtual-Audio-Driver) | MIT, with MS-PL sample code | SysVAD-derived speaker + microphone. Its README describes the build as beta and requiring test-signing mode, with no published releases. Useful as reference code, not as something end users can install. |

Cost of this phase: an extra device name the user has to understand, the
cable's own buffering, and drift compensation between two clocks.

**M6: yap Virtual Mic driver, unsigned development build.** On 2026-11-16 the
user authorized WDK installation and kernel development after the initial design
and prototype. The sample-derived WaveRT implementation now builds separately;
installation, runtime acceptance and signing remain open. See the
[driver design](../driver/DESIGN.md) and [build instructions](../driver/README.md).
Current shape:

- Separate component in `driver/`, own license, own installer, own versioning.
  It shares nothing with the engine but a small documented interface.
- Start from Microsoft's samples (SimpleAudioSample / SysVAD on PortCls, or the
  ACX sample). They are MS-PL, which is one reason the driver is licensed
  separately.
- Expose "yap Virtual Mic" capture (48 kHz mono PCM16) and visible "yap Send"
  render (48 kHz stereo PCM16), bridged inside the driver. The engine uses its
  existing WASAPI output path; no private IOCTL or user/kernel feed ABI is added.
- Signing needs a legal entity, an EV certificate, and Hardware Developer
  Program registration. Target WHCP; treat attestation as an interim measure
  with the caveat above.

Other open-source projects are stuck on the same signing cost
([AudioRouter](https://github.com/MrDesjardins/audiorouter) is funding an EV
certificate through sponsorship for its own SysVAD-derived driver). A shared,
separately maintained virtual-mic driver is worth raising with them.

## 4. Control protocol (M0/M1 reference)

Current M2 protocol and meter ABI: [M2.md](M2.md). The original M0/M1 messages remain except for pipe meter events, which moved to shared memory.

Transport: named pipe `\\.\pipe\MicChain.Engine.v2.s<sessionId>`, byte mode, local clients
only. One UTF-8 JSON object per line. Presets have no size limit; a request
line past 1 GiB only means a broken client, and closes it. Engines without `presets.large.v1` accept at most 64 KiB.

```
request   {"id": 1, "method": "devices.list", "params": {}}
response  {"id": 1, "result": {...}}
          {"id": 1, "error": {"code": "unknown_method", "message": "..."}}
event     {"event": "devices.changed", "data": {...}}
```

| Method / event | Payload |
|---|---|
| `engine.hello` | `{engine, version, protocol, pid}`. Clients must check `protocol`. |
| `devices.list` | `{devices: [{id, name, flow, isDefault, isDefaultCommunications, mixFormat, sharedPeriod}]}` |
| event `devices.changed` | Same payload as `devices.list`; always the full list. |

Rules: `id` is chosen by the client and echoed. A malformed line gets an error
with `id: null` and the connection stays open. Clients ignore unknown events and
unknown fields. Any change a v1 client could not ignore bumps the version and
the pipe name. A second engine cannot claim a pipe that is already served.

M1 hardening: session-scoped pipe name, explicit protected ACL granting access only to the current user and LocalSystem, remote clients rejected, and first-instance ownership enforced. These restrict access; control clients running as the same user remain trusted.

## 5. Milestones

Each milestone ends runnable, with its exit test automated where possible.

| | Scope | Exit criteria |
|---|---|---|
| **M0** ✅ | Repo layout, Rust engine process, control protocol, WinUI shell, device enumeration with live updates, license policy | UI starts the engine and lists real devices. Protocol covered by tests on both sides. |
| **M1** | Passthrough: mic capture to a monitor output. `IAudioClient3`, MMCSS, format conversion, device-loss recovery. Engine outlives the UI (tray, single instance). Logging, settings file, pipe hardening. Latency and glitch counters exposed over the protocol. First benchmark harness. | 60-minute soak with zero dropouts on an idle machine. Measured round-trip latency reported next to the device's minimum period. |
| **M2** | Built-in DSP chain: gain, high-pass, parametric EQ, gate, compressor, limiter. Per-effect and global bypass. Meters over shared memory. Presets as versioned JSON. Chain editor in the UI. | Chain edits and preset switches while live cause no dropouts. Preset round-trips byte-for-byte. |
| **M3** | Virtual microphone through an existing cable: output sink selection, drift compensation, guided setup. | Discord and OBS record the processed mic for 60 minutes with no audible artefacts or drift. |
| **M4** | VST3 hosting: out-of-process scan, load, process, parameter and state save/restore, editor windows, bypass, crash recovery with automatic plugin quarantine. | A defined set of free VST3 plugins loads, processes, and restores state. A deliberately crashing plugin does not lose the mic for more than a restart. |
| **M5** | Published benchmarks against Wave Link 3, MicVST, and AudioRouter. Installer, app signing, generated third-party notices, CI. | Benchmark scripts and raw results in the repo and reproducible by a third party. |
| **M6** | yap Virtual Mic driver (gated, see section 3). | Reviewed design, signed driver, installs on stock Windows 11 with Secure Boot. |

## 6. Benchmark plan

Low latency and low CPU are numbers to publish, not claims to make. Scripts and
raw results live in `bench/`. Every run records the hardware, Windows build,
driver versions, sample rate, device minimum period, power plan, and the exact
version of each product.

| Metric | Method |
|---|---|
| Added latency | Loop an interface output into its input with a cable. Play impulses, capture them at the product's virtual-mic output, and take the offset by cross-correlation. Report median and p99 of 200 impulses, minus the same loop with no product in the path. |
| CPU cost | Total CPU time of every process the product runs, per second of audio, from ETW or `GetProcessTimes`. Measured idle and under load. |
| Stability under load | Feed a continuous sine; count dropouts and phase discontinuities at the output over 30 minutes while a fixed all-core CPU stressor runs, and again during a repeatable game benchmark. |
| Footprint | Private working set and cold-start time to first processed audio. |

All products run the same chain (the same free VST3 EQ and compressor), at
48 kHz, on the same devices, each at its lowest stable buffer and at 10 ms.

Comparators as of 2026-11-16:

- **Elgato Wave Link 3** (free, closed source): VST3 effects per input, up to
  five output mixes.
- **[MicVST](https://github.com/philipz794/MicVST)** (GPL-3.0, C++/JUCE): one
  mic through a VST3 chain to a virtual cable; WASAPI shared mode; its README
  cites about one 10 ms block of added latency.
- **[AudioRouter](https://github.com/MrDesjardins/audiorouter)** (GPL-3.0-only,
  Rust + Tauri): visual router, one process per plugin, relies on VB-CABLE
  today. This is assumed to be the "AudioRouter" meant; other projects share
  the name.

MicVST and AudioRouter are GPL. They are benchmarked as black boxes and none of
their code is copied into MicChain.

## 7. Licensing

- **Project license: MIT OR Apache-2.0** for the engine and app. Both license texts are in the repository.
- **Dependency policy:** permissive licenses only, enforced by `deny.toml`
  (`cargo deny check`). No GPL, LGPL, or AGPL code in the engine or app. This
  rules out the ASIO SDK and JUCE's open-source tier.
- **Driver:** separate work in `driver/` with its own license, since Microsoft's
  driver samples are MS-PL. Never linked into the engine.
- **Notices:** `THIRD-PARTY-NOTICES.md` lists what ships today. From M5 it is
  generated (`cargo about`) and checked in CI.
- **VST:** include the VST 3 SDK MIT notice once the bindings are used, and
  follow Steinberg's trademark guidelines wherever the VST name or logo appears.
  Users' plugins are never redistributed.

## 8. Repository layout

```
engine/micchain-core/      Rust library: discovery, WASAPI capture/render, gain and sample mapping
engine/micchain-engine/    Rust binary: control protocol, audio controller, tray, settings and soak tool
engine/eq-design/          Rust library: the EQ's filters, for the engine and the app's graph
engine/tune/               Rust library: Tune's pitch tracking and correction, no dependencies
ui-gpui/                   The app: GPUI window, engine client, updater
app/                       The WinUI app used up to 1.5.0-a, no longer built
driver/                    Separate WaveRT driver, shared transport tests and tooling
docs/                      This document
```


## 9. M1 implementation notes

- The UI is single-instance: a named mutex per engine pipe
  ([`instance.rs`](../ui-gpui/src/instance.rs)). A second start brings the open
  window forward and exits.
- Start/stop, full configuration and state requests are available as
  `audio.start`, `audio.stop`, `audio.configure`, and `audio.getState`.
  Every audio response returns `{status, error, settings, streams}`.
  `engine.shutdown` replies before shutting the engine down.
- Nothing a plugin, driver or Windows service does may hold up the engine for
  good. Opening devices gives up after 20 s, closing them after 10 s, the
  monitor and mix outputs after 8 s and listing devices after 10 s
  ([`patience.rs`](../engine/micchain-engine/src/patience.rs)). What finishes
  later is closed again, and the same devices are not tried while an earlier
  try still hangs. Plugins are covered in
  [VST3-HOSTING.md](VST3-HOSTING.md).
- A client's requests are answered in order, but read ahead: `muted` in
  `audio.configure` takes effect when the request arrives, also while an
  earlier one loads a plugin. `audio.getState` answers with the last published
  state when the controller is busy for 4 s; an `audio.state` event follows.
- The app never opens a new input by itself. It remembers the inputs it has
  seen in `ui.json` (`InputsSeen`) and asks once about each new one
  ([`new_input.rs`](../ui-gpui/src/new_input.rs)).
- Configuration fields: `captureDeviceId`, `renderDeviceId` (null follows the
  Windows default), `inputChannels` and `captureChannel` (below),
  `gainDb` (-60 to +24), `muted`, `lowLatency`, `exclusiveCapture`, `exclusiveRender`,
  `asio`, `marginMs` (0 to 50), `cableDelay` (`estimate` or `measure`) and
  `enginePreset` (`auto` or `custom`; engines with `audio.engine.v1`). Under
  `auto` the engine runs its own options and keeps the stored ones for
  `custom`. Changing an option without naming a preset selects `custom`.
  Absent fields are unchanged; explicit null clears a nullable field.
  Enabled intent is changed only by start/stop.
- Input channels (engines with `audio.inputChannels.v1`): `inputChannels` is
  `mono` (the default), `mix` or `stereo`. Mono puts the input `captureChannel`
  names (0-based; null = the first) on both sides; mix averages the first two
  inputs onto both sides, so two full-scale inputs do not clip; stereo takes
  the first two as left and right. The capture side applies it before the
  effects, so the main output, the virtual cable and the monitor all hear the
  same. A device with one channel sounds the same in every mode. On a wider
  device, mix and stereo use the first two channels and mono reaches any of
  them; a channel the stream does not have falls back to the first. The
  capture thread reads the mode from an atomic once per buffer, so switching
  never reopens a WASAPI input. An ASIO input opens all of the endpoint's
  channels for this, and reopens only for a mono input beyond them. A client
  that sends `captureChannel` without `inputChannels` keeps its old meaning:
  a changed number selects mono from that input, a change to null selects
  stereo. The headphone path is a listening path and stays stereo.
  Mono is the default because a microphone is one channel: on an interface
  with two inputs, "as it is" puts it in the left ear only. Settings files
  from before this field get the same default; a saved `captureChannel`
  still selects that input.
- ASIO buffer (engines with `asio.buffer.v1`): `asioBuffer` is `lowest`,
  `balanced` (the default) or `safe`: the driver's smallest, preferred and
  largest buffer from `getBufferSize`. Balanced is the size set in the
  interface's control panel, the only one yap asked for before, and settings
  files without the field get it. The size is given only to `createBuffers`
  of a stream that is not running: a changed choice reopens the path (stop,
  `disposeBuffers`, then a new stream), and a running driver is never reset
  or resized. Some drivers (Focusrite) adopt a requested size for every
  program. A driver that refuses the size is not used and `asioFallback`
  says so. Whenever the input opens a driver, `streams.capture.asioBuffer`
  carries `{min, preferred, max, granularity, choice, frames, stepUp}`;
  `stepUp` is the next choice that is a longer buffer and would still be
  used (not declined as longer than Windows' period). The app counts the
  input's gaps (driver overload messages) and underruns from the meters,
  ignores a stream's first 5 s, and after 3 in 30 s suggests `stepUp`.
- Gain lock (engines with `audio.gainLock.v1`): `gainLock` (default false)
  keeps other apps from moving the Windows level of the input. While it is on
  and the microphone path is enabled, a control-side thread in the engine
  (`micchain_core::gain_lock`, never an audio thread) registers an
  `IAudioEndpointVolumeCallback` on the input endpoint the path uses and puts
  the held level back when another app changes it: at once for the first
  change, then at most every 100 ms while an app keeps moving it. yap's own
  changes carry a context GUID, so their notifications are not answered;
  differences under 0.5% (Windows rounds the level through dB) and mute are
  left alone. The held level is saved as `gainLockLevel`
  (`{deviceId, level}`, 0 to 1): the engine reads it from the input when the
  lock starts without one, and clears it when `gainLock` is turned on or off,
  so turning the lock on holds the level of that moment. A held level is used
  only on the input it was taken on; another input gets its own. Audio state
  carries `gainLock: {deviceId, level, restores, lastRestoredFrom, error}`;
  restores are published at most twice a second.
- Monitor tap (engines with `audio.monitorTap.v1`): `monitorTap` is
  `fullChain` (the default, and what older files get), `skipSlow` or
  `micOnly`. It changes only what the monitor hears; the main output, the
  virtual cable and a sound check's recording always get the whole chain.
  `micOnly` copies the block before any effect. `skipSlow` copies it just
  before the first plugin stage whose node reports latency (read on the
  audio thread, so it follows live latency changes) or the first noise
  suppressor in inline or High quality mode; with neither the monitor hears
  the whole chain.
  While a chain update with a new plugin layout fades in, the copy comes
  from the incoming chain alone. The monitor's mix (below) starts from the
  copy in place of the processed mic. The capture thread reads the
  setting from an atomic once per buffer and copies into a buffer allocated
  before the stream starts, only while a monitor is attached, so changing it
  reopens nothing.
- Effect pages: every built-in effect but the EQ and Tune is described by
  `page()` in [`screens.rs`](../ui-gpui/src/screens.rs) (the values in its
  display, its dials, what a drag sets) and drawn by
  [`scenes.rs`](../ui-gpui/src/scenes.rs). The pictures use the engine's own
  curves, and light up from the level each stage measures at its input
  (`stage_input_db` in the analysis block), kept as one column per 33 ms. A
  mixer channel's chain isn't measured, so its pictures show the settings only.
- Two versions of Tune (`tune.twoVersions` on the effect, default false): the
  chain runs the careful version, 20 ms late, and the monitor hears a branch
  of its own with the quick one. The branch (`PreparedChainData::heard`) is
  the same chain with the plugins, noise suppressors and pitch changes turned
  off, because a plugin instance can't run twice. It starts from a copy of the
  block taken just before Tune, or for `skipSlow` before the first slow effect
  if that comes earlier, so effects before Tune run once and are heard by
  both, and plugins after it only by others. The microphone's `ChainProcessor`
  owns the branch's processor from the start; chain updates bring its next
  chain, and the old one goes back through the same retire queue. Without a
  monitor, or with `micOnly`, the branch doesn't run.
- Direct monitor (engines with `audio.monitorDirect.v1`): with
  `monitorDirect`, an input on ASIO also opens the outputs that belong to the
  monitor's headphones, on the same driver, and the callback that reads the
  mic writes the monitor's mix to them (`passthrough::direct`). What Windows
  plays on the same headphones is added by the interface. Headphones behind the headphone path are reached themselves, so its
  effects don't apply. `streams.capture.direct` says which device it is, and
  `directRefused` why the driver didn't open them; the Windows monitor then
  plays as before. Turning the setting on or off reopens the input, turning
  the monitor on or off doesn't. `audio.delay`'s `monitorMs` covers the way to
  the user's ears: the monitor's path, the effects heard there, and the
  headphone path when the voice goes through it.
- The headphone path captures a spare virtual cable by loopback, runs the
  headphone chain (built-in effects only) and plays on the headphones. With
  `headphones.routeWindowsOutput`, the engine makes the cable the Windows
  default output (both the default and the communications role, through
  IPolicyConfig) once each time the path starts, and puts every role still on
  the cable back when the path stops, fails or the engine exits. Where each
  role played before is saved (`windowsOutputMoved`), so a crash is undone at
  the next start. While the path runs, a monitor that would play on the
  headphones (chosen, or as the Windows default) plays to the cable instead,
  so the user hears their voice through the headphone chain, a few ms later.
  The app calls this chain "effects on what you hear".
- Channels (engines with `channels.v1`): soundboard clips, app groups and an
  optional second input are channels on the mix bus, each with a level, mute,
  meter and its own chain of built-in effects. They are added after the mic
  chain. Settings are in `channels.json`. Design, real-time handover and
  protocol: [ADR 0001](adr/0001-mixer-channels.md).
- Monitor and stream mixes (engines with `mixes.v1`): the mic and each
  channel have a level in the stream (the main output) and in the monitor,
  0 to 1, after the channel's own level. The defaults are the old fixed
  routing: everything in the stream; the mic, soundboard and second input in
  the monitor, app groups not. Levels are atomics the audio thread ramps
  across a piece; the monitor's mix has a buffer made with the bus's player.
  Saved in `channels.json` (`stream`/`monitor` per channel, `mic`). Design:
  [ADR 0002](adr/0002-monitor-and-stream-mix.md). An app is held out of a mix
  whose listeners hear it already: `held` on the channel, worked out in
  `once.rs`. `tools/double-probe.py` counts how often a sound arrives.
- One app, one entry: a program that is only a part of the app that started it
  (`discord_media.exe`, `steamwebhelper.exe`, a WebView2) goes by the name of
  that app everywhere, for its sound is in the app's recording already.
  `same_app.rs` has the rule: the app's folder, its name and its maker. What an
  app merely opened, such as a game or a browser, stays apart. Helpers shared by
  themselves before are taken in by their app at startup (`app_strips::merge`).
- The user's own mixes (engines with `mixes.user.v1`): up to four more mixes,
  each with a level for the mic and every channel and up to four outputs of
  its own, opened like the monitor (shared mode, fed from the capture thread,
  retried on failure). A device carries one mix, and never the main output or
  the monitor. The main mute and output gain apply to every mix. Saved in
  `channels.json` (`mixes`). Design: [ADR 0003](adr/0003-user-mixes.md).
- Global hotkeys live in the engine (`hotkeys.v1`), so they work while the
  window is closed. The app keeps them in ui.json as `Hotkeys` text
  ("Ctrl+Alt+M", "Mouse 4") by action and hands the whole list over with
  `hotkeys.set`; a sound's hotkey carries its file and trim. The engine
  registers keys with `RegisterHotKey` (`MOD_NOREPEAT`) on a thread of its own;
  there is no keyboard or mouse hook. The two side mouse buttons and the
  release of push to talk are read with `GetAsyncKeyState` every 8 ms, only
  while they are needed. The engine carries an action out through the same
  paths as a request and tells the app with a `hotkeys.pressed` event.
- One channel per app (`apps.channels.v1`): `app_strips` gives every shared
  app a channel of its own at startup and whenever sharing changes. An app
  that came from a group starts out with that group's levels and effects. The
  order of the strips belongs to the app (ui.json `MixerOrder`). Apps that are
  not shared have strips too, drawn by the app alone: nothing is recorded from
  them until a level is raised (`idle_apps.rs`; ui.json `MixerApps` has the ones
  the user hid or showed).
- Apps off the speakers (engines with `apps.output.v1`, roadmap F8): process
  loopback hears an app on any output, so the app also keeps playing on its
  own. With `apps.setOutput {enabled, deviceId, deviceName}` (off by default,
  saved in `app-output.json`) and a route's `offSpeakers`, the engine sends
  each marked app to the chosen **quiet output** while its capture runs, and
  back to the Windows default when the capture stops, the mark or setting is
  turned off, or the engine exits. Windows has no documented API for an app's
  output; the engine uses `Windows.Media.Internal.AudioPolicyConfig`'s
  `IAudioPolicyConfigFactory` (IID `ab3d4648-…`, Windows 10 build 21390 and
  later), `SetPersistedDefaultAudioEndpoint` for the multimedia and console
  roles, as EarTrumpet does (`micchain_core::app_output`). The engine never
  calls it itself: each change runs `yap-engine --app-output <device|default>
  <pid>...`, which tries the app's processes with an audio session first
  (Windows refuses others with `E_INVALIDARG`) and reads the setting back.
  A child that reports the interface missing, crashes or takes over 5 s turns
  the feature off with `output.error` until the user turns it on again; the
  app shows the error and how to reset apps in Windows' Volume mixer. Windows
  keeps the choice after the app closes, so moved apps are saved before each
  change (`moved`) and put back the next time they run, also after a crash.
  The quiet output must not be heard or carry the mic: the engine refuses
  the Windows default outputs, the mic's output, the monitor, the user's
  mixes' outputs and the headphone path's devices (rechecked every 1.5 s; a device that becomes
  heard puts its apps back), and finds a renamed device by name.
  `apps.list` and `apps.set` return `{apps, output}`; apps carry
  `offSpeakers`, `speakersOff` and `outputError`. No audio thread is involved.
- The engine publishes `audio.state` on changes and `audio.meters` at 20 Hz
  while running. Meter fields: captureFrames, renderFrames, captureGlitches,
  droppedFrames, underruns, underrunFrames, bufferedFrames, inputPeak,
  outputPeak, latencyMs. M2 replaces these pipe meter events with shared-memory snapshots; see M2.md.
- Native float formats use event-driven IAudioClient3 with the driver-reported
  minimum/default period. Unsupported formats or period locks fall back to
  shared IAudioClient with Windows PCM/sample-rate conversion.
  [InitializeSharedAudioStream](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient3-initializesharedaudiostream)
- Audio errors enter a visible recovering state. The first retries come after
  100 ms, 400 ms and 1 s, later ones every two seconds; a stalled driver always
  gets two seconds. Device-change notifications re-resolve defaults after
  300 ms of quiet (100 ms while audio waits for a device), 1 s at most.
- Saved devices are found by ID, then by name (`captureDeviceName`,
  `renderDeviceName`, `monitorDeviceName`, kept beside each ID and filled in
  for older settings files while the device is present). A name match is also
  accepted when Windows renumbers it ("2- Focusrite" for "Focusrite"); the new
  ID is then saved. yap never uses a device the user did not pick: while the chosen
  **input** or **output** is missing or ambiguous, audio waits in the
  recovering state, `error` says for what, and `deviceFallbacks` lists it
  (`role`, `savedName`, `ambiguous`, `message`). It starts by itself when the
  device returns. A stream that still runs keeps running when Windows drops
  its endpoint from the list, as an ASIO stream can. "Windows default" (no
  saved ID) stays a choice of its own, except that yap does not record from
  the default input when that is the other end of the cable it plays into.
- Exclusive streams run only at the device's own mix rate. When the other side
  of the path needs a different rate, exclusive mode is not used, Windows
  converts in shared mode, and `streams.*.exclusiveFallback` says why. Before,
  an exclusive virtual cable could be opened at the input's rate while its
  recording side stayed at 48 kHz, so other apps heard it at the wrong speed.
- Two MMCSS stream threads exchange preallocated stereo float buffers through
  an SPSC ring. Gain changes ramp across a block. Steady-state processing does
  not allocate or lock. Failure reporting can allocate after audio has failed.
- Drift and delay (`pacing.rs`, `resample.rs`): the delay from a sample being
  captured to it being played is measured with both devices' timestamps
  (`IAudioCaptureClient` packet times and `IAudioClock`). Delay minus the audio
  left when the output takes a period is the least that would have worked then.
  The path runs at the worst value of the last few minutes plus a 1 ms margin.
  It also assumes the worst alignment between capture packets and output
  periods, because clocks that differ by 50 to 90 ppm drift through all of them
  every few minutes. New audio wakes the render thread, so it does not wait for
  the endpoint's next period. A backlog at the start is discarded; one that
  lasts 200 ms later is skipped with a 5 ms crossfade, and counted.
- `latencyMs` is that measured delay once timestamps are available, and a
  buffer estimate until then. It leaves out plugin latency (reported apart), the
  converters, and the receiving app's own buffer. `audio.delay` (M2.md) splits
  it into the input buffer (a capture packet plus the worst lag seen), the
  pacing margin, the output buffer, and what comes after the Windows buffer:
  the output's mixer and driver, or on a virtual cable one cable period
  (corrected when the cable is measured). It adds each running plugin's
  reported latency; the app lists the parts under the footer's Delay menu.
- `exclusiveCapture` and `exclusiveRender` (off by default) take an endpoint for
  yap alone. Drivers advertise periods they do not keep: Steam's cable offers
  3 ms but takes a buffer every 10 ms, and a Focusrite interface flagged gaps at
  3 ms in some runs. yap therefore tries 5 ms, then 10 ms, runs each for half a
  second, and uses shared mode when neither holds. The answers are kept per
  device and format in `exclusive-periods.json` for 30 days, so a trial does
  not silence every start; a stream that stops responding drops its device's
  answers. Steam's cable is only tried at 10 ms. `streams.*.exclusive` says
  what is in use. The monitor and headphone paths always stay shared.
- Under the `Auto` engine preset, a selected main microphone output routed to a
  dedicated Steam Streaming Microphone or VB-Audio Virtual Cable (including
  Hi-Fi Cable) prefers exclusive render so yap bypasses the Windows shared-mode
  mixer, which prevents Windows process loopback (such as Discord whole-screen
  share) from picking up the virtual microphone stream. Auto skips exclusive
  mode and falls back to shared mode with `streams.render.exclusiveFallback`
  when rates differ, the cable is any Windows default playback role (console,
  multimedia, communications), another playback session is active on the cable,
  a raw-copy cable (Steam Streaming Microphone or VB-Audio Hi-Fi Cable) has
  mismatched playback and recording device formats, or the driver refuses or
  cannot sustain the exclusive period trial. Switching to `Custom` with
  `exclusiveRender` off forces shared mode. Limits: this only hides the cable
  render stream while `streams.render.exclusive` is true; it cannot exclude
  shared-mode microphone monitoring, the headphone path, or direct capture of
  the cable's recording side.
- Virtual cables are set up by the engine (`cables.v1`, core `cable_setup`):
  `cables.list` reports each cable's two sides and what is wrong with them
  (turned off, mismatched formats on a cable that copies raw, muted, a level
  far from 0 dB), and `cables.prepare` puts it right when the user picks the
  cable or presses Fix: it turns both sides on, gives both 48 kHz 16-bit
  stereo, resets the levels and gives the Windows default devices back when
  the cable took them. Enabling and formats go through the undocumented
  IPolicyConfig. The names in core `cable.rs` and the app's `cables.rs` decide
  what a cable is; yap's own driver is already one of them.
- Measure a build with `bench/latency.ps1` (from outside, with device
  timestamps) and `bench/session.ps1` (memory, load times and config switches).
- Settings use a versioned JSON file replaced through a temporary file. Invalid
  files fall back to defaults with a logged reason. New profiles start stopped
  and muted; saved enabled/muted intent is restored when the engine restarts.
- M1 is not accepted until the 60-minute idle soak, physical loopback latency
  measurement, and physical unplug/replug checks pass.
