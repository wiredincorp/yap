<p align="center">
  <img src="assets/yap-icon.svg" width="88" height="88" alt="yap icon">
</p>
<h1 align="center">yap</h1>
<p align="center">Your microphone. Your chain.</p>
<p align="center">A native Windows 11 microphone processor, built with WinUI 3 and Rust.</p>

![The yap mixer running on Windows](assets/screenshots/yap-mixer.png)

yap cleans up your microphone before anyone hears it. Pick your mic, build a
chain of effects or VST3 and VST2 plugins, and send the result to your speakers,
headphones, or a virtual cable so Discord, OBS and every other app hear the
processed voice. The window is native WinUI 3; the audio engine is Rust and
keeps running in the notification area after you close the window.

**Version 1.3.0-a** · [Website](https://yap-wiredin.vercel.app) · Windows 11 x64 · MIT OR Apache-2.0 · by [wired-in](https://wiredin.dev)

> [!NOTE]
> yap is in **alpha**. It works day to day, but expect rough edges and changes
> between builds. Please [report bugs and ideas](https://github.com/wiredincorp/yap/issues).

## Features

- **Built-in effects:** high-pass, gate, parametric EQ (up to 8 bands you drag
  on the response curve), compressor, gain and sample-peak limiter. Each has a
  graphical editor with sliders and exact values, docked or in its own window.
- **Noise suppression** removes fans, hum and room noise with no added delay,
  or, if you choose, a little more of it for about 20 ms of delay, or
  DeepFilterNet's High quality for 55 ms and more CPU
  ([how](docs/NOISE-SUPPRESSION.md)). The gate can open only for a voice, so
  a cough or a keyboard doesn't open it.
- **VST3 and VST2 plugins** run in the same chain. A plugin's own interface opens inside
  yap or in a separate window, and its state is saved with your settings and
  presets. Plugins without an interface get yap's parameter controls.
- **Safe with third-party code:** every plugin is first loaded and run in a
  throwaway process before it joins your chain. A plugin that crashes is
  stopped on its own, the rest of the chain keeps playing, and **Retry** brings
  it back. Plugin windows belong to the engine, so they cannot take the app down.
- **Use yap as a microphone in other apps** through a virtual cable you already
  have (VB-CABLE, Virtual Audio Cable or Steam's). **Settings › Audio** finds the
  cable, turns it on, matches its formats and levels, and tells you which
  microphone to pick in the other app. The button beside **Output** switches
  between cables in one click.
- **Monitoring** on a second device (use headphones). **What you hear while speaking** in
  Settings › Audio trades effects for delay in your headphones only: the full
  chain, the effects before the first one that adds delay, or your mic alone.
  What others hear never changes.
- **Where the delay comes from**: click the delay in the footer and its
  **Delay** list splits it into the input buffer, the pacing margin, each
  plugin and noise suppression, the output buffer and the virtual cable.
  Plugins that add more than about 2 ms show it on their row.
- **ASIO buffer** (Settings › Audio engine): pick **Lowest**, **Balanced**
  (the interface's own setting, the default) or **Safe**. yap suggests one
  step up if dropouts keep coming, and never changes it on its own.
- A mute for the processed output, chain and per-effect bypass, and versioned
  JSON presets you can save, load, import and export.
- **Sound check** records 10 seconds of your processed mic and plays it back,
  so you hear yourself as others do (Settings › Audio, the setup guide, or
  Ctrl+K).
- **Input channels**: a mic on one input of an interface with two (or more)
  inputs is heard in both ears. yap takes **Mono · Input 1** by default; pick
  another input, **Mono · Both mixed** or **Stereo** from the status menu at
  the bottom right, under **Input channels**, or in **Settings › Audio**.
- Open **Mixer** (**Ctrl+5**) to balance your voice, soundboard and
  shared apps. **Others hear** changes the sound sent to your call or
  stream. **My monitor** changes only your own playback through yap.
  Windows already plays most apps, so leave their monitor at zero to
  avoid hearing them twice.
- Drag a fader, use **−** and **+** or the arrow keys for one percentage
  point at a time, or click the percentage and type a value from 0 to 100.
  **Enter** applies it and **Esc** cancels. The speaker button sets that
  source to zero for the selected mix. Press it again to restore the level.
- **Add source** (**Ctrl+3**) lets you share music or a game, adjust the
  volume of each app or enable a second input. Leave your call app off
  to avoid echo. Choose **Done** to return to the faders. The default
  app fader shows a single app's name or **App audio** for several apps.
  Use **Advanced › Add app group**, then assign apps in **Add source**
  to give each group a separate fader.
- Open **…** on a source to see its settings. The soundboard, app groups
  and second input have separate effects, mute and gain up to 200 %.
  For a second microphone or instrument, choose its device and buffer
  here. **Steady** (40 ms) is the default. **Balanced** (25 ms) and
  **Quick** (15 ms) reduce delay with more risk of clicks.
- Choose **Mixer › Advanced › Add mix** to create up to four more mixes,
  such as a chat without the music or a recording with everything. Each
  has its own levels, mute and outputs. Each mix needs its own virtual
  cable, which the other app picks as its mic. Muting yap silences them all.
- To share an app without hearing it yourself, turn on **Hide selected
  apps from my speakers** in **Mixer › Advanced**. Choose an output you
  don't listen to, then use the app's speaker button to send it there.
  Keep **My monitor** at zero for its group. This uses an undocumented
  Windows setting that an update can break. yap reports problems and
  puts apps back when it stops.
- **Effects on what you hear** (formerly Headphone EQ): a second effect chain
  for everything you hear (music, games, calls and your own monitor). Pick
  **Headphones** or press **Ctrl+4**. **Ctrl+1** takes you back to Mic.
  You need a spare virtual cable. Choose **Set up headphone EQ**, pick the cable
  and your headphones, and keep **Play all Windows sound through it** on. yap
  then makes the cable the Windows output while headphone EQ is on, and puts
  your old output back when you turn it off or quit. The card at the top of
  the chain says whether it is working and offers the fix when it is not.
  The headphone chain takes yap's built-in effects; plugins stay on the mic
  chain. Your monitor passes through the cable, so it is a few milliseconds
  later while headphone EQ is on.
- **Gain lock**: chat apps with automatic gain keep moving your microphone's
  Windows level. Turn on **Lock the Windows mic level** in **Settings › Audio**
  and yap puts the level back whenever another app changes it, while yap's
  microphone is on. Off by default; turn it off to change the level yourself.
- **Meters** with real ballistics: instant attack, steady release, peak hold.
  The input meter shows a target band for your speaking level; click it and
  talk for 5 seconds for a suggested mic gain.
- **A clean, adaptive window.** Routing, presets and Settings share one toolbar
  with the title bar. The effect list sits beside a glass editor pane; drag
  effects to reorder them and drag the divider to resize. On narrow windows yap
  shows **Effects**, **Editor** and **Routing** one at a time. Light, dark or
  system theme; Solid, Mica, Mica Alt or Acrylic backgrounds with a tint;
  100–150% interface scale.
- **Tray menu** with the essentials, so the window can stay closed: status and
  route at a glance, mute, monitor, bypass, input and output pickers, presets,
  start/stop and exit. It follows the Windows light or dark mode and stays sharp
  at any display scale.

<p>
  <img src="assets/screenshots/yap-narrow-effects.png" width="210" alt="Effects on a narrow window">
  <img src="assets/screenshots/yap-narrow-editor.png" width="210" alt="Editor on a narrow window">
  <img src="assets/screenshots/yap-narrow-routing.png" width="210" alt="Routing on a narrow window">
  <img src="assets/screenshots/yap-tray-menu.png" width="220" alt="The yap tray menu">
</p>

More: [plugin library](assets/screenshots/yap-plugin-library.png) ·
[appearance](assets/screenshots/yap-appearance.png) ·
[audio settings](assets/screenshots/yap-audio.png) ·
[about](assets/screenshots/yap-about.png)

## Install

You need **Windows 11 x64**, the
[.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0) and the
[Microsoft Visual C++ Redistributable (x64)](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).

Download `yap-setup-1.3.0-a-x64-unsigned.exe` from
[Releases](https://github.com/wiredincorp/yap/releases) and run it. It installs for your user only, into
`%LOCALAPPDATA%\Programs\yap`, with no admin prompt, and warns if a runtime is
missing. The installer is not code-signed, so SmartScreen may ask you to
confirm. Upgrading from an earlier build keeps your settings and presets.

To build the installer yourself, see [distribution](docs/DISTRIBUTION.md)
(`./installer/build-installer.ps1`, needs Inno Setup).

## Use

1. In the setup guide, choose your physical mic. Start the check and speak
   normally for five seconds. Aim for the shaded part of the input meter.
2. Try **Clean voice** and choose **Record and listen** to hear your voice
   with effects. You can do this before you have a virtual cable.
3. Choose **Connect to other apps** to send your sound through a virtual
   cable. The guide offers Steam and VB-CABLE setup options if you need one.
4. Choose **Check virtual microphone** and speak. In Discord, OBS or your
   game, select the exact recording device the guide names as the input.
   This check verifies sound at the cable. Check the app's own input meter too.

The four tabs stay in the title bar when there’s room and move below it in a
narrow window. Each section remembers its last view while yap is open.

- **Mic** (**Ctrl+1**) edits your voice. Open **Mic overview** to try a
  starting sound or resume setup. Use **+** to add an effect or plugin.
- **Headphones** (**Ctrl+4**) has separate playback devices and effects.
  Changing this chain leaves the mic chain alone.
- **Mixer** lets you choose apps to share (**Ctrl+3**) and adjust mix
  levels (**Ctrl+5**). To soften music in a call, select **Others hear**
  and lower the music fader. Its normal Windows playback stays the same.
- **Soundboard** (**Ctrl+2**) lets you add and play sounds. The number keys
  **1–9** play the first nine pads.

**Closing the window** leaves audio running in the notification area. Click the
yap icon to reopen the window, or right-click it for the menu. **Stop audio and
exit** there ends everything.

**Global hotkeys** (Settings › Hotkeys) mute, push to talk, turn the monitor
on or off, stop sounds and play soundboard pads from any app, games
included. Configured shortcuts stay available when you close the window to
the tray. **Quit yap** releases the shortcuts. Conflicts appear by the key
in Settings. No shortcuts are registered until you choose one.

**Ctrl+K** searches yap, including app sharing and mix levels. **Ctrl+,** or **Alt+S**
opens Settings and **Esc** goes back.
Access keys **I** and **O** open Input and Output, and **V** opens the virtual
microphone menu.

Your settings and presets are in `%APPDATA%\MicChain`, and logs are in
`%LOCALAPPDATA%\MicChain\logs`. The folder names come from yap's earlier name
and stay so existing setups carry over.

## Known limitations

- yap does not include its own virtual microphone driver; it uses a virtual
  cable that is already installed. An unsigned WaveRT driver
  ([driver/](driver/README.md)) is in the repository but is not part of this release.
- Plugin latency is reported but not compensated.

- The installer and binaries are not code-signed.

## Build from source

| Prerequisite | Needed for |
|---|---|
| Rust stable 1.88+ with the MSVC toolchain | Audio engine |
| Visual Studio Build Tools, **Desktop development with C++**, Windows SDK 10.0.26100 or newer | MSVC linker and Windows APIs |
| .NET 10 SDK | WinUI app and client |

```powershell
./build.ps1 -Configuration Release -Run
```

This builds the engine (`yap-engine.exe`) and the app (`yap.exe`), runs
formatting, lint and test checks, and starts the app. The output folder holds
everything yap needs, including the Windows App SDK files. To build while yap
is running, use a separate output folder so the running copy stays untouched:
`./build.ps1 -Configuration Release -OutputRoot app/bin/Preview`.

Diagnostics and UI checks:

```powershell
target/release/yap-engine.exe --list-devices
target/release/yap-engine.exe --inspect-vst3 "C:/path/to/plugin.vst3"
./bench/soak.ps1 -Seconds 3600 -Configuration Release
./tools/verify-native-plugins.ps1 -SkipPlugins   # mixer, Settings, layouts, scales
./tools/verify-minimal-ui.ps1 -AppPath <path-to-yap.exe>
./tools/verify-cable-setup.ps1 -AppPath <path-to-yap.exe>
./tools/verify-relaunch.ps1 -AppPath <path-to-yap.exe>
./bench/launch-close.ps1 -AppPath <path-to-yap.exe>   # launch and close times
```

The UI checks run yap in an isolated, muted session through UI Automation;
they never touch your own settings.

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
