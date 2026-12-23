# Clean Windows 11 VM startup check

A manual check that a released installer starts and runs on a Windows 11
machine that has never had yap, a developer toolchain or audio software on it.
It catches missing runtimes, first-run settings bugs and anything that only
works because the build machine happens to have it.

Run it before each public release, on the installer you are about to publish.
It takes about 20 minutes. Write down the results with the release (see the
record at the end).

## The VM

- Windows 11 x64, 23H2 or later (setup requires build 22000 or later), fully
  updated, with a **local** account that is a standard user. Use a separate
  admin account only for installing runtimes.
- No Visual Studio, Rust, Inno Setup, VST3 plugins, virtual cables or
  audio interface drivers.
- An audio input. A Hyper-V VM in an enhanced session can pass the host's
  microphone and speakers through ("Use all my media devices" → audio settings
  in the RDP options). On VMware or VirtualBox, add a virtual sound card with
  input enabled. Without an input, run every step anyway and note it. yap must
  still start and say there is no input.
- Take a snapshot named `clean` before step 1, so you can repeat the check
  from scratch, and run it once more with the runtimes missing.

## 1. Install

1. Copy `yap-setup-<version>-x64[-unsigned].exe` to the VM. Check its SHA-256
   against the release page: `Get-FileHash .\yap-setup-*.exe`.
2. Run it as the standard user. Expect:
   - SmartScreen warns that the publisher is unknown while builds are unsigned.
     **More info › Run anyway** is acceptable; anything else is a failure.
   - No UAC prompt. Setup installs per user.
   - On a VM without it, setup lists **Microsoft Visual C++ Redistributable
     (x64)** as missing and offers to continue. Say **No** the first time and confirm setup exits cleanly.
3. Install it from Microsoft with the admin account, then run
   setup again. It no longer lists anything as missing.
4. Confirm the files: `%LOCALAPPDATA%\Programs\yap\yap.exe`,
   `yap-engine.exe` and `unins000.exe`, a Start menu entry, and **yap** under
   **Settings › Apps › Installed apps**.

## 2. First start

1. Leave **Launch yap** ticked at the end of setup. Time from clicking
   **Finish** to the window showing, and note it. Compare it with the same
   step on a developer machine; much slower needs a look.
2. The window opens at its default size, fully drawn, with no error bar.
3. `%APPDATA%\MicChain\settings.json` now exists. New profiles start
   **stopped and muted**: the transport shows stopped and the output is muted.
4. Task Manager shows one `yap.exe` and one `yap-engine.exe`.
5. Close yap, start it from the Start menu and confirm it reopens at the size
   you left it. Then run it twice quickly: a second window must not open.

## 3. Audio

1. Input and Output list the VM's devices, with the Windows defaults selected.
2. Press start. The status turns to running within 2 seconds, the input meter
   moves when you speak. Without an input, yap shows one clear problem in the
   mixer and keeps retrying quietly; it must not crash or flicker.
3. Unmute and add the built-in EQ, then a compressor. The sound changes and
   the delay figure stays steady.
4. **Settings › Audio** shows the delay and the buffer plan, and **Audio
   engine** is **Auto**.
5. Unplug or disable the input in **Sound settings**. yap says that the
   input is not connected and that it waits for it, and never records from
   another one. Turn the device back on; audio starts by itself.

## 4. Plugins

The VM has no plugins, which is the point.

1. **Settings › Plugins** scans without error and reports none found.
2. Optional: copy one free VST3 plugin into
   `C:\Program Files\Common Files\VST3`, rescan, add it to the chain. The
   library row then shows **First load:** with a load time, and opening its
   editor adds whether the editor fit.

## 5. Other apps (virtual microphone)

1. **Be heard in other apps** in the setup guide offers VB-CABLE and Virtual
   Audio Cable Lite. Nothing is installed until one is pressed.
2. Optional, only on a disposable snapshot: press **VB-CABLE**. Windows asks for
   permission, VB-Audio's setup opens, and after it (and a restart, if needed)
   yap picks the cable by itself, opens the guide and names the microphone to
   choose. The Windows default devices are the ones from before. Then
   use **Check that Discord can hear you** while speaking. Expect "heard" with
   a delay figure. Secure Boot does not block VB-CABLE, which is signed; it does
   block test-signed drivers.

## 6. Diagnostics

1. **Settings › About › Copy diagnostics**. Paste into Notepad. It lists the
   Windows build, the devices with their formats, the buffer plan, the
   underrun counters and the plugin list. It contains no audio and no user
   name (the profile folder reads `%USERPROFILE%`).
2. Confirm nothing was sent: diagnostics only go to the clipboard.
3. Keep the pasted text with the record below.

## 7. Updates and uninstall

1. **Settings › About** shows the version, and **Check now** either finds
   nothing newer or offers the next release. Behind a proxy that blocks GitHub,
   it reports the failure without hanging the window.
2. Uninstall from **Settings › Apps**. Setup closes a running yap first. The
   program folder is removed; `%APPDATA%\MicChain` (settings) and
   `%LOCALAPPDATA%\MicChain` (logs) stay.
3. Reinstall. The previous settings are picked up.

## Record

Copy this into the release notes or the release issue:

```
yap <version> on Windows 11 <build> (<hypervisor>), standard user
Runtimes missing warning:   pass / fail
Install, no UAC:            pass / fail
First start time:           <s>
Starts stopped and muted:   pass / fail
Audio running, meter moves: pass / fail / no input
Missing input is waited for:pass / fail / not tried
Plugin scan, empty:         pass / fail
Cable card, none installed: pass / fail
Copy diagnostics:           pass / fail (attached)
Uninstall keeps settings:   pass / fail
Notes:
```

If a step fails, attach `%LOCALAPPDATA%\MicChain\logs\engine.log` and the
diagnostics text.
