<p align="center">
  <img src="assets/yap-icon.svg" width="88" height="88" alt="yap icon">
</p>
<h1 align="center">yap</h1>
<p align="center">Your microphone. Your chain.</p>
<p align="center">
  <a href="https://github.com/wiredincorp/yap/releases"><b>Download</b></a> ·
  <a href="https://yap.rip">Website</a> ·
  <a href="https://yap.rip/docs/">Guide</a> ·
  <a href="CHANGELOG.md">What's new</a>
</p>

[![Watch the 50-second tour of yap 1.6](assets/screenshots/yap-video.jpg)](https://yap.rip/yap-1.6.mp4)

yap cleans up your mic before anyone hears it. Pick your mic, add effects or
your own plugins, and Discord, OBS and your games hear the result. It is free,
for Windows 11.

**Version 1.10a** · Windows 11 x64 · MIT OR Apache-2.0 · by [wired-in](https://wiredin.dev)

> [!NOTE]
> Found a bug or have an idea?
> [Tell us](https://github.com/wiredincorp/yap/issues).

## New in 1.10

- **Tune my voice.** Record 12 seconds and say how it should sound. yap measures it on your
  PC, suggests effects and lets you compare before you apply them.
- **Works with AI apps, if you want.** Claude Code, Codex, Cursor and other apps on your PC can
  look at your setup and change it when you say yes. Off unless you tick it in setup:
  [`docs/MCP.md`](docs/MCP.md).
- **Safer presets.** Plugins in a preset are checked every time you pick it.

## New in 1.9.1

- **Tune.** Keeps your voice on the right notes, live, from natural to robot. Its code is
  open: [`engine/tune`](engine/tune).
- **Vocal effects.** Reverb, delay, doubler and saturation, compressor characters and six
  ready-made vocal chains.
- **Every effect has its own page**, with a picture you drag like the equalizer's.
- **Hear yourself without the wait.** With an ASIO interface, your voice can go straight to
  its headphones.
- **Trim a sound again any time.** The soundboard can keep the full track.

## New in 1.9

- **Apps are heard once.** yap knows where each app plays and leaves its own copy out
  there, so nothing doubles in your headphones or in your virtual mic.
- **A calmer mixer.** An app and its helper programs are one strip, everything lines up,
  and the mixer turns into a list when its strips would not all fit.
- **Only the pages you use.** Turn off Headphones, Mixer or Soundboard in
  **Settings › Appearance**.
- **Lighter in the background.** Soundboard sounds give their memory back, and yap does less
  while it waits.

## New in 1.8.5

- **Themes.** Pick a ready-made look, install one from the [Open VSX](https://open-vsx.org)
  store, or set the colour of every layer yourself.
- **Sounds from links.** With the optional [yt-dlp](https://github.com/yt-dlp/yt-dlp) add-on, the
  soundboard takes a sound from a link, with its picture, and opens it for trimming.
- **Pictures on sounds.** Any picture from your PC works too.
- **A new equalizer display**, a mixer that fills its window the way you choose, and a
  footer whose parts you simply drag.

## New in 1.8

- **Rebuilt equalizer.** Shows the sound just before and after the EQ on its own dB
  scale, with dynamic bands, left/right/mid/side, cuts up to 96 dB per octave, peak
  grabbing and multi-band selection.
- **Audible-only mixer.** Only apps making sound get a strip, and shorter strips wrap
  into rows without getting cut off.
- **Modular footer.** Move or hide parts, pick bars, waves or old-school block levels,
  and view the musical key from any tab.
- **Echo warnings.** Tells you when people in a call may hear themselves, with a
  one-click fix and a popup over other windows.

### Why a new app in 1.6?

The old window was built with Microsoft's WinUI. We replaced it with
[GPUI](https://www.gpui.rs), which draws straight on your graphics card. That is
where the faster start and the smaller install come from. The audio engine is the
same one as before. [Everything that changed](CHANGELOG.md#160-a) is in the
changelog.

## What it does

### Mic

![The Mic tab with five effects and the equalizer open](assets/screenshots/yap-mic.png)

- **Effects:** noise suppression, high-pass, gate, equalizer (up to 16 bands),
  compressor, gain, limiter, and pitch up to two octaves up or down.
- **Vocal effects:** Tune keeps your voice on the right notes, live. Reverb, delay,
  doubler and saturation come with six ready-made vocal chains.
- **Your plugins:** VST3 and VST2 plugins run in the same list, with their own
  windows. Each one is tried in a separate process first. If one crashes, the
  rest keeps playing.
- **Quick changes:** drag to reorder, pull sideways to remove, and scroll over an
  effect's icon to set how much of it you hear.
- **Equalizer:** see the sound before and after it, grab a peak to make a band,
  and let bands move only when the sound gets loud.
- **Presets:** start from Clean voice, Broadcast, Podcast, Noisy room, Game
  chat, Meeting or Singing, then save your own. Rename, copy, import and
  export them.
- **Noise suppression** has three settings, from no added delay to the most
  removal. See [how it works](docs/NOISE-SUPPRESSION.md).

### Headphones

![The Headphones tab with a seven-band equalizer](assets/screenshots/yap-headphones.png)

- Tune everything you hear: music, games, calls and your own voice.
- Use five simple sliders, the full equalizer, or a preset for your headphones: search more
  than 6,000 models from [AutoEq](https://github.com/jaakkopasanen/AutoEq) in the app, and
  scroll to switch between yours.
- Needs a spare virtual cable. yap picks the route and says when something is off.

### Mixer

![The Mixer tab with a slider pair for the mic, the soundboard and every app](assets/screenshots/yap-mixer.png)

- Every sound has two sliders: **Others** for your call or stream, **You** for
  your own ears.
- Music, games and browsers show up while they play, each with its own strip. Nobody
  else hears an app until you raise its slider.
- Add a second mic or instrument.
- Hold a strip and drag it to put them in your order.
- **Extra mixes** send their own levels to a recorder or a second app.
- **Hide an app from your speakers** while others still hear it.

### Soundboard

![The Soundboard tab in list view](assets/screenshots/yap-soundboard.png)

- Up to 96 sounds with colors and pictures, as pads or a list.
- Add audio files, or take the sound from a video. Trim it and set its volume.

### Hotkeys

![The Hotkeys page with the keys for muting, talking and playing sounds](assets/screenshots/yap-hotkeys.png)

- Mute, push to talk, hear yourself, effects on or off, and one for every sound.
- They work in other apps and games, also while yap is in the tray.
- Side mouse buttons work too.

### And the rest

- **A footer you arrange:** levels as bars, waves or old-school blocks, the musical key
  of what is playing, mute and more. Right-click it to choose.
- **Echo warnings** when people in a call may hear themselves, with a button that fixes it.
- **Setup guide** for the first start, and a **sound check** to hear how you sound.
- **Works in other apps** through a virtual cable: VB-CABLE, Virtual Audio Cable
  or Steam's.
- **Plugin library** with folders, favorites, search and filters.
- **Keeps running** in the notification area when you close the window.
- **Lock the Windows mic level** so chat apps can't change it.
- **Your look:** light or dark, and Solid, Mica, Mica Alt or Acrylic backgrounds,
  at 100% to 150% size. Lists can be roomy or compact, and small windows work too.

<p>
  <img src="assets/screenshots/yap-narrow-effects.png" width="210" alt="Effects in a narrow window">
  <img src="assets/screenshots/yap-narrow-editor.png" width="210" alt="The equalizer in a narrow window">
  <img src="assets/screenshots/yap-tray-menu.png" width="243" alt="The yap menu in the notification area">
</p>

The screenshots use sample data.

## Install

1. Get `yap-setup-1.10.0-x64-unsigned.exe` from
   [Releases](https://github.com/wiredincorp/yap/releases).
2. Run it. It installs for your account only, with no admin prompt.
3. Windows may ask you to confirm, because the installer is not code-signed yet.
4. Tick **Let AI apps help with your sound** if you want Claude, ChatGPT or another AI app to look at
   your setup and suggest effects. It asks before it changes anything. You can also add it later, in yap's Settings.

You need Windows 11 x64 and the
[Microsoft Visual C++ Redistributable (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).
Most PCs have it already, and setup tells you if it is missing.

**Already have yap?** It finds the update on its own. Your settings, presets and
sounds stay.

## Use

The setup guide walks you through this the first time. By hand:

1. Click the mic button at the bottom left. Pick your mic, then your virtual mic.
2. On the **Mic** tab, open **Presets** and choose **Clean voice**.
3. Press **Start** at the bottom right.
4. In Discord, OBS or your game, pick the matching virtual cable as your mic.

Turn on the headphones button at the bottom to hear yourself. Wear headphones, or
it will feed back.

| Keys | What they do |
|---|---|
| **Ctrl+1** to **Ctrl+4** | Mic, Headphones, Mixer, Soundboard (those that are on, in order) |
| **Ctrl+K** | Search everything |
| **Ctrl+,** or a click on the yap logo | Settings |
| **Ctrl +**, **Ctrl -**, **Ctrl+0** | Interface size |
| **Esc** | Back |

**Closing the window** leaves audio running in the notification area. Right-click
the yap icon there and choose **Stop audio and exit** to end it.

The [guide](https://yap.rip/docs/) has more. Settings and presets are in
`%APPDATA%\MicChain` and logs in `%LOCALAPPDATA%\MicChain\logs`. The folders keep
yap's earlier name so existing setups carry over.

## Known limitations

- yap needs a virtual cable. The setup guide gets VB-CABLE by VB-Audio
  (donationware, www.vb-cable.com) or uses one you have. An unsigned driver of its
  own ([driver/](driver/README.md)) is in the repository but not in this release.
- Plugin latency is shown but not compensated.
- The installer and programs are not code-signed.

## Build from source

You need Rust stable with the MSVC toolchain, and Visual Studio Build Tools with
**Desktop development with C++** and a Windows 11 SDK.

```powershell
./build.ps1 -Configuration Release -Run
```

To try a change, `./build.ps1 -Fast -Run` skips the checks and link-time
optimisation, and `./build.ps1 -Check` runs only the checks. The command above
builds the app (`yap.exe`, in [`ui-gpui/`](ui-gpui)) and the audio engine
(`yap-engine.exe`, in [`engine/`](engine)), runs the format, lint and test checks,
and starts the app. The WinUI app that yap used up to 1.5 is still in
[`app/`](app), but it is no longer built or shipped.

```powershell
target/release/yap-engine.exe --list-devices
target/release/yap-engine.exe --inspect-vst3 "C:/path/to/plugin.vst3"
./bench/soak.ps1 -Seconds 3600 -Configuration Release
```

See [architecture](docs/ARCHITECTURE.md), the [control protocol and DSP](docs/M2.md),
[VST3 hosting](docs/VST3-HOSTING.md), [distribution](docs/DISTRIBUTION.md)
and the [contribution guide](CONTRIBUTING.md).

## License and artwork

Code is **MIT OR Apache-2.0**: [MIT](LICENSE-MIT), [Apache-2.0](LICENSE-APACHE).
Dependencies retain their own terms; see [third-party notices](THIRD-PARTY-NOTICES.md).
The separate sample-derived kernel driver is [MS-PL](driver/kernel/LICENSE-MS-PL.txt).
User-installed plugins are never redistributed.

The original [yap brand board](assets/yap.svg) is preserved byte-for-byte.
The app and README icon are derived from its black glyph and chartreuse
artwork. [Reproduce the derived assets](tools/derive-brand.py) with Python and Pillow.
