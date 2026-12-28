# Contributing to yap

Build on Windows 11 x64 with Rust/MSVC and Visual Studio C++ Build Tools. Run
`./build.ps1 -Check` before opening a pull request ([AGENTS.md](AGENTS.md) has the
whole loop). The app is in
`ui-gpui/`; `app/` holds the earlier WinUI app, which is no longer built.

Preserve existing settings and versioned preset compatibility. Wire UI controls
to real behavior, and identify unfinished hosting/driver capabilities honestly.
For UI changes, exercise narrow, short and wide viewports, larger interface
scales, keyboard focus, and native editor lifecycle. Record physical DPI and
equipment limitations rather than inferring them from screenshots.

Audio callbacks must not allocate, lock, log or block in steady-state processing.
Prepare changes on the control side and pass bounded state to the audio thread.
Keep plugin loading/scanning away from the live engine until the appropriate
hosting lifecycle is implemented and tested.

Use permissively licensed dependencies and update THIRD-PARTY-NOTICES.md.
Do not copy GPL/AGPL/LGPL host or DSP implementations into this codebase.
Do not redistribute user plugins, vendor drivers or activation material.
Kernel-driver work belongs in driver/ and requires the roadmap's design/signing
review. Include commands and raw evidence for audio/benchmark claims.

The supplied assets/yap.svg is an immutable source asset. Its SHA-256 is
3af81250d0f99fba2fd55bdd4d1af9413c9931078c1dda973225df11bb1b9f80.
Derived app assets can be regenerated with `python tools/derive-brand.py`.
