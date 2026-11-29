# Changelog

## 1.0.0-alpha.1

First public alpha. Expect rough edges, and please report what breaks.

### Mixer

- One toolbar in the title bar holds the name, Input, Output, the virtual
  microphone button, presets and Settings. Medium windows move Input and
  Output to a row below; narrow windows show **Effects**, **Editor** and
  **Routing** one at a time, chosen with a segmented control.
- The effect list sits on the window like a sidebar: solid effect icons, an
  on/off switch per effect, and actions that appear on hover. The editor pane
  and Settings cards use a translucent glass style.
- Transport buttons keep only their icons on narrow windows.

### Plugins

- Docked plugin editors draw above the rest of the window.

### Audio

- Input, Output and monitoring that are set to the Windows default switch when
  you change the default device in Windows. Devices you picked explicitly stay
  put. A monitor that fails to start retries less often each time.

### Other apps (virtual microphone)

- The button beside **Output** lists every virtual cable Windows has, marks the
  one in use (green when other apps hear yap, amber when something needs
  attention) and switches in one click, turning a cable on first if needed.
  **Stop sending to other apps** returns Output to the device used before.
- Turning a cable on keeps your Windows default speaker and microphone. yap
  restores only the defaults that moved onto the cable, and leaves defaults you
  changed yourself alone.
- The setup card reports an unplugged input instead of a working route, warns
  when yap's Input is the cable's own microphone, and offers **Choose input**.
  It waits briefly after Windows device changes before refreshing, so it doesn't
  show a half-updated state.
- **Cable setup options** has help for the Steam audio driver, VB-CABLE and
  Windows test signing.

### Tray

- The tray menu is a Windows 11 style flyout on a Mica backdrop. It has a
  status header, switches for mute, monitoring and chain bypass, pages for
  input, output and presets, and keyboard navigation. With a screen reader or
  high contrast on, the native menu is used instead.
- A switch flips as soon as you click it and then resyncs with the engine, so a
  change the engine refuses doesn't stick.
- The tooltip shows the audio status.

### Startup

- yap opens faster. Release builds are precompiled, the audio engine starts
  while the window loads, and yap no longer waits for an engine that isn't
  running.
- The window opens at its saved size instead of changing size after it appears.

### Packaging

- The installer looks for the .NET 10 runtime where it is installed, so it no
  longer says the runtime is missing when it is there.
- The executables are `yap.exe` and `yap-engine.exe`, published by wired-in.
  The installer removes the old `MicChain.exe` and `micchain-engine.exe` from
  earlier builds. Settings stay in `%APPDATA%\MicChain`.
- The installer and binaries are not code-signed yet.

### Tools

- `bench/launch-close.ps1` times opening and closing yap, and
  `tools/verify-relaunch.ps1` checks that yap opens again right after closing.
- The UI checks always use yap's main window. They could pick a temporary
  startup window instead, so their close request never reached yap.
- `tools/stop-yap.ps1` asks the engine to shut down cleanly instead of killing
  it.
