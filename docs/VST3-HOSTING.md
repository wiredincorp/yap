# Live VST3 hosting and the redesigned mixer

## How it works

- **One plugin thread** in the engine owns every plugin instance, controller
  and editor window, with a Win32 message loop (VST3 requires controllers and
  views on a UI thread). Requests reach it through a channel and a
  message-only window, which keeps working during plugin modal loops.
- **Audio** runs on the capture thread. A plugin stage is a slot in the
  `PreparedChain`; its `ProcessorNode` owns planar buffers, a fixed-capacity
  `IParameterChanges` list and a lock-free queue of parameter edits, all
  allocated before audio starts. Blocks are at most 1024 frames.
- **Chain edits** crossfade per built-in segment when plugin positions are
  unchanged, so a plugin still runs exactly once per block. Adding, removing
  or moving a plugin fades the old chain out with its plugin stages passed
  through. Replaced nodes go back to the control side through a bounded return
  queue and are freed there, never on the audio thread.
- **Single-capture fan-out:** one capture stream feeds one chain; the monitor
  is a second output tapped from the processed signal. The earlier design
  opened a second capture and chain for monitoring, which cannot share one
  stateful plugin instance and doubled the cost.
- **Instance reuse:** an instance that leaves the chain is kept for a while (one
  per plugin, four in total, five minutes), and the next load of the same plugin
  reuses it. It first goes back to the state it was created with. If any
  writable parameter then differs from its original value, it is released and a
  new instance is created. Preset switches load far faster, and plugins that
  leak per instance do so much less: RC-20 Retro Color leaves 10,000 event
  handles behind for each one, even when it is fully released.
- **State:** component and controller state are stored as base64 in the
  engine's settings and presets. Clients never send or receive state blobs;
  the engine merges its copy by instance ID. Editor edits are saved at most
  every 2 seconds. A loaded preset gets fresh instances built from its state.

## Native editors

- **Embedded (default):** the editor is a child window of yap's main window,
  owned by the engine process. The app reserves its space in the editor pane,
  reports the position and visible region whenever layout or scrolling changes
  (`plugins.placeEditor`), and the engine clips the window to the pane.
  Every editor is fitted to the pane and never made larger than its own size.
  Resizable plugins shrink in proportion. Others are drawn at a smaller content
  scale, but only if their real window shrinks too: some report a smaller size
  and keep drawing at full size. When an editor still does not fit, yap's window
  grows once to make room, up to its screen. If that is not enough, or the
  window is made smaller again, a note offers **Pop out** and the pane scrolls.
  Plugins that resize themselves report new sizes (`plugins.editorSize`). XAML
  cannot draw over a native window, so the editor hides while a menu, dropdown
  or Settings would overlap it.
- **Popped out:** **Pop out** moves the same window out of the pane, without
  closing the plugin's view, so nothing reloads or flickers. It opens at its own
  size where it was docked, or where it was last left, fully on one screen.
  **Dock** moves the same window back. Closing it with its own close button
  also docks it, with a new view.
- **Fallback:** plugins without an editor, or by choice, get yap's parameter
  list, filtered to automatable parameters (editor-only and MIDI proxy
  parameters behind a checkbox).
- **Popup menus and dropdowns inside embedded editors:** embedded editors are
  cross-process `WS_CHILD` windows owned by `yap-engine.exe` and parented to
  `yap.exe`'s `WinUIDesktopWin32WindowClass`, all running on the engine's
  dedicated `yap-plugins` UI thread (`OleInitialize`, Per-Monitor V2 DPI
  awareness, live `GetMessageW`/`TranslateMessage`/`DispatchMessageW` pump,
  `IPlugFrame::resizeView`, no `WS_EX_NOACTIVATE`, `WM_MOUSEACTIVATE` returning
  `MA_ACTIVATE`). Investigation against installed plugins on Windows
  (`Auto-Tune Pro` VST3 / JUCE 6.1.4, `soothe2` VST3 / JUCE 5.4.7,
  `RC-20 Retro Color` VST3 / JUCE, `Serum 2 FX` VST3 / VSTGUI `TrackPopupMenu`,
  `SonoBus` VST3 / JUCE 7.0.8, `ValhallaVintageVerb` VST2 / JUCE 6.0.8,
  `FabFilter Pro-Q 3` VST2 / `TrackPopupMenu`) found three concrete mechanisms
  behind intermittent popup/dropdown dismissal in embedded editors:
  1. **Cross-process `GetForegroundWindow()` boundary:** while embedded,
     `GetForegroundWindow()` returns `yap.exe`'s top-level HWND (PID of
     `yap.exe`), never a window owned by `yap-engine.exe`. Frameworks that check
     only `GetWindowThreadProcessId(GetForegroundWindow()) == GetCurrentProcessId()`
     (such as JUCE 5's `Process::isForegroundProcess()` before JUCE 6 added
     `isEmbeddedInForegroundProcess` via `GetAncestor(hwnd, GA_ROOT)`) see
     `false` for top-level `PopupMenu`s (`soothe2` and `RC-20` avoid this
     because their menus are rendered as in-window child components). Even
     JUCE 6+ (`Auto-Tune Pro`) immediately creates and destroys all popup and
     shadow HWNDs when a click arrives before `GetForegroundWindow()` settles
     to `yap.exe` (reproduced via `SetWinEventHook`: `CREATE`/`SHOW`/`DESTROY`
     burst ending with 0 visible popups).
  2. **Missing foreground lock grant for embedded editors:** `yap.exe`
     previously called `AllowSetForegroundWindow(engine.Info.Pid)` only on pop
     out, not when embedding, re-showing an embedded editor, or re-activating
     `yap.exe`, allowing Windows' foreground lock to intermittently reject
     `SetForegroundWindow` calls made by `TrackPopupMenu`-based or popup-owning
     plugins depending on which process received the previous input event.
  3. **Win32 focus staying on WinUI's `InputSite`:** clicking a plugin control
     that does not itself call `SetFocus` left Win32 focus on `yap.exe`'s
     `InputSite` (`0` `EVENT_OBJECT_FOCUS` events observed in `yap-engine.exe`
     across embedded clicks), routing `Esc`/arrow navigation to `yap.exe`
     instead of the plugin dropdown.
  Hardening: `yap.exe` grants `AllowSetForegroundWindow(engine.Info.Pid)` on
  embed, when showing an embedded editor, and on window activation; and
  `YapPluginEditor`'s `WM_PARENTNOTIFY` mouse-down handler ensures the root
  ancestor (`yap.exe`) is foreground and transfers Win32 focus into the plugin's
  child window when focus is still outside the editor. Plugins whose framework
  strictly requires `GetForegroundWindow()` to belong to the plugin's own
  process for top-level popups still need **Pop out** (where `YapPluginEditor`
  is top-level in `yap-engine.exe`) or yap's own parameter dropdowns.

## Safety

1. Before a plugin first joins a chain, the engine runs
   `yap-engine --probe-vst3 PATH --class ID` in a disposable process with
   a 20-second limit. It must initialize, accept float buses and
   process audio. The main buses are tried as stereo in and out, then mono in
   with stereo out, mono, and stereo in with mono out. A mono input gets the
   average of left and right; a mono output is sent to both sides. The layout
   used is recorded with the plugin's first load time, latency and editor fit
   in `plugin-compatibility.json` beside the settings. Results are cached per
   module path, class, size and date.
2. **Per-plugin quarantine, in process.** Every `process` call runs inside a
   structured exception handler (`engine/micchain-engine/src/host/guard.c`,
   compiled with MSVC through `cc`; Rust has no `__try`). The plugin is called
   directly from the `__try` block, so unwinding never crosses Rust frames, and
   exceptions a plugin handles itself never reach the handler. When a call ends
   in an exception (access violation, illegal instruction, stack overflow, an
   escaped C++ exception and so on), that block passes through dry and the
   node bypasses the plugin from then on. The control side notices within one
   50 ms tick, clears the slot from the running path, and reports the instance
   as quarantined. Every other effect keeps processing; audio is never
   reopened. A crashed instance is never called again, not even to release it:
   its node and instance are leaked, and its module stays loaded.
3. **Per-plugin quarantine after a hard crash.** Some failures end the process
   anyway (`abort`/`__fastfail`, heap corruption found later, a crash on the
   plugin thread). Before calling into a plugin, the audio thread and the plugin
   thread write the instance's key to `plugins-crash-site.bin`, a 32-byte
   file-backed mapping next to the settings. The audio thread only does a
   single atomic store into memory that is already mapped. The pages belong
   to the system file cache, so they survive the process dying. After an
   unexpected exit, the engine quarantines only the instance named there and
   loads the rest normally. The plugin thread also sets the record while
   dispatching queued Windows messages to an editor container, its children
   or owned popups. An editor fault that ends the engine uses this restart path.
4. `plugins-active.marker` exists while plugins load and are loaded. If it is found at
   startup and the crash site names no instance in the chain (for example, a
   crash in the engine's own code or on an untracked plugin thread), plugins
   stay paused as before. Audio runs without them, and the app offers
   **Resume plugins**.
   The marker holds the number of times Windows has started, so a power cut or
   a PC that restarted does not count as a crash. Shutting Windows down and
   installers end the engine cleanly (`WM_ENDSESSION`). Resumed plugins load
   while audio keeps running and are then faded in.
5. Modules load from plain drive paths. Rust's verbatim `\\?\C:\...` form made
   RC-20 show a "wrong binary location" dialog.

A plugin that hangs does not crash, so it gets its own treatment
([`health.rs`](../engine/micchain-engine/src/host/health.rs)). All plugins
share one thread. A request to it gives up after 5 s (15 s for loading), and
further ones fail at once until the thread is free. The chain runs without the
plugins that wait, and they go in when it is. A plugin still hanging when the
engine exits is quarantined at the next start. An editor inside the app's window
shares its input queue with the app, so after 3 s without a sign of life the
engine detaches the two threads and the app stays usable.

Quarantine is per instance, kept in `plugins-quarantined.json` across
restarts, and lasts until that instance is retried or removed from the chain.
Protocol (additive; advertised as `plugins.quarantine.v1`):

- Each `plugins[]` entry in `AudioState` has `quarantined: bool`. When it is
  `true`, `loaded` is `false` and `error` says what happened, for example
  "Turned off after it crashed while processing audio (access violation
  0xC0000005). The rest of the chain keeps running." An `audio.state` event is
  pushed when an instance is quarantined.
- `plugins.resume` takes an optional `{ "id" }`: with it, only that instance
  is retried with a fresh instance, through a normal chain update, without
  interrupting the others. Without it, the request behaves as before and also
  retries every quarantined instance.
- `MicChain.EngineClient`: `PluginStatus.Quarantined` (defaults to `false` for
  older engines) and `EngineConnection.RetryPluginAsync(id)`. The mixer marks
  the affected row **Stopped after a crash** and shows the reason in the effect
  pane. **Retry** is available there and in the row menu when the engine
  advertises `plugins.quarantine.v1`.

This is crash containment, not a security sandbox: plugins run in the engine
process once they pass the check. A plugin that corrupts memory without
faulting can still harm the engine before anything notices.

## Verification

```powershell
$env:YAP_VST3_FIXTURE = "bench/tmp/vst3-fixture/release/examples/gain.dll"   # tools/verify-vst3-fixture.ps1 builds it
$env:YAP_VST3_EDITOR  = "C:/Program Files/Common Files/VST3/RC-20 Retro Color.vst3|01EFCDAB8291EBFA786C6E4178615243"
cargo test -p micchain-engine --test vst3_host
# Reused instances match new ones, and editors fit and pop out (PATH|CLASSID and LABEL|PATH|CLASSID, separated by ;):
$env:YAP_VST3_REUSE   = $env:YAP_VST3_EDITOR
cargo test -p micchain-engine --test vst3_host reused
$env:YAP_VST3_EDITORS = "RC-20|$env:YAP_VST3_EDITOR"
cargo test -p micchain-engine --test editor_fit
# Reported plugin latency reaches audio.state (starts muted audio on the default devices):
$env:YAP_VST3_LATENT  = "C:/Program Files/Common Files/VST3/oeksound/soothe2_x64.vst3|01EFCDAB8291EBFA4F656B5353746842"
cargo test -p micchain-engine --test control_protocol latent
cargo test -p micchain-engine --test plugin_quarantine   # builds the crash fixture itself
./build.ps1 -Configuration Release
./tools/verify-native-plugins.ps1 -AppPath <MicChain.exe>
```

- Host tests: the gain fixture processes at unity and follows a parameter edit
  numerically. RC-20 Retro Color, soothe2 (both with separate controllers) and
  Fresh Air (single component) each load, list parameters, process, open and
  close their editor, and restore an automatable parameter from saved state.
- Protocol tests: a plugin loads through `chain.set`, runs in the live path on
  the Focusrite at 192 kHz, takes edits, keeps its instance across chain edits
  and is released when removed while audio continues. The C# tests do the same
  through the real engine binary, including the isolated check and rejection
  of a file that is not a plugin.
- Quarantine (`cargo test -p micchain-engine --test plugin_quarantine`), using
  the deliberate-crash fixture `engine/vst3-crash-fixture`. This is yap's own
  test-only VST3 on the same bindings as the gain example. It is a stereo gain
  whose `Crash` parameter (normalized 1/3, 2/3, 1) causes an access violation in
  `process`, `abort` in `process`, or `abort` in the controller. By default it
  passes the isolated check. The tests build it on demand into
  `bench/tmp/vst3-crash-fixture` (or use `YAP_VST3_CRASH_FIXTURE`):
  - Two instances in a `ChainProcessor`, each at gain 0.5 (input 0.5, output
    0.125). After the first one raises an access violation, the output is
    0.25: only the survivor processes. The survivor still follows a new edit
    (0.125), the crasher reports `access violation 0xC0000005`, refuses further
    calls and is left out of state saves, and its quarantine is persisted
    across a new host and cleared by a retry.
  - A child engine (this test binary re-run with a real settings folder and the
    real isolated check) loads both instances, and the crasher aborts the
    process from its controller. The next engine reports only the crasher as
    quarantined, with `pluginsSuspended` null. The survivor is loaded, and
    `plugins.resume {id}` brings the crasher back.
  - The same restart test also triggers an abort from a posted Windows message
    in the native editor's child window, after the attach call has returned.
  - Through the control protocol with live, muted audio (skipped without
    devices; ran here on the Focusrite at 192 kHz): an access violation
    in `process` produces an `audio.state` event with the instance quarantined
    while `status` stays `running`. The survivor stays loaded and takes edits,
    and a retry reloads the crasher without reopening audio.
  - Unit tests: the SEH guard contains a real access violation and the thread
    keeps working; the crash site survives in its file and is reset on open; a
    crash site naming an instance quarantines only it, and one naming nothing
    in the chain still pauses everything.
- The native UI harness passed all 13 checks on 2026-11-16
  It starts muted audio,
  embeds RC-20 and Fresh Air, swaps between them, edits Fresh Air through the
  parameter list, opens and closes its own window, adds soothe2 from the effect
  browser, and checks Settings, a 900 px and a 2200 px window and state
  persistence. All of this used an isolated instance.
- On 2026-11-20, `./tools/verify-plugin-quarantine.ps1` crashed an isolated
  engine with audio stopped and muted, reconnected, confirmed that the
  survivor stayed loaded, then used the mixer’s **Retry** button.
- On the same day, `./tools/verify-native-plugins.ps1 -SkipBuiltIns` ran
  RC-20, Fresh Air and soothe2 on a muted 48 kHz route and confirmed that the
  mixer showed the engine's combined 44 ms of reported plugin latency.

## Known limits

- The desktop could not be screen-captured during this run. Captures were
  rendered per window, which shows GPU-drawn plugin editors (Fresh Air) as
  blank even though the harness confirmed their windows were present and
  visible. Please check those editors by eye.
- Embedding relies on cross-process child windows, as plugin bridges commonly
  do. A plugin that hangs its UI thread can make yap's window slow to respond
  until the engine is restarted.
- Plugin latency adds delay to the live signal. The effect pane shows each
  plugin's reported latency and the mixer shows the chain sum in milliseconds
  when it has an active sample rate and a nonzero sum. The engine reads
  latency once each node is prepared and includes the uncompensated sum in
  `audio.state.pluginLatencySamples`. Inline and High quality noise suppression's delay is
  reported beside it in `audio.state.effectLatencySamples`. When a running plugin reports a new
  latency (`restartComponent(kLatencyChanged)`, or `audioMasterIOChanged` from
  a VST2 plugin), the plugin thread reads it again and the next meter tick
  publishes a new `audio.state`, so the figures follow a lookahead or quality
  change within about a tenth of a second without restarting audio. Measured values and
  processing time: `bench/plugin-chain-latency.ps1`. The sum leaves out
  plugins that are switched off and a bypassed chain, which the DSP skips.
  A plugin row in the chain shows "+N ms" once its delay passes 2 ms, and
  the plugin pane names the plugin's own low-latency setting when its
  parameter names show one (low or zero latency, lookahead, linear phase, a
  latency or phase mode). yap only suggests it: plugins have no standard
  way to declare such a mode, so a plugin whose names don't match gets no
  hint.
- Attribution covers host calls and queued messages dispatched by the host
  to tracked editor windows. A plugin-owned message loop, a synchronous
  message delivered outside a tracked call, or a crash on another thread can
  still trigger the global pause. If audio and editor calls are both in flight,
  recovery currently favors the audio record. The host leaves terminating
  editor faults to process restart because a broken window procedure may
  leave its UI thread and window tree in an unsafe state.
- A quarantined instance whose editor was embedded loses that editor when it is
  retried or removed; closing it is the one call made into a crashed plugin.
- The old appearance/chain/interactions/layout/lifecycle/scales harnesses have
  been folded into `verify-native-plugins.ps1`. It addresses only its own app
  PID, profile and pipe and uses UI Automation without input injection. Captures
  render the off-screen window and its embedded editors with PrintWindow.
