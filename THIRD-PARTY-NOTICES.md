# Third-party notices

## Separate virtual microphone kernel driver

`driver/kernel` derives from Microsoft's `audio/simpleaudiosample` at commit
`d49bb7d72f3651952b2b6e4ad28d14fe2247eb69` of
[Windows-driver-samples](https://github.com/microsoft/Windows-driver-samples/tree/d49bb7d72f3651952b2b6e4ad28d14fe2247eb69/audio/simpleaudiosample).
It is distributed separately under the **Microsoft Public License (MS-PL)**.
The upstream [license text](driver/kernel/LICENSE-MS-PL.txt), copyright notices
and [modification summary](driver/kernel/UPSTREAM.md) are retained. This component
is not linked into the Rust engine or app. The independent shared
transport, clock, user-mode tests and tooling use MIT OR Apache-2.0.

yap uses the third-party components below. This list is maintained by hand
for now and will be generated and checked in CI from milestone M5 (see
"Licensing" in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)). Full license texts
must accompany any binary release.

## Rust engine (`micchain-engine.exe`)

Linked into the binary:

| Crate | License |
|---|---|
| anyhow, cfg-if, crossbeam-deque, crossbeam-epoch, crossbeam-utils, downcast-rs, dyn-clone, dyn-hash, either, erased-serde, getrandom, half, hashbrown, inventory, itertools, lazy_static, lock_api, log, memmap2, ndarray, num-bigint, num-rational, parking_lot, parking_lot_core, rand, rand_core, rand_distr, rapidhash, rayon, rayon-core, scopeguard, smallvec, tar, typeid, chacha20, const-random, cpufeatures, dlv-list, bit-set, bit-vec | MIT OR Apache-2.0 |
| anymap3 | BlueOak-1.0.0 OR MIT OR Apache-2.0 |
| byteorder, same-file, walkdir, winapi-util | Unlicense OR MIT |
| bytes | MIT |
| crunchy, libm, metrics, nom, nom-language, ordered-multimap, rust-ini, simd-adler32 | MIT |
| deep-filter-rt 0.2.0 (DeepFilterNet's `deep_filter` inference by Hendrik Schröter, maintained by Thomas Heck), with the DeepFilterNet3 model embedded | MIT OR Apache-2.0; [MIT text](LICENSES/DeepFilterNet-MIT.txt) |
| filetime, float-ord, maplit, matrixmultiply, rawpointer, string-interner | MIT OR Apache-2.0 |
| foldhash | Zlib |
| prost | Apache-2.0 |
| tract-core, tract-data, tract-extra, tract-hir, tract-linalg, tract-nnef, tract-onnx, tract-onnx-opl, tract-pulse, tract-pulse-opl, tract-transformers (Sonos) | MIT OR Apache-2.0 |
| zerocopy | BSD-2-Clause OR Apache-2.0 OR MIT |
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

The DeepFilterNet3 model (`config.ini`, `enc.onnx`, `erb_dec.onnx`,
`df_dec.onnx`, about 8.6 MB) is compiled into the engine from the
`deep-filter-rt` crate. It is upstream's `models/DeepFilterNet3_onnx.tar.gz`
from [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) at commit
`d375b2d`, unpacked and otherwise unchanged; upstream licenses the weights
like its code, MIT OR Apache-2.0.

Used only at build time (procedural macros and build scripts, not shipped):
proc-macro2, quote, syn, serde_derive, tokio-macros, windows-implement,
windows-interface, cc, find-msvc-tools, shlex, const-random-macro, derive-new,
pastey, prost-derive, rustversion, zerocopy-derive (MIT OR Apache-2.0, or MIT),
autocfg (Apache-2.0 OR MIT), minijinja (Apache-2.0, in tract-linalg's build
script), tiny-keccak (CC0-1.0, inside const-random-macro), and
unicode-ident ((MIT OR Apache-2.0) AND Unicode-3.0). `cc` compiles the engine's
own small C file (`src/host/guard.c`) with the MSVC compiler.

Regenerate the list with:

```
cargo tree -p micchain-engine -e normal --target x86_64-pc-windows-msvc --prefix none --format "{p} | {l}"
```

## Optional MCP server (`yap-mcp.exe`)

Not part of a release yet. It links the engine's crates above and these:

| Crate | License |
|---|---|
| [rmcp, rmcp-macros](https://github.com/modelcontextprotocol/rust-sdk) 3.17.0 (Model Context Protocol) | Apache-2.0 |
| async-trait, atomic-waker, base64, bitflags, block-buffer, cmov, const-oid, crc32fast, crypto-common, ctutils, digest, displaydoc, equivalent, fdeflate, flate2, form_urlencoded, futures and its parts, hashbrown, hmac, http, httparse, httpdate, hybrid-array, ident_case, idna, idna_adapter, indexmap, mime, native-tls, percent-encoding, png, ref-cast, ref-cast-impl, serde_derive_internals, serde_path_to_error, serde_urlencoded, sha2, sse-stream, stable_deref_trait, thiserror, thiserror-impl, typenum, url, utf8_iter, utf_types, uuid | MIT OR Apache-2.0 |
| axum, axum-core, darling, darling_core, darling_macro, http-body, http-body-util, hyper, hyper-util, schannel, schemars, schemars_derive, slab, strsim, synstructure, tokio-native-tls, tokio-stream, tokio-util, tower, tower-layer, tower-service, tracing, tracing-attributes, tracing-core, try-lock, want | MIT |
| icu_collections, icu_locale_core, icu_normalizer, icu_normalizer_data, icu_properties, icu_properties_data, icu_provider, litemap, potential_utf, tinystr, writeable, yoke, yoke-derive, zerofrom, zerofrom-derive, zerotrie, zerovec, zerovec-derive | Unicode-3.0 |
| sync_wrapper, unicode-general-category | Apache-2.0 |
| matchit | MIT AND BSD-3-Clause |
| ryu | Apache-2.0 OR BSL-1.0 |
| unicode-normalization | (MIT OR Apache-2.0) AND Unicode-3.0 |
| jiff, jiff-core | Unlicense OR MIT |
| miniz_oxide, tinyvec | MIT OR Zlib OR Apache-2.0 |
| adler2 | 0BSD OR MIT OR Apache-2.0 |

## Windows app (`yap.exe`)

The app is Rust, built with [GPUI](https://www.gpui.rs) (Zed Industries,
Apache-2.0). It links the crates below. Their license texts are in
[LICENSES/app-crates.txt](LICENSES/app-crates.txt). After changing a dependency,
run `python tools/app-licenses.py`, which rewrites both.

<!-- app crates -->
| Crates | License |
|---|---|
| accesskit, accesskit_consumer, accesskit_windows, anyhow, arrayvec, async-channel, async-task, backtrace, base64, bit_field, bitflags, block-buffer, cfg-if, concurrent-queue, const-oid, cpufeatures, crc32fast, crossbeam-deque, crossbeam-epoch, crossbeam-utils, crypto-common, data-url, digest, displaydoc, dyn-clone, either, enumn, equivalent, etagere, euclid, event-listener, event-listener-strategy, fdeflate, flate2, flume, font-types, form_urlencoded, futures, futures-channel, futures-core, futures-executor, futures-io, futures-macro, futures-sink, futures-task, futures-util, getrandom, gif, half, hash32, hashbrown, heapless, heck, http, hybrid-array, idna, idna_adapter, image, image-webp, indexmap, inventory, itertools, itoa, kurbo, lock_api, log, lyon_geom, lyon_path, memmap2, multiversion, multiversion-macros, num-traits, num_cpus, once_cell, parking, parking_lot, parking_lot_core, percent-encoding, pin-project, pin-project-internal, pin-project-lite, png, pollster, polycool, ppv-lite86, proc-macro2, profiling, profiling-procmacros, qoi, quick-error, quote, rand, rand_chacha, rand_core, rayon, rayon-core, read-fonts, ref-cast, ref-cast-impl, regex, regex-automata, regex-syntax, resvg, roxmltree, rustc-demangle, rustc-hash, scopeguard, serde, serde_core, serde_derive, serde_derive_internals, serde_json, serde_urlencoded, sha2, simplecss, siphasher, skrifa, smallvec, smol_str, stable_deref_trait, static_assertions, svg_fmt, svgtypes, syn, target-features, thiserror, thiserror-impl, ttf-parser, typenum, unicode-bidi, unicode-script, unicode-segmentation, unicode-vo, url, usvg, utf8_iter, utf_types, uuid, waker-fn, web-time, weezl, windows, windows-collections, windows-core, windows-future, windows-implement, windows-interface, windows-link, windows-numerics, windows-registry, windows-result, windows-strings, windows-threading | Apache-2.0 OR MIT |
| bytes, color_quant, convert_case, derive_more, derive_more-impl, fax, float-cmp, fontdb, harfrust, http-body, imagesize, libm, pico-args, rgb, schemars, schemars_derive, seahash, simd-adler32, slab, spin, strict-num, strum, strum_macros, synstructure, taffy, tiff, which, xmlwriter, zmij | MIT |
| icu_collections, icu_locale_core, icu_locale_fallback, icu_locale_fallback_data, icu_normalizer, icu_normalizer_data, icu_properties, icu_properties_data, icu_provider, icu_segmenter, icu_segmenter_data, litemap, potential_utf, tinystr, writeable, yoke, yoke-derive, zerofrom, zerofrom-derive, zerotrie, zerovec, zerovec-derive | Unicode-3.0 |
| gpui, gpui-macros, gpui_derive_refineable, gpui_http_client, gpui_platform, gpui_platform_windows, gpui_refineable, gpui_renderer_d3d11, gpui_scheduler, gpui_shared_string, gpui_sum_tree, gpui_util | Apache-2.0 |
| bytemuck, bytemuck_derive, miniz_oxide, raw-window-handle, tinyvec, zune-core, zune-inflate, zune-jpeg | Apache-2.0 OR MIT OR Zlib |
| aho-corasick, byteorder, byteorder-lite, jiff, jiff-core, jiff-tzdb, jiff-tzdb-platform, memchr | MIT OR Unlicense |
| exr, lebe, sha1_smol, tiny-skia, tiny-skia-path | BSD-3-Clause |
| foldhash, slotmap | Zlib |
| moxcms, pxfm | Apache-2.0 OR BSD-3-Clause |
| zerocopy, zerocopy-derive | Apache-2.0 OR BSD-2-Clause OR MIT |
| adler2 | 0BSD OR Apache-2.0 OR MIT |
| arrayref | BSD-2-Clause |
| dunce | Apache-2.0 OR CC0-1.0 OR MIT-0 |
| ryu | Apache-2.0 OR BSL-1.0 |
| unicode-ident | (MIT OR Apache-2.0) AND Unicode-3.0 |
<!-- /app crates -->

The WinUI app in `app/` is no longer built or shipped.

## Service icons

The icons in `assets/services` show which app a button is for. The drawings come
from [LobeHub Icons](https://github.com/lobehub/lobe-icons) (MIT) and, for VS Code,
[Simple Icons](https://github.com/simple-icons/simple-icons) 11 (CC0-1.0). The names
and logos are trademarks of their owners, who have no part in yap.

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
