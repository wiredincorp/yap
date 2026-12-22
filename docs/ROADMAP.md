# Roadmap: plan for review

Status: **proposal**, except noise reduction (section 1), including the voice-aware gate, the meter target band and gain hint (F2), global hotkeys (F3), more mixes (F7), the ASIO buffer (L4), per-app routing (F8) and DeepFilterNet "High quality", which are built.

**Shipped in yap 1.2.0-a**: noise suppression with its placement, voice-aware
gate and inline mode; L1–L5; F1–F8. **Shipped in yap 1.3.0-a**:
DeepFilterNet "High quality". Not shipped: yap's own cable (L6/M6), which is
left out for now because the driver can't be signed for end users yet.

Scope and order are the user's call (see [Open questions](#open-questions)).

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
- **Soundboard** (Ctrl+2) plays clips through your mic. **Headphones**
  (Ctrl+4) has a separate chain for everything you hear.
- **Mixer** (Ctrl+5) uses vertical faders with direct percentage entry
  and independent listener and monitor mixes (F5). **Add source** (Ctrl+3)
  selects apps for process loopback and offers a second input. Source
  options include level, mute and effects (F6). **Advanced** adds app
  groups and up to four custom mixes (F7).
- **Audio engine**:
  - WASAPI shared mode uses `IAudioClient3` periods, and its threads run under
    MMCSS.
  - Exclusive mode is optional, and falls back to shared mode if it doesn't
    hold.
  - ASIO is supported.
  - The rate follows the device.
  - Pacing between the two clocks runs at the worst measured delay plus 1 ms.
  - Measured latency is shown in the footer, and plugin latency is added on
    top. Plugin latency updates live when a plugin changes it (PR #8).
  - The output button's **Delay** menu lists where the delay comes from (L1).

## 1. Noise reduction

**Built** in PR #9: a built-in **Noise suppression** effect that adds no
delay. [NOISE-SUPPRESSION.md](NOISE-SUPPRESSION.md) explains how it works.

- RNNoise, ported from [`nnnoiseless`](https://github.com/jneem/nnnoiseless)
  (BSD-3), runs as a sidechain: it measures a copy of the input, and a
  minimum-phase filter does the cutting on the live audio. Inline RNNoise
  would add about 20 ms; this adds well under 1 ms. A fast path opens the
  speech bands on each word's start, before the network catches up.
- **Light**, **Medium** and **Full** limit how far the noise is turned down,
  and a knob sets any value between. This replaced the planned wet/dry
  *Amount*: mixing the original back in brings the noise back with it.
- It works at every device rate, on the mic chain only. Its pane shows the
  noise being removed, live. The **Noisy room** preset uses it. Ctrl+K turns
  it on or off, or adds it when the chain has none.
- The trade for no delay: about 5–10 dB less removal between words than
  inline RNNoise, and short sounds such as key clicks are turned down less.

**Next steps**, smallest first:

- **Placement**: **built**. Add effect puts it right after the high-pass and
  before any gate, compressor or limiter (`EffectPlacement` in the app).
  Existing chains don't move.
- **Voice-aware gate**: **built**. Feed RNNoise's voice probability to the
  gate, so a cough or a keyboard doesn't open it. *How: the gate's opt-in
  **Voice only** choice (`voiceAware`) opens it only within 200 ms of a 10 ms
  frame RNNoise scores 0.8 or more, read from the nearest noise suppression
  before it, or else from the gate's own copy of RNNoise's analysis; no
  delay, and the first word after a pause opens about 20 ms late.*
- **Inline mode**: **built**. The effect's Mode setting holds the voice
  back 20 ms so RNNoise's gains line up with it (no fast path); the delay is
  reported as `effectLatencySamples` and added to the footer's latency. The
  zero-delay mode stays the default.
- **DeepFilterNet "High quality"**: **built**
  ([MIT or Apache-2.0](https://github.com/rikorose/deepfilternet)). It removes
  noise that overlaps the voice better, but costs more CPU, needs model files
  and adds at least about 20 ms. *How: noise suppression's third **Mode**
  (`highQuality`) runs DeepFilterNet3 from `deep-filter-rt`, model embedded,
  on a service thread fed through lock-free rings; 55 ms of delay and about
  2.5% of one core, with inline RNNoise held back as long playing while the
  model loads or if the service falls behind.*

## 2. Low-latency work

yap already does the core things: small `IAudioClient3` periods, MMCSS,
exclusive mode, ASIO and adaptive pacing. What's left is mostly about
**showing where the delay comes from** and **letting the user cut it where
it matters**.

| # | Proposal | Needs | Why |
|---|---|---|---|
| L1 | **Built.** **Delay breakdown.** The footer delay opens a short list: input buffer, pacing margin, effects (each plugin plus noise reduction), output buffer and the cable's estimate. *How: the engine's new `audio.delay` request splits the path's delay into those parts; clicking the footer's delay opens the output menu with **Delay** first, and parts worked out from buffer sizes say "estimate".* | Engine fields, app | Users can't lower a number they can't take apart. Today, `latencyMs` leaves out the converters and the cable. |
| L2 | **Built.** **Delay on each effect row.** A plugin or effect that adds over about 2 ms shows "+N ms" on its row. The plugin pane suggests the plugin's own low-latency or zero-lookahead mode when it has one. *How: rows read each plugin's live latency from `audio.state`; the pane matches parameter names (low/zero latency, lookahead, linear phase, latency or phase mode) and offers one click for switches and lookahead.* | App | Lookahead limiters and linear-phase EQs are the usual hidden 10–40 ms. Live plugin latency (this round) makes the figure accurate. |
| L3 | **Built.** **Fast monitor.** A monitor setting: *Full chain* (today), *Skip slow effects* (the monitor taps before the first effect that adds delay), or *Mic only*. Default: *Full chain*. *How: Settings › Audio › Monitor hears sets `monitorTap`; the chain copies the block for the monitor just before the first plugin whose node reports latency (or before any effect), the monitored channels are mixed into that copy, and the stream keeps the whole chain.* | Engine (second tap point), app | You feel delay in your own headphones far more than the stream does. This keeps the stream's quality and makes the monitor quick. |
| L4 | **Built.** **ASIO buffer size from yap.** It lists the driver's sizes (min, preferred, max) as *Lowest*, *Balanced* or *Safe*. Glitches are watched, and yap suggests one step up when they appear. *How: the `asioBuffer` setting (default `balanced`, the panel's size) is handed to `createBuffers` only after the input is stopped, the capture stream reports the driver's sizes and the next longer choice, and the app suggests it after three dropouts in 30 s.* | Engine, app | Today the buffer is set in the interface's own control panel. The audio is stopped before any change; never reset a streaming ASIO driver. |
| L5 | **Rate mismatch hint.** When the mic, the cable and the receiving app run at different rates, yap says so and offers to match them (for example, set the cable to the mic's rate). | App | Every resampler adds delay and costs quality. Exclusive mode is already turned down for this case; this explains why. **Built:** the cable card lists each step's rate, says what the conversions cost and which devices to set to 48 kHz in Windows; its only button switches yap to another cable already at the mic's rate. |
| L6 | **Left out for now** (not in 1.2.0-a). **yap's own cable (M6).** A virtual mic with a small, fixed buffer in place of VB-CABLE's large one. | Driver, signing | This is often the largest single term. It is blocked on driver signing for end users. Until then, L1 names the cable's share, so users know it isn't yap's processing. |

A setting with speed against stability (L3, L4) gets a safe default and
says what it trades.

## 3. Other features, in order of use

| # | Feature | Needs | Notes |
|---|---|---|---|
| F1 | **Sound check**: record 10 seconds of the processed mic and play it back. | Engine, app | **Built:** the audio thread copies the processed mic into a take allocated before it starts, then plays it to the monitor in place of the live sound; with monitoring off, a monitor opens on the default output for the playback. In the setup guide's mic step, Settings › Audio and Ctrl+K. |
| F2 | **Meter target band and gain hint**: a speaking-level band on the input meter, and "talk for 5 seconds" to suggest a gain. | App (engine for the hint) | Most bad audio is gain that is wrong before any effect. Small. **Built**: the engine's `level.check` keeps the input meter's 50 ms peaks for 5 s on the control side, and the app turns the speaking peak into a suggestion (`GainHint`) from the input meter, Ctrl+K and the setup guide. |
| F3 | **Global hotkeys**: mute, push-to-talk, monitor on or off, soundboard pads. | Engine, app | Works in games and full-screen apps. This is the alternative to a Stream Deck plugin. **Built**: Settings › Hotkeys (none set by default) hands the keys to the engine, which registers each with `RegisterHotKey`, so they also work while the window is closed. Side mouse buttons can be used too. A key another app holds is named under its row. |
| F4 | **Gain lock**: stop other apps changing the Windows mic level. | App | Chat apps with automatic gain fight the chain. **Built**: an opt-in setting (off by default); the engine watches the input's `IAudioEndpointVolume` notifications and restores the held level. |
| F5 | **Separate monitor and stream mix**: what you hear and what they hear, with separate levels for the mic, app audio and the soundboard. | Engine, app | Music can go to the stream without echoing in your headphones, or the reverse. **Built** ([ADR 0002](adr/0002-monitor-and-stream-mix.md)): the mic and each F6 channel have an Others hear and a My monitor level in Mixer; the levels are atomics the audio thread ramps, and the monitor mix has a buffer made in advance. Defaults keep the old routing. |
| F6 | **Channels**: app groups, the soundboard and a second input, each with a level, mute, meter and optionally its own chain. | Engine, app | **Built** ahead of F5, with fixed routing ([ADR 0001](adr/0001-mixer-channels.md)); F5 replaced that routing with per-mix levels. Since 1.6 every shared app has a channel of its own. Headphone EQ is now "effects on what you hear". |
| F7 | **More mixes** (for example, chat and a recording), each to one or more devices. | Engine, app, a cable per mix until M6 | **Built** ([ADR 0003](adr/0003-user-mixes.md)): up to four mixes in Mixer, each with a level for the mic and every channel and up to four shared-mode outputs fed like the monitor; a cable carries one mix, and yap's mute silences them all. |
| F8 | **Per-app routing**: take an app off the speakers and into a channel. | App (undocumented Windows API) or driver | **Built**, opt-in (off by default): **Mixer › Advanced › Hide selected apps from my speakers** sends each app marked with its speaker button to a quiet output the user chooses while its loopback capture runs, and back to the Windows default when it stops or yap exits. *How: the engine calls Windows' undocumented `IAudioPolicyConfigFactory::SetPersistedDefaultAudioEndpoint` (as EarTrumpet does) in a child `yap-engine --app-output` process, reads it back, and turns the feature off with an error if the child fails or crashes; moved apps are saved in `app-output.json` and put back after a crash.* |

## Suggested order

1. **Noise reduction**: built (PR #9). Its next steps are in section 1.
2. **Delay visibility**: L1 and L2, cheap now that plugin latency is live.
   L1 and L2 are built.
3. **Sound check and gain help** (F1, F2): they pair with noise reduction and
   the setup guide. Sound check is built.
4. **Fast monitor and ASIO buffer** (L3, L4), as settings. Both are built.
5. **Hotkeys and gain lock** (F3, F4). Both are built.
6. **Separate monitor and stream mix** (F5), then channels (F6). Both are
   built: channels first, then the two mixes on top of them
   ([ADR 0002](adr/0002-monitor-and-stream-mix.md)).
7. **More mixes** (F7): built. **DeepFilterNet "High quality"**: built
   (1.3.0-a). Per-app routing (F8) is built, opt-in. M6 whenever signing is solved;
   it is left out for now.

Everything built above shipped in yap 1.2.0-a, except DeepFilterNet "High
quality", which shipped in 1.3.0-a.

## Open questions

1. **Noise reduction strength**: an *Inline* mode (about 20 ms more delay)
   is now a setting; in yap's test it removes about 2.5 dB more between
   words, mostly just after each word. DeepFilterNet is now a third mode (High quality,
   55 ms); should it stay opt-in, tried by ear?
2. **Defaults**: should Clean voice and the setup guide turn noise
   suppression on for new users, as Noisy room now does? Existing chains don't change either way.
3. **Fast monitor**: keep *Full chain* as the default, or default to *Skip
   slow effects* when a plugin adds more than about 10 ms?
4. **ASIO buffer in yap** (L4): worth having, or leave it to the interface's
   control panel?
5. **Mixes**: yap's mute silences every user-defined mix (F7) as well as the
   stream. Should a mix, such as a recording, be able to opt out?
6. **Per-app routing** (F8): built on Windows' undocumented per-app output
   setting (EarTrumpet does), as an opt-in setting that is off by default and
   isolated in a child process. Keep it opt-in, or offer it from the setup
   guide?
