# Roadmap: plan for review

Status: **proposal**. Nothing here is built yet. Scope and order are the
user's call (see [Open questions](#open-questions)).

This plan covers yap's own features. It leaves out vendor hardware controls,
plugin marketplaces, macOS and a Stream Deck plugin. Already decided:

- **Noise reduction comes first.** It is the biggest gap for most users.
- **Low latency is a theme, not a step.** Every feature below says what it adds
  to the delay. Where speed trades against stability, the choice goes to the
  user as a setting with a safe default.
- **No Stream Deck plugin.** Global hotkeys cover the same need without
  another vendor's SDK.

## What yap has today

- **Mic chain**: built-in high-pass, gate, 8-band EQ with dynamic bands,
  compressor, gain and limiter, plus VST3/VST2 plugins. Each plugin is vetted
  in a throwaway process, and a crash turns off only that plugin. There are
  presets, and a setup guide for new installs.
- **Outputs**: the processed mic goes to a virtual cable that other apps use as
  a mic, and optionally to a monitor device. yap's own cable driver (M6,
  `driver/`) builds, but it is unsigned.
- **App audio** (Ctrl+3): per-app capture through process loopback, mixed into
  the mic. **Soundboard** (Ctrl+2). **Headphone EQ** (Ctrl+4): a second chain
  for everything you hear.
- **Audio engine**:
  - WASAPI shared mode uses `IAudioClient3` periods, and its threads run under
    MMCSS.
  - Exclusive mode is optional, and falls back to shared mode if it doesn't
    hold.
  - ASIO is supported.
  - The rate follows the device.
  - Pacing between the two clocks runs at the worst measured delay plus 1 ms.
  - Measured latency is shown in the footer, and plugin latency is added on
    top. Plugin latency updates live when a plugin changes it; see the
    plugin-latency PR.

## 1. Noise reduction

**The need**: fans, keyboards, traffic and room hum are the most common
complaint about a home mic. Today the gate only mutes the pauses, and the
noise stays under the voice. The only other route is a third-party plugin
that the user has to find.

**Proposal**: add a built-in **Noise reduction** effect, a new
`EffectKind::Denoise` that sits in the chain like the other built-ins.

- **First engine: RNNoise through
  [`nnnoiseless`](https://github.com/jneem/nnnoiseless)**, a pure-Rust port.
  - It builds with the engine as it is: no C toolchain and no model file to
    ship.
  - Its licence is permissive (BSD-3 is listed; confirm before adding it).
  - It is a small recurrent network that is cheap on CPU, and it works on
    48 kHz mono frames of 10 ms.
- **Later, a "High quality" mode on
  [DeepFilterNet](https://github.com/rikorose/deepfilternet)** (MIT or
  Apache-2.0). Its core is also Rust.
  - It removes noise better, especially noise that overlaps the voice.
  - It costs more CPU, needs model files in the install, and has at least
    about 20 ms of algorithmic latency without lookahead.
  - Add it only if RNNoise falls short in practice.

**Engine work** (`micchain-core`):

- The effect state is made on the control side and swapped in like the other
  effects. Processing must not allocate or lock. Check this per frame in a
  test, because the port's internals need confirming.
- A 480-sample frame buffer adapts the device's block size to RNNoise's
  frames. This buffer is the effect's added latency: about 10 ms at 48 kHz,
  to be measured with `bench/latency.ps1`.
- **At rates other than 48 kHz** (the EVO8 runs at 88.2 kHz), the effect
  resamples to 48 kHz and back with the existing `resample.rs`. This adds a
  little latency and cuts the band above 24 kHz, which voice does not need.
  The effect pane says so.
- Mono is processed once (the default input mode is mono). Stereo uses two
  states.
- The effect reports its latency the same way a plugin does. The chain
  total, the footer delay and the effect row then include it, with no new UI.
- RNNoise also returns a voice probability for each frame. A later step can
  feed it to the gate, which stops it opening on a cough or a keyboard.

**UX**:

- **One control that matters**: *Amount*, from 0 to 100%. It mixes the
  cleaned signal with the original. Full removal can sound watery, so the
  default is around 80%.
- **Where it goes**: added after the high-pass and before the compressor,
  because a compressor raises the noise floor it would then have to remove.
  The chain editor places it there when it is added from the menu.
- **Hear the difference**: the effect's bypass switch works while you talk.
  The effect pane shows the noise floor before and after, from the meters
  the engine already has.
- **Presets**: the starter presets and the setup guide gain a "Noisy room"
  choice, and Clean voice could include noise reduction at a low amount.
  Existing chains stay as they are.
- **Ctrl+K**: "Turn noise reduction on or off" for the selected chain.

## 2. Low-latency work

yap already does the core things: small `IAudioClient3` periods, MMCSS,
exclusive mode, ASIO and adaptive pacing. What's left is mostly about
**showing where the delay comes from** and **letting the user cut it where
it matters**.

| # | Proposal | Needs | Why |
|---|---|---|---|
| L1 | **Delay breakdown.** The footer delay opens a short list: input buffer, pacing margin, effects (each plugin plus noise reduction), output buffer and the cable's estimate. | Engine fields, app | Users can't lower a number they can't take apart. Today, `latencyMs` leaves out the converters and the cable. |
| L2 | **Delay on each effect row.** A plugin or effect that adds over about 2 ms shows "+N ms" on its row. The plugin pane suggests the plugin's own low-latency or zero-lookahead mode when it has one. | App | Lookahead limiters and linear-phase EQs are the usual hidden 10–40 ms. Live plugin latency (this round) makes the figure accurate. |
| L3 | **Fast monitor.** A monitor setting: *Full chain* (today), *Skip slow effects* (the monitor taps before the first effect that adds delay), or *Mic only*. Default: *Full chain*. | Engine (second tap point), app | You feel delay in your own headphones far more than the stream does. This keeps the stream's quality and makes the monitor quick. |
| L4 | **ASIO buffer size from yap.** It lists the driver's sizes (min, preferred, max) as *Lowest*, *Balanced* or *Safe*. Glitches are watched, and yap suggests one step up when they appear. | Engine, app | Today the buffer is set in the interface's own control panel. The audio is stopped before any change; never reset a streaming ASIO driver. |
| L5 | **Rate mismatch hint.** When the mic, the cable and the receiving app run at different rates, yap says so and offers to match them (for example, set the cable to the mic's rate). | App | Every resampler adds delay and costs quality. Exclusive mode is already turned down for this case; this explains why. |
| L6 | **yap's own cable (M6).** A virtual mic with a small, fixed buffer in place of VB-CABLE's large one. | Driver, signing | This is often the largest single term. It is blocked on driver signing for end users. Until then, L1 names the cable's share, so users know it isn't yap's processing. |

A setting with speed against stability (L3, L4) gets a safe default and
says what it trades.

## 3. Other features, in order of use

| # | Feature | Needs | Notes |
|---|---|---|---|
| F1 | **Sound check**: record 10 seconds of the processed mic and play it back. | Engine, app | Lets you hear noise reduction and presets as others hear you. It fits the setup guide's mic step. Small. |
| F2 | **Meter target band and gain hint**: a speaking-level band on the input meter, and "talk for 5 seconds" to suggest a gain. | App (engine for the hint) | Most bad audio is gain that is wrong before any effect. Small. |
| F3 | **Global hotkeys**: mute, push-to-talk, monitor on or off, soundboard pads. | App | Works in games and full-screen apps. This is the alternative to a Stream Deck plugin. |
| F4 | **Gain lock**: stop other apps changing the Windows mic level. | App | Chat apps with automatic gain fight the chain. |
| F5 | **Separate monitor and stream mix**: what you hear and what they hear, with separate levels for the mic, app audio and the soundboard. | Engine, app | Music can go to the stream without echoing in your headphones, or the reverse. README lists this as a limitation. |
| F6 | **Channels**: app groups, the soundboard and a second input, each with a level, mute, meter and optionally its own chain. | Engine, app | Grows from F5. Headphone EQ becomes "effects on what you hear". |
| F7 | **More mixes** (for example, chat and a recording), each to one or more devices. | Engine, app, a cable per mix until M6 | Only if F5 and F6 aren't enough. |
| F8 | **Per-app routing**: take an app off the speakers and into a channel. | App (undocumented Windows API) or driver | Today the app is captured by loopback and still plays on its own device. |

## Suggested order

1. **Noise reduction (RNNoise)**: the effect, its UX and the presets.
2. **Delay visibility**: L1 and L2, cheap now that plugin latency is live.
3. **Sound check and gain help** (F1, F2): they pair with noise reduction and
   the setup guide.
4. **Fast monitor and ASIO buffer** (L3, L4), as settings.
5. **Hotkeys and gain lock** (F3, F4).
6. **Separate monitor and stream mix** (F5), then channels (F6). This is the
   largest engine change. It starts with a design note (ADR), because the
   mixer must swap into the audio thread without allocating.
7. **DeepFilterNet "High quality"**, more mixes and per-app routing, if still
   wanted. M6 whenever signing is solved.

## Open questions

1. **Noise reduction engine**: start with RNNoise (light, about 10 ms, good
   enough for steady noise) and add DeepFilterNet only if needed? Or go
   straight to DeepFilterNet for quality, accepting the CPU cost, the model
   files and at least about 20 ms?
2. **Defaults**: should Clean voice and the setup guide turn noise reduction
   on for new users? Existing chains don't change either way.
3. **Fast monitor**: keep *Full chain* as the default, or default to *Skip
   slow effects* when a plugin adds more than about 10 ms?
4. **ASIO buffer in yap** (L4): worth having, or leave it to the interface's
   control panel?
5. **Mixes**: is the two-mix version (F5) enough, or are user-defined mixes
   (F7) wanted?
6. **Per-app routing** (F8): may yap use Windows' undocumented per-app output
   setting (EarTrumpet does)? It can break with a Windows update.
