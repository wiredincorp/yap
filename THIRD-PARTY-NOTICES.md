# Third-party notices

## Separate virtual microphone kernel driver

`driver/kernel` derives from Microsoft's `audio/simpleaudiosample` at commit
`d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` of
[Windows-driver-samples](https://github.com/microsoft/Windows-driver-samples/tree/d49bb7d72f3651952b2b6e4ad28d14fe2247eb69/audio/simpleaudiosample).
It is distributed separately under the **Microsoft Public License (MS-PL)**.
The upstream [license text](driver/kernel/LICENSE-MS-PL.txt), copyright notices
and [modification summary](driver/kernel/UPSTREAM.md) are retained. This component
is not linked into the Rust engine or WinUI application. The independent shared
transport, clock, user-mode tests and tooling use MIT OR Apache-2.0.

yap uses the third-party components below. This list is maintained by hand
for now and will be generated and checked in CI from milestone M5 (see
"Licensing" in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)). Full license texts
must accompany any binary release.

## Rust engine (`micchain-engine.exe`)

Linked into the binary:

| Crate | License |
|---|---|
| bytes | MIT |
| vst3 0.3.0, com-scrape-types 0.1.1 (coupler-rs / Micah Johnston) | MIT OR Apache-2.0; [MIT text](LICENSES/vst3-rs-MIT.txt) |
| itoa | MIT OR Apache-2.0 |
| memchr | Unlicense OR MIT |
| mio | MIT |
| num-complex, num-integer, num-traits | MIT OR Apache-2.0 |
| pin-project-lite | Apache-2.0 OR MIT |
| primal-check | MIT OR Apache-2.0 |
| realfft | MIT |
| rtrb | MIT OR Apache-2.0 |
| rustfft | MIT OR Apache-2.0 |
| serde, serde_core | MIT OR Apache-2.0 |
| serde_json | MIT OR Apache-2.0 |
| socket2 | MIT OR Apache-2.0 |
| strength_reduce | MIT OR Apache-2.0 |
| tokio | MIT |
| transpose | MIT OR Apache-2.0 |
| windows, windows-core, windows-collections, windows-future, windows-link, windows-numerics, windows-result, windows-strings, windows-sys, windows-threading | MIT OR Apache-2.0 |
| zmij | MIT |

Copied into the source:

| Code | License |
|---|---|
| RNNoise analysis and model weights, from nnnoiseless 0.5.2 (a Rust port of Xiph's RNNoise), in `engine/micchain-core/src/denoise/rnnoise/` | BSD-3-Clause; [text](LICENSES/nnnoiseless-BSD-3-Clause.txt) |

Used only at build time (procedural macros and the build script, not shipped):
proc-macro2, quote, syn, serde_derive, tokio-macros, windows-implement,
windows-interface, cc, find-msvc-tools, shlex (MIT OR Apache-2.0, or MIT), and
unicode-ident ((MIT OR Apache-2.0) AND Unicode-3.0). `cc` compiles the engine's
own small C file (`src/host/guard.c`) with the MSVC compiler.

Regenerate the list with:

```
cargo tree -p micchain-engine -e normal --target x86_64-pc-windows-msvc --prefix none --format "{p} | {l}"
```

## Windows app (`MicChain.exe`)

| Component | License |
|---|---|
| Microsoft Windows App SDK (WinUI 3), including its runtime files in the app folder | Microsoft license terms shipped in the `Microsoft.WindowsAppSDK` NuGet package. Redistribution terms to be confirmed before the first binary release. |
| .NET runtime and libraries | MIT |

Test-only, not shipped: xunit (Apache-2.0), Microsoft.NET.Test.Sdk (MIT).

## VST3 discovery and synthetic processing probe

The factory inspector uses independently declared ABI layouts. The M4 synthetic
processing probe uses the `vst3` generated SDK bindings and `com-scrape-types`.
Both are permissively licensed by their authors; their published MIT notice is
retained above. The current Steinberg interface MIT notice is preserved in
[LICENSES/VST3-interfaces-MIT.txt](LICENSES/VST3-interfaces-MIT.txt), sourced from
the [official interface repository](https://github.com/steinbergmedia/vst3_pluginterfaces/blob/master/LICENSE.txt).
VST is a trademark of Steinberg Media Technologies GmbH.

The optional fixture check compiles the unmodified `vst3` 0.3.0 gain example
locally under the same MIT OR Apache-2.0 terms; its binary is not committed or
redistributed. The deliberate-crash test plugin (`engine/vst3-crash-fixture`) is
yap's own code on the same bindings; it is built only for tests and never shipped. User-installed plugin binaries and drivers are never bundled.

Optional developer artwork tooling uses Python and Pillow to regenerate the
committed icon assets; these tools are not required by the app at runtime.
