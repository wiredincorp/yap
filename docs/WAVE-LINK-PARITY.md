# Wave Link parity: plan for review

Status: **proposal**. Nothing here is built yet; scope and order are the
user's call (see [Open questions](#open-questions)).

Elgato Wave Link 3.0 is the free mixer for Elgato's Wave microphones. It also
works with any mic. This document compares it with yap, feature by feature.
For each gap it says what the gap needs (engine, app or driver) and suggests
an order.

## Sources

Read on 2026-12-10, all from Elgato:

- [A] [Wave Link 3.0: Software Overview](https://www.elgato.com/us/en/explorer/products/wave/wave-link-3-0-software-overview/)
  (no date on the page): limits, settings, effects, hardware controls,
  system requirements.
- [B] [Wave Link Plugin for Stream Deck](https://www.elgato.com/us/en/explorer/products/wave/wave-link-plugin-for-stream-deck/)
  (updated 2026-03-03): the Stream Deck actions.
- [C] [How to set up a MicrophoneFX mix in Wave Link 3.0](https://www.elgato.com/us/en/explorer/products/wave/how-to-set-up-a-microphonefx-mix-in-wave-link-30/)
  (updated 2026-04-13): how mixes reach other apps.
- [D] Elgato product pages for [Wave:3](https://www.elgato.com/us/en/p/wave-3),
  [Wave XLR](https://www.elgato.com/us/en/p/wave-xlr) and
  [Voice Focus](https://www.elgato.com/us/en/explorer/products/marketplace/voice-focus-make-any-microphone-sound-studio-ready/):
  Clipguard, hardware DSP, Voice Focus. Search summaries only.

The help-center articles on initial setup and the 3.0.0 Windows release notes
returned HTTP 403 to an automated reader, so they were not read. Some details
are therefore unconfirmed: how apps are assigned to channels, and the number
and names of the virtual devices the driver installs. Those points are marked
*unconfirmed*.

## What Wave Link 3.0 is, in short

- **Inputs ("channels")**: up to 8 software or non-Wave inputs (apps,
  third-party mics, capture cards) plus up to 4 Wave devices. A channel can
  hold any number of apps, for example all chat apps in one channel [A].
- **Mixes**: up to 5 virtual mixes. Personal, Chat and Stream are offered by
  default, and mixes can be renamed and given icons. Each mix has its own set
  of inputs and its own levels. Each mix plays to any number of physical or
  virtual output devices [A]. Each mix also "appears as a named audio device on
  your computer. Any app can select it as its input" [C].
- **Routing**: a grid with inputs down the side and mixes across the top;
  "+" at a crossing adds that input to that mix [A].
- **Levels and mute**: per channel, either across all mixes or per mix; per
  mix; per output device [B].
- **Effects**: VST3 on Windows (Settings also lists a VST2 folder), AU on
  macOS, per input, no limit. "Effects may add additional latency" [A].
  There is an Elgato Marketplace for plugins [A].
- **Wave hardware**: gain, Gain Lock (other apps can't change the gain),
  Clipguard (hardware transient limiting on the Wave FX processor), lowcut
  (80/120 Hz on XLR), 48 V phantom, Low Impedance Mode, LED settings, and
  zero-latency direct monitoring on the device [A][D]. Voice Focus is AI noise
  and echo reduction, free for Wave owners and sold as a plugin [A][D].
- **Stream Deck**: nine actions (Wave Control, Audio Effect, Channel Level,
  Add to Channel, Channel Audio Effect, Mix Level, Mix Output Device, Output
  Control, Main Output Device), with dials on Stream Deck + [B].
- **Other**: Sound Check (record and play back your voice to test effects),
  a meter with a −12 dB target, and an Auto Gain Wizard for newer devices [A].
- **Engine**: 48 kHz, 24-bit, stereo. **ASIO is not supported** [A]. Needs
  the "Wave Link Audio Driver" so its channels and mixes appear to other apps
  [A]. Windows 11 x64 or ARM [A].

## What yap has today

- **Mic chain**: built-in effects (high-pass, gate, 8-band parametric EQ with
  dynamic bands, compressor, gain, limiter) and VST3/VST2 plugins, each
  plugin vetted in a throwaway process first. Presets.
- **Virtual mic**: yap renders to an existing virtual cable (VB-CABLE, Steam,
  VAC). Its own driver (M6, `driver/`) builds but is unsigned, and Secure
  Boot blocks test-signed drivers on the dev machine.
- **App audio** (Ctrl+3): per-app capture through Windows process loopback
  (`micchain-core/src/apps.rs`), with a switch and volume per app, **mixed
  into the mic only**. The app keeps playing on its own device too.
- **Soundboard** (Ctrl+2): pads that play into the mic and the monitor.
- **Headphone EQ** (Ctrl+4): a second chain for everything you hear, fed by a
  spare virtual cable that yap makes the Windows output.
- **Monitor**: the processed mic on a second device.
- **Engine**: WASAPI shared or exclusive, and ASIO (EVO8 at 88.2 kHz).
  The rate follows the device, and latency is reported in the footer.
- **Control**: the window, the tray menu, Ctrl+K. No external control
  surface or remote API for third parties.

## Gap table

Legend: **Have** (as good or better), **Partial**, **Gap**. "Needs" says
where the work sits: **E** engine (Rust), **A** app (WinUI), **D** driver
(M6, kernel, signing).

| # | Wave Link feature | yap today | Status | Needs | Notes |
|---|---|---|---|---|---|
| 1 | Mic effects chain, VST3 | Built-ins + VST3/VST2, crash-isolated | **Have** | — | yap is ahead on isolation and built-in editors. |
| 2 | Effects on non-mic inputs (music, chat) | Headphone chain (built-ins only); app audio has no effects | Partial | E, A | Per-channel chains generalize the mic/headphone chains. |
| 3 | Multiple input channels (apps, extra mics, capture cards) | One mic; apps mixed into the mic; no second hardware input | Partial | E, A | Second mic or capture card = another capture stream + resampling. |
| 4 | Several apps grouped in one channel | One switch per app, all into the mic | Partial | E, A | Channel = named group of app captures. |
| 5 | App audio *routed* (taken off the speakers, into a channel) | Captured by loopback; app still plays on its device | Gap | A or D | Two routes: Windows per-app output assignment (the undocumented `IAudioPolicyConfig`, as EarTrumpet uses) to point an app at a yap device; or yap's own per-channel virtual playback devices (driver). *How Wave Link assigns apps: unconfirmed.* |
| 6 | Several output mixes (Personal/Monitor, Stream, Chat, VOD) | One processed output + a monitor of the same signal | Gap | E, A | The core of parity. Mix = sum of channels at per-mix levels. Engine work is moderate (one mixer per output); the UI is the bigger part. |
| 7 | Separate monitor mix vs stream mix | Monitor = same processed signal | Gap | E, A | Falls out of #6: "Personal" mix to headphones, "Stream" mix to the cable. README already lists this limitation. |
| 8 | Each mix as a named device other apps pick | One mix to one existing cable | Partial | D (or A with cables) | Without a driver, each mix needs its own installed cable (VB-CABLE A/B…), which most users don't have. With M6, the driver would expose N "yap …" endpoints. Blocked on signing for end users. |
| 9 | A mix playing to several output devices | Monitor + output = two devices | Partial | E | Fan-out per mix; drift compensation per device (the engine already handles two clocks). |
| 10 | Per-channel level and mute, overall and per mix | Mic gain, output mute, app volumes | Partial | E, A | Needs #6. |
| 11 | Routing grid (inputs × mixes) | — | Gap | A | A compact matrix; narrow windows need a list form. |
| 12 | Clipguard (hardware transient limiting) | Software limiter, compressor | Partial | — | Clipguard is Wave hardware DSP before the ADC path. yap can't do this before the converter, and the EVO8 gain is analog. The limiter covers the output. A "safety limiter" preset/default could cover the user need. |
| 13 | Voice Focus (AI noise/echo reduction) | Gate, no ML denoiser | Gap | E | Options: RNNoise (BSD) or DeepFilterNet (MIT/Apache) as a built-in effect; CPU cost and latency need measuring. Or rely on VST plugins. |
| 14 | Wave hardware controls (gain lock, phantom, lowcut, LEDs) | — | N/A | — | Elgato-specific USB protocol; not a goal. A generic **gain lock** (stop other apps changing the Windows mic level) is doable in the app. |
| 15 | Direct (zero-latency) hardware monitoring | Software monitor; ASIO keeps it low | Partial | — | The EVO8 has its own hardware monitoring. yap could mention it in the monitor menu instead. |
| 16 | Stream Deck plugin (mute, levels, mixes, effects, dials) | — | Gap | A (+ plugin package) | Needs a local control API first (#17). The Stream Deck SDK is Node/JS; a plugin would talk to yap's engine pipe or a local WebSocket. Check Elgato's SDK licence and marketplace terms. |
| 17 | External control API / hotkeys | Named-pipe protocol (internal), Ctrl+K | Partial | E, A | Document a stable subset of the pipe protocol, or add global hotkeys (mute, monitor, soundboard). Useful without a Stream Deck. |
| 18 | Sound Check (record yourself, play back) | Live monitor only | Gap | E, A | Small: record N seconds of the processed mic, play it to the monitor device. Fits the setup guide's mic step. |
| 19 | Meter with target zone, auto-gain wizard | Meters with peak hold | Partial | A (E for auto-gain) | Target band on the input meter is small. Auto-gain: measure speech level for a few seconds and suggest a gain. |
| 20 | Effect per input applied to every mix it feeds | Mic chain applies to output + monitor | Have (for the mic) | — | Generalizes with #2. |
| 21 | Plugin marketplace | Plugin library, scan, favourites | N/A | — | Not a goal. |
| 22 | ASIO, high sample rates | ASIO, follows device rate | **Have** | — | Wave Link is 48 kHz-only and says ASIO is not supported [A]. |
| 23 | Soundboard | Soundboard into mic + monitor | **Have** | — | Wave Link has none built in. Fits #6 as its own channel. |
| 24 | Headphone EQ | Headphone chain | **Have** | — | In Wave Link terms: effects on the Personal mix. |
| 25 | macOS | Windows only | N/A | — | Out of scope. |

## What the gaps need, grouped

**Engine (Rust)**

- A *channel* model: N sources (mic, second capture device, app groups,
  soundboard, headphone source), each with an optional chain, level and mute.
- A *mix* model: M mixes, each a sum of channels at per-mix levels with mute,
  each played to one or more devices (WASAPI or the ASIO device's outputs),
  with per-device drift compensation.
- Per-mix metering; per-channel metering.
- All of this prepared on the control side and swapped into the audio thread
  as bounded state (no allocation, locks or logging in the callback, as
  CONTRIBUTING.md requires). This is the largest change since the engine
  started. It should be designed (ADR) before any UI.
- Optional: an ML denoiser effect (#13), Sound Check recording (#18).

**App (WinUI)**

- A Mixer page: channel strips (level, mute, chain button, meter) and mix
  columns, or the routing grid (#11), with a list form for narrow windows.
- Mix management: add, rename, icon, devices per mix.
- The footer's output button becomes a mix picker when there are several
  mixes. The headphone EQ button becomes the Personal mix's.
- Migration: today's setup maps to two mixes. "Stream" = mic chain + app
  audio + soundboard to the cable. "Personal" = monitor + headphone chain.
  Nothing changes for users who don't add more.
- Per-app routing (#5) through Windows' per-app output setting, if we accept
  an undocumented API (EarTrumpet does this); otherwise loopback stays, and
  the app is still heard on its own device.
- Gain lock, meter target band, Sound Check UI, hotkeys.

**Driver (M6)**

- Several yap endpoints: "yap Stream", "yap Chat" as mics for other apps,
  and optionally "yap Music" or "yap Game" playback devices apps can be
  pointed at. The current design exposes one capture/render pair. More pairs
  are a design change, not a rewrite.
- Blocked for end users on signing (EV certificate, Hardware Developer
  Program, WHCP or attestation). On the dev machine, Secure Boot blocks
  test-signed drivers, so runtime testing needs a VM or another machine.
  Until then, each extra mix needs an installed third-party cable.

## Suggested order

Each step ships something useful on its own and doesn't wait for the driver.

1. **Monitor mix ≠ stream mix** (#6, #7, two fixed mixes). The smallest
   version of the mix model: "what I hear" and "what they hear" with separate
   levels for mic, apps and soundboard, so music can go to the stream without
   echoing in headphones, or the reverse. It removes a known limitation and
   fixes the engine's shape for the rest. Engine + app.
2. **Channels with levels, mute and meters** (#3, #4, #10), still into the two
   mixes: app groups, the soundboard and a second capture device as channels.
3. **Effects on any channel** (#2): reuse the chain editor; headphone EQ
   becomes "effects on the Personal mix".
4. **User-defined mixes and the routing grid** (#6, #9, #11): more mixes,
   each to one or more devices (a spare cable per mix until M6).
5. **Control**: global hotkeys and a documented local API (#17), then a
   Stream Deck plugin on top (#16).
6. **Small wins at any point**: Sound Check (#18), meter target band and
   auto-gain hint (#19), gain lock (#14), noise reduction (#13).
7. **Per-app routing** (#5), via Windows' per-app device setting or the
   driver, whichever is decided first.
8. **M6 driver with one endpoint per mix** (#8), once signing is solved.

## Open questions

1. **Scope**: full parity (user-defined mixes, a routing grid, Stream Deck),
   or the 80% case: a separate monitor and stream mix with per-channel
   levels?
2. **Order**: is step 1 (monitor ≠ stream) the right first step, or is
   something else more urgent, such as noise reduction or Stream Deck?
3. **Per-app routing**: may yap use Windows' undocumented per-app output API
   (EarTrumpet does)? It can break with a Windows update. The alternatives
   are waiting for the driver or keeping loopback capture.
4. **Extra mixes before the driver**: is "one installed cable per mix"
   acceptable for now, or should extra mixes wait for M6?
5. **Noise reduction**: built-in (RNNoise or DeepFilterNet, permissive
   licences, adds a model to the install) or plugins only?
6. **Stream Deck**: worth a plugin, given Elgato's SDK and marketplace terms,
   or global hotkeys plus a documented API first?
7. **Latency vs stability**: more mixes and devices mean more clocks to
   reconcile. Per the standing rule, any new buffering is a setting with a
   safe default, not a silent choice. Is the user OK with mixes to extra
   devices running at a slightly higher default latency than the main path?
