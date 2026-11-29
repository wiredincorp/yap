# yap Virtual Mic: proposed M6 design

Status: **kernel development authorized; unsigned bring-up implementation**.
Prepared 2026-11-16. After this design and the prototype were presented, the user
explicitly authorized installing the WDK and continuing the actual driver.
The visible render/capture pair below is implemented in `kernel/`; installation,
runtime acceptance and distribution signing remain separate gates. The design
review covered the transport, separate licensing, bounded transfer work, lock
ordering and synchronous teardown. No signing credentials or test target have
been supplied, so this is not a release approval.

## Endpoint and transport contract

Build a separate Windows 11 x64 PortCls/WaveRT virtual adapter, using Microsoft's
[SimpleAudioSample](https://github.com/microsoft/Windows-driver-samples/blob/main/audio/simpleaudiosample/README.md)
as the framework reference. That sample implements virtual speaker and microphone
devices. It is a starting point, not a ready-made cable: its generated test audio
must be replaced with actual render-to-capture transport. A sample fork must pin
the upstream commit and retain all applicable license notices before importing
source.

Expose two active, ordinary audio endpoints:

- Render: **yap Send**, stereo PCM16 at 48,000 Hz. The engine selects its opaque
  Windows endpoint ID using the existing output setting.
- Capture: **yap Virtual Mic**, mono PCM16 at 48,000 Hz. Apps select it as their
  microphone. Stereo is averaged with a widened signed sum, truncated toward
  zero. No gain or DSP is applied here.

The shared Windows audio engine handles application format conversion, render
mixing and capture fan-out. Initially support one host stream per direction;
multiple shared-mode clients use Windows' mix/fan-out. Additional raw KS pins,
exclusive access, more sample rates, ARM64 and concealment of the render endpoint
are outside the first bring-up. Actual format negotiation with the existing
engine must be verified on the test target before claiming compatibility.

Keep both endpoints visible. Never select them as Windows defaults automatically.
Do not identify them only by friendly name: the eventual package needs stable
product properties, and selection must persist actual endpoint IDs. Do not use
another vendor's cable as proof that this product endpoint exists.

Plain WASAPI avoids adding a user/kernel IOCTL protocol, shared-memory mappings
or a feed service. It also means other local audio applications can render into
the feed, and capture permission/session behavior follows Windows audio policy.
This is an ordinary audio device, not an authenticated private channel. Session
isolation and routing between simultaneous logins must be investigated on the
target before shipping. The visible playback name is an explicit usability cost.

## Buffering, time and failure rules

The [shared transport](shared/bridge_core.h), compiled into both the kernel
driver and user-mode tests, defines a bounded queue of 960
mono frames (20 ms at 48 kHz). This is capacity, not a target delay or latency
claim. Driver timing should use one monotonic QPC-based virtual device clock for
both stream positions; physical microphone-to-virtual-device drift compensation
remains in the existing engine. Owning both virtual endpoints does not eliminate
that independent physical clock.

In user-mode tests, callers serialize render submission and capture reads. The
kernel adapter must supply correct synchronization and elapsed-time scheduling:

1. On capture RUN, start a fresh position, clear queued samples, and progress at
   the negotiated rate. A missing producer yields initialized silence, never a
   repeated old buffer. Render RUN with no capture consumer discards input.
2. Transfer each completed render region exactly once, including circular-buffer
   wrap. Average stereo PCM16 into mono. Capture drains available frames and
   zeroes every missing destination frame. Driver notifications and byte/frame
   positions must advance during silence.
3. Overflow evicts the oldest queued audio and increments a frame counter.
   No callback allocates, logs, waits or retries indefinitely. Bound each
   transfer to validated negotiated buffers; the model accepts arbitrary spans
   for testing and is not an input-validation layer.
4. Any transition between running and non-running on either stream flushes queued
   data. PAUSE/STOP, teardown after engine death, capture restart, device removal
   and power resume cannot deliver samples from the preceding run. Repeated RUN
   notifications do not flush audio.
5. Cancel timer/DPC work and drain references before freeing stream/device
   storage. Handle long scheduling gaps by advancing positions from elapsed
   clock time and discarding stale regions; do not replay a suspended buffer.

The tests cover sample order, queue bounds, lifecycle flushes, accounting and
the exact fractional clock arithmetic used by the driver. The kernel adapter
adds nonpaged storage, spinlock serialization (stream position then bridge),
one-ms EX_TIMER callbacks with notifications based on completed frames, bounded
notification registration and power epochs that invalidate stale DMA contents.
Tests do not prove actual timer scheduling, WaveRT ownership, concurrent callback
behavior, application fan-out, IRQL safety or PnP/power correctness at runtime.

## Kernel implementation and validation

The pinned, separately licensed sample-derived project is now present with its
own package version, hardware ID and product GUID. Test tones, disk audio dumping,
sample API demonstrations and advertised hardware volume/mute nodes were removed.
The package INF describes the implemented render/capture topology; no installer
or automatic driver loading is included. See [provenance](kernel/UPSTREAM.md).

Use nonpaged, device-owned bounded storage and documented kernel primitives.
Review synchronization, stream reference lifetimes, timer cancellation and
maximum lock-held work before using the prototype's rules in a WaveRT callback.
Treat user-accessible WaveRT storage as mutable; do not rely on payload or
metadata remaining unchanged after validation. Expose no private control device
or IOCTLs for v1. Review all inherited sample property handlers as well as added
code; a smaller custom API does not make the inherited surface automatically safe.

Bring-up acceptance, in order:

1. Build x64 Debug and Release with a matching SDK/WDK and supported compiler.
   Run static analysis and INF verification; preserve reproducible source/package
   metadata. Run the existing user-mode tests as a separate check.
2. Use a disposable Windows test target with recovery/debugging available.
   Verify endpoint enumeration, format rejection/negotiation, state transitions,
   notification cadence and positions before live input. Test signing/provisioning
   belongs to that target, not the machine currently running the app.
3. Send a known deterministic signal through WASAPI render and record through
   WASAPI capture. Compare downmixed samples after aligning conversion/buffering;
   test non-aligned periods, wrap, bursts, starvation, process kill/restart,
   sleep/resume, remove/reinstall, and long scheduling stalls.
4. Exercise Discord and OBS simultaneously in shared mode, with real input and
   monitoring. Verify mute, bypass and engine exit produce the expected capture
   signal. Run a 60-minute recording and measure discontinuities and drift.
5. Run Driver Verifier, HVCI/memory-integrity checks and applicable audio HLK
   tests. Measure actual added latency and CPU before changing the capacity or
   claiming lower latency than an existing cable.

## Toolchain and signing review

The read-only [environment check](check-environment.ps1) probes installed kit
headers/libraries, INF tooling and Visual Studio integration. WDK 26100.6584,
the VS2022 driver build integration and x64 Spectre runtime libraries were installed
with the user's authorization. Microsoft's current
[WDK guidance](https://learn.microsoft.com/en-us/windows-hardware/drivers/download-the-wdk)
offers WDK 26100.6584 for continued Visual Studio 2022 use, and the newer
WDK 28000.2526 with Visual Studio 2026. SDK and WDK build numbers must match.
This project pins SDK/WDK build 26100 and KMDF 1.15. The installed kernel tools
and integration checks pass; the driver itself has not been installed.

For distribution, Microsoft's
[signing guidance](https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/driver-signing-offerings)
recommends HLK-tested dashboard signing. It labels attestation as a testing
route, requires an EV certificate for attestation submissions, and excludes
attestation packages from retail Windows Update. Plan for WHCP/HLK and Hardware
Developer Program onboarding; an app Authenticode signature alone is not a
kernel-driver distribution plan. Preproduction signing also requires explicit
test-device provisioning and is not trusted by ordinary retail devices.

Review must record:

- Acceptance of the visible render/capture pair, initial PCM formats and
  cross-session behavior investigation.
- The pinned sample base, license inventory, kernel project scope and lifecycle
  synchronization design.
- A designated test target and a recoverable driver-debugging/provisioning plan.
- Package publisher/ownership, submission credentials, signing budget, HLK
  responsibility, install/update/removal ownership and supported OS policy.

A local non-exportable development signing key was created with the user's
authorization, and its public certificate was trusted in LocalMachine Root and
TrustedPublisher. The test-signed package was staged as `oem233.inf` on 2026-11-16.
Windows rejected enabling TESTSIGNING because Secure Boot is active. No root
device was created, no driver was loaded, and no reboot or firmware/security
setting change occurred.
