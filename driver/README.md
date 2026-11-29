# yap Virtual Mic driver

A separate **Windows 11 x64 PortCls/WaveRT kernel driver** now builds here. It
exposes descriptors for **yap Send** (stereo PCM16 render at 48 kHz) and **yap
Virtual Mic** (mono PCM16 capture at 48 kHz), joined by a bounded internal queue.
Normal build outputs are unsigned. A separate local test-signed copy can be
prepared and installed using the development workflow below. Build verification
alone does not establish that Windows loaded the driver or created its endpoints;
check the installation record and live device status.

## Build the kernel package

From the repository root:

```powershell
./driver/check-environment.ps1 -AsJson -RequireKernelTools
./driver/build-driver.ps1 -Configuration Release -Analyze
./driver/build-driver.ps1 -Configuration Debug -Analyze
```

Requires Visual Studio 2022 C++ Build Tools, the driver build integration, x64
Spectre runtime libraries, and matching SDK/WDK build 26100. WDK 26100.6584 and
its build prerequisites were installed on the development machine on 2026-11-16.
See Microsoft's [supported WDK toolchains](https://learn.microsoft.com/en-us/windows-hardware/drivers/other-wdk-downloads).

Outputs: `bench/tmp/driver-kernel/<Configuration>/package/`, containing
`YapVirtualMic.sys`, `YapVirtualMic.inf`, an unsigned `YapVirtualMic.cat`, and the
kernel license. Compiler/PDB output, static analysis, INF and catalog logs, and
`build-result.json` sit alongside the package. `-Analyze` fails on reported WDK
analysis findings. Builds do not generate certificates, change trust/boot
settings, install a driver, change audio defaults, stop the app or reboot.

## What is implemented

- An adapter-owned nonpaged queue, capped at 960 mono frames (20 ms capacity).
  Stereo PCM16 input is averaged with a widened signed sum. Overflow discards
  the oldest samples; a missing source yields zeroes.
- Actual render and capture WaveRT buffer transfers, QPC-derived positions and
  completed-frame notifications, including fractional-millisecond periods.
- Source regions are cleared after consumption. STOP/PAUSE flush the queue;
  power transitions and long scheduling gaps invalidate stale buffers.
- Synchronous EX_TIMER teardown before freeing callback-visible data, bounded
  buffers and event registrations, and serialized position/bridge/list access.
- Own hardware ID `ROOT\YapVirtualMic`, service and package version `0.1.0.0`;
  separate MS-PL kernel component with pinned Microsoft sample provenance.

## Test-sign and install locally

```powershell
# Regular PowerShell: creates/reuses a non-exportable local signing key.
./driver/sign-test-driver.ps1
# Elevated PowerShell: trusts the public cert and stages the exact signed files.
./driver/install-test-driver.ps1 -EnableTestSigning
```

The signed copy and public certificate are in `bench/tmp/driver-kernel/TestSigned`.
The validated unsigned build is preserved. The signing key stays in
`CurrentUser/My`; no private key or PFX is exported. The installer imports only
the recorded public certificate into `LocalMachine/Root` and
`LocalMachine/TrustedPublisher`, verifies the binary/catalog signatures and
catalog membership, then stages the package with PnPUtil.

The installer creates or updates `ROOT\YapVirtualMic` only when the **active**
Windows code-integrity policy has test signing enabled. A pending BCD setting
alone is insufficient. `-EnableTestSigning` requests the supported BCD option;
Windows can reject it under Secure Boot, and a successful change requires a
restart. The script never disables Secure Boot or memory integrity, uses
`nointegritychecks`, changes audio defaults, or initiates a restart. See
[Microsoft's test-signing requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/the-testsigning-boot-configuration-option).

Read `installation-result.json` and the step logs in that folder: **staged**
means copied to the Driver Store, not loaded. After boot policy is active, run
the installer again to create the device and check its service/PnP status.
Live WASAPI and recording tests are still required even after status `loaded`.

On this development PC on 2026-11-16, the local test certificate was trusted,
all three signature/catalog checks passed, and PnPUtil staged the package as
`oem233.inf`. Windows rejected `TESTSIGNING ON` with "The value is protected by
Secure Boot policy and cannot be modified or deleted." No root device was
created and no restart occurred.

For removal, run `./driver/remove-test-driver.ps1` elevated. It targets only
devices with yap's hardware ID, packages whose original INF is `YapVirtualMic.inf`,
and the exact recorded test-certificate thumbprint. It retains the signing key
and does not change test mode or reboot. Removal is a separate action; it is
not run automatically after installation.

The playback endpoint remains visible. Once a correctly signed package is loaded
on a test target, the intended route is physical input -> yap processing ->
**yap Send**, then **yap Virtual Mic** in recording apps. The current engine can
select an ordinary render endpoint without a new kernel feed API. Negotiation,
routing, multiple capture clients and cross-session behavior need runtime tests.

## Run the shared transport tests

```powershell
./driver/test-prototype.ps1 -Configuration Release
./driver/test-prototype.ps1 -Configuration Debug
```

These CMake/MSVC user-mode tests need only the SDK. They compile the **same**
[queue](shared/bridge_core.h) and [clock arithmetic](shared/device_clock.h) used by
the kernel adapter. Seven cases cover PCM conversion, silence, bounds, restart
flushing, 50,000 random packet schedules, 100,000 fractional clock wakes, an
eight-hour simulated scheduling gap and recovery. The driver adds synchronization;
these tests do not execute kernel callbacks or prove concurrency/IRQL safety.

## Validation and next bring-up

The validation run covered Debug/Release builds, WDK analysis, INF checks,
catalog generation and shared transport tests.
No latency, CPU, audible quality or glitch-free claim is made.

Next: provision a disposable Windows test target and a test-signing/recovery plan,
then verify enumeration, actual WASAPI transfer, process exit, simultaneous
Discord/OBS capture, sleep/resume and Driver Verifier/HVCI/HLK behavior. Production
signing and installer/update/removal work remain open. Catalog generation alone
is not a Microsoft signature or permission to load on a retail machine. See the
[design and signing plan](DESIGN.md).

## Licensing

The Microsoft sample-derived [kernel source](kernel/UPSTREAM.md) is MS-PL, with
its license retained and copied into each package. Original shared transport,
clock, user-mode tests and tooling are MIT OR Apache-2.0. Kernel code is neither
compiled into nor linked with the Rust engine or WinUI app.
