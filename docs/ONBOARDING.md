# First-run setup guide

The setup guide walks someone who has just installed yap from "nothing
happens" to "Discord hears my processed voice" in five short steps. Each step
asks for one decision, shows a live signal where there is one, and can be
skipped. The guide only changes what the main window could change, through
the same code: device choices go through the footer menus' path, the cable
through the Settings › Audio card, presets through the preset menu.

Above all, it must not make the app more confusing: it uses yap's own
controls and words, never introduces a concept the main window does not have,
and says where each thing lives afterwards.

## Where it lives

- An overlay inside the main window (`OnboardingView.cs`, wired in
  `MainWindow.Onboarding.cs`) that covers all of it: title bar, mixer and
  footer. The scrim blurs and dims what is behind it (in-app acrylic,
  `WindowAppearance.ScrimBrush`), the same brush as behind the preset dialog
  and the Ctrl+K palette. The caption buttons stay on top and keep working,
  and the whole title bar drags the window while the guide is open (its
  controls stop taking clicks). It is not a separate window.
- **Reopen:** yap menu › *Setup guide*, or Ctrl+K › *Show setup guide*.
- **Skip:** *Skip setup* on every step, Esc, or the window's close button.

## Steps

| # | Step | The one decision | Live signal |
|---|---|---|---|
| 1 | Welcome | Start, or skip | Audio engine status |
| 2 | Your microphone | Which input device (and, on 2-input devices, which input) | Input level meter |
| 3 | Other apps | Send yap to a virtual cable | The cable card's checks and status badge |
| 4 | Your sound | A built-in preset | Hear yourself (monitor), off by default |
| 5 | You're set | — | Summary of mic, virtual mic and preset |

### 1. Welcome

> **Welcome to yap**
> yap makes your microphone sound better in Discord, OBS, games and calls.
> This takes about a minute, and you can change everything later.

- Engine connecting: a progress ring and "Starting the audio engine…".
- Engine failed: an error bar with the engine's message and *Reconnect*
  (the same `ConnectAsync` the main window's bar uses). Every step stays
  reachable; controls that need the engine are disabled and say so.
- Buttons: *Skip setup* · *Get started*.

### 2. Your microphone

> **Your microphone**
> Choose the microphone you talk into, then say something. The bar should move.

- **Input**: the same device list as the footer's Input picker; choosing goes
  through `SelectComboChoiceAsync(CaptureDevice, …)`, like the footer's output menu.
- **Level meter**: a `LevelMeter` fed by the same meter events as the footer.
  It shows the speaking-level target band (−18 to −10 dB), like the footer's.
- **Talk for 5 seconds** (`GainCheckView`, engines with `level.check.v1`),
  shown once audio runs: the engine measures the input before any effect
  while you talk, and `GainHint` suggests turning the mic up or down by
  about N dB, or says the level is good. It only suggests; the user changes
  the gain on the interface, in Windows, or with a Gain effect.
- **Mic test**: while audio is stopped, *Start mic test* starts it. If yap's
  output is not a virtual cable (on a new install it is Windows' default
  speakers), the test turns **Mute output** on first, and says so:
  "Your voice won't play from your speakers during the test." Mute silences
  only the output; the meter and the monitor still work.
- **Sound check**, once audio runs (engines with `soundCheck.v1`): records 10
  seconds of the processed mic and plays it back on the monitor, or on the
  Windows default output while monitoring is off, so you hear yourself as
  others do. A bar shows the recording, then the playback; afterwards one line
  says if the voice was very quiet or reached full scale. Leaving the step
  stops a check under way. The same `SoundCheckPanel` is in Settings › Audio,
  and Ctrl+K's *Sound check* starts it there.
- **Which input is your mic on?** shown only for devices with two or more
  channels and engines with input channel modes. The same choices as the
  footer's output menu and Settings › Audio (`InputChannelChoices`); the default,
  *Mono · Input 1*, is already selected. One line: "Most mics use Input 1. A
  mono choice puts your voice in both ears."
- Failure states:
  - no input devices: "No microphone found. Plug one in or turn it on in
    Windows sound settings; yap notices it automatically." + *Open Windows
    sound settings*;
  - audio could not start: the same message the mixer's Audio bar shows
    (`AudioNotices.Problem`);
  - meter flat for a few seconds while running: "Nothing yet? Check the
    mic's mute switch, or try the other input."

### 3. Other apps

> **Let other apps hear yap**
> Discord, OBS and games can't hear yap directly. yap plays into a virtual
> cable, and you choose the cable as the microphone in those apps.

- The **Settings › Audio virtual microphone card** itself (the one
  `CableSetupCard` instance is moved into the guide while this step shows,
  and back afterwards). It finds an installed cable, offers the one-click
  *Use …* route, names the microphone to pick in other apps, and runs its own
  checks. Its buttons wrap onto a second line in narrow windows (`FlowPanel`).
- No cable: the card's *Set up a cable* opens its setup options (Steam,
  VB-CABLE). "You can do this later from Settings › Audio."
- The card's *Choose input* fix goes back to step 2 instead of the mixer.

### 4. Your sound

> **Pick a starting sound**
> Each one is a chain of yap's built-in effects. You can change it any time on
> the Effects page.

- The built-in presets (`StarterPresets.All`), one radio row each with its
  one-line description, *Start fresh* (an empty chain) first, as in the
  preset menu and Ctrl+K. Choosing one runs `LoadStarterAsync`, the preset
  menu's code. "Choosing one replaces the effects you have now." is shown when
  the current chain is not empty.
- **Hear yourself** toggle (the footer's monitor button) with its device
  (*Through*: the monitor device list). It starts the mic test if needed.
  A warning sits next to it, always visible: "Use headphones. Listening
  through speakers can cause loud feedback."
- The guide turns monitoring off again when you leave this step, if it turned
  it on, and says so: "Turns off when you leave this step. The headphones
  button in the footer does the same any time."

### 5. You're set

> **You're set**

Summary (live):
- Microphone: the input's name, or "Not chosen".
- Other apps: "Choose *CABLE Output* as your microphone in Discord or OBS",
  or "Not set up yet: Settings › Audio › Virtual microphone".
- Sound: the preset's name.

Where things live:
- **Play button** (footer): starts and stops yap.
- **Ctrl+K**: find any effect, preset, device or setting.
- **Settings** (Ctrl+,): devices, latency and stability, appearance.
- **Headphones** (Ctrl+4): a separate EQ for everything you hear. It needs
  your playback routed through yap. *Open Headphones*.
- **This guide**: yap menu › Setup guide.

What happens on *Done*: with a virtual cable in use, audio keeps running so
other apps hear you. Otherwise a mic test the guide started is stopped and
its temporary mute is undone, leaving yap as it was before the guide; the
step says which of the two will happen.

## Latency and stability

The guide does not touch buffer size, exclusive mode or ASIO: the engine's
*Auto* preset (smallest shared buffer, nothing exclusive) stays as it is. The
last step points to Settings › Audio for those choices. If a later version adds
any of them to the guide, it must show them as an option with the safe default
selected and a one-line explanation of the trade-off.

## First-run detection

`UiPreferences.SetupGuideSeen` (`bool?`, in `ui.json`):

| ui.json | Meaning | Guide |
|---|---|---|
| missing | fresh install | shown once |
| present, no `SetupGuideSeen` key | written by an older yap: existing user | not shown |
| `SetupGuideSeen: false` | fresh install whose guide never opened | shown |
| `SetupGuideSeen: true` | guide shown before | not shown |
| unreadable (corrupt) | unknown | not shown (safe default) |

Why `ui.json`: every yap version writes it when its window closes (window
size), so anyone who has used yap has one. The engine's `settings.json` is no
signal: the engine starts before the window and may create it first.

The flag is set to `true` and saved as soon as the guide opens, so a crash or
a closed window mid-guide does not bring it back unasked; the yap menu does.

## Look and behaviour

- Text: the Windows type ramp in `TextStyles` (Subtitle title, Body text,
  captions). Colours: theme brushes; the card and scrim use the dialog
  colours `ApplyAppearance` computes, so tint and high contrast follow. The
  card is opaque, so nothing behind it reads through its text with any
  window background (Solid, Mica, Mica Alt, Acrylic). With Windows'
  transparency effects off the scrim falls back to plain dimming; in high
  contrast it is the system background, mostly opaque.
- Size: card up to 560 px wide and 680 px tall with a 16 px window gutter;
  content scrolls inside it. Works down to the 360 px minimum window width
  and at 125 %/150 % interface scale (the window's `ScaleHost`).
- Keyboard: focus starts on the primary button and Tab stays inside the card;
  Enter on the primary button moves on; Esc skips; window shortcuts (Ctrl+K,
  Ctrl+1–4, Ctrl+,) wait until the guide closes.
- Screen readers: the card is named "Setup guide", each step title is a
  heading, and "Step 2 of 5" is announced when the step changes.
- Motion: the card fades and rises in (200 ms, decelerate curve); each step's
  content slides 12 px. Windows' "Animation effects" off: everything appears
  at once.
- Native plugin editor windows are hidden while the guide is open, as for
  other overlays.
