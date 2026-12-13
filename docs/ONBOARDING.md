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
- Use *Skip setup* before the summary or press Esc to dismiss the guide.

## Steps

| # | Step | The one decision | Live signal |
|---|---|---|---|
| 1 | Welcome | Start, or skip | Audio engine status |
| 2 | Your microphone | Which input device (and, on 2-input devices, which input) | Input level meter |
| 3 | Pick a starting sound | Try a preset | Ten-second playback or optional headphone monitoring |
| 4 | Connect to other apps | Use a virtual cable or defer setup | Routing status and signal check |
| 5 | Setup summary | Open the mixer or fix the next missing step | Input, destination and sound |

### 1. Welcome

> **Welcome to yap**
> We'll check your mic, improve your sound and help you connect to Discord or other apps.

- Engine connecting: a progress ring and "Starting the audio engine…".
- Engine failed: an error bar with the engine's message and *Reconnect*
  (the same `ConnectAsync` the main window's bar uses). Every step stays
  reachable; controls that need the engine are disabled and say so.
- Buttons: *Skip setup* · *Get started*.

### 2. Your microphone

The input picker shows which mic Windows currently uses. On devices with
multiple inputs, the channel picker explains how to send one input to both
ears. Selecting a different mic or channel clears the previous signal check.

Starting the test temporarily mutes the output unless yap already sends
to a virtual cable. On supported engines this also starts a five-second
level check. The shaded band shows the target for normal speech before
effects. Gain suggestions leave the mic level under the user's control.
The guide offers Windows sound settings if the mic is missing and a
troubleshooting hint if the meter stays quiet.

### 3. Pick a starting sound

On the first visit with an empty, unmodified chain, the guide applies
*Clean voice*. It also offers *Noisy room* and *Game chat*. Other presets
are under *More sounds*. Choosing a preset replaces the current mic effects.

*Record and listen* plays back ten seconds of processed voice. It uses the
monitor device, or the Windows default output when monitoring is off.
Leaving the step cancels the check. The same control is available in
Mic overview and Settings › Audio. Ctrl+K finds it with audio stopped too.

Live monitoring is optional. Use headphones to avoid feedback. The guide
turns off monitoring when leaving the step if it enabled it.

### 4. Connect to other apps

The virtual microphone card from Settings › Audio moves into the guide.
It identifies the recording device to choose in Discord, OBS or a game,
offers setup options if no cable is installed and can check the signal.
*Choose input* returns to the microphone step. *Set up later* allows the
user to continue without a route.

### 5. Setup summary

The title reflects the first outstanding check. A complete setup requires
a connected mic, detected input, a working route and a verified signal.
The summary names the preset and the exact recording endpoint when available.
The repair button returns to the mic or cable step.

*Open mixer* leaves a working cable route running. Without a cable, the
guide stops its own test and reverses only its temporary mute. Monitoring
and sound checks started from the guide are cleaned up before dismissal.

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
a closed window mid-guide does not bring it back unasked. The saved
`SetupStep` lets the user resume from Mic overview, the yap menu or Ctrl+K.
Reaching the summary clears this bookmark.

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
  Ctrl+1–5, Ctrl+,) wait until the guide closes.
- Screen readers: the card is named "Setup guide", each step title is a
  heading, and "Step 2 of 5" is announced when the step changes.
- Motion: the card fades and rises in (200 ms, decelerate curve); each step's
  content slides 12 px. Windows' "Animation effects" off: everything appears
  at once.
- Native plugin editor windows are hidden while the guide is open, as for
  other overlays.
