# Working on yap

For people and coding agents alike. [CONTRIBUTING.md](CONTRIBUTING.md) has the
rules on licences and evidence, [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) the
design.

## The loop

| When | Run |
|---|---|
| Trying a change | `./build.ps1 -Fast -Run` |
| Before every commit | `./build.ps1 -Check` |
| Before a pull request | `./build.ps1 -Fast`, then `./tools/proof.ps1`; for audio also `./bench/soak.ps1` on a Release build |
| What ships | `./build.ps1 -Configuration Release -Deny` |

Use `build.ps1`, not plain `cargo`: it shares compiled dependencies between
worktrees and clears what cargo would mix up. **Never point several worktrees at
one `CARGO_TARGET_DIR` yourself.** Cargo then runs one worktree's code in
another and calls it up to date.

Stop yap with `./tools/stop-yap.ps1`. An engine that is killed while it plays can
leave an audio driver stuck.

## A mistake made twice becomes a check

Put it in the first of these that can hold it, and only then in this file:

1. A type or an API that does not allow it.
2. A lint in `Cargo.toml` or a rule in `deny.toml`.
3. A test. Its message says what to do.
4. A step in `build.ps1`, so that CI runs it too.

A test that reads a file in `docs/` or `site/` needs that file named in the job
`changes` of `ci.yml`, or changing it alone runs no tests.

| Rule | Held by |
|---|---|
| The app links none of the engine; they talk over the pipe | `deny.toml`, `[bans]` |
| The app's chain types and presets fit the engine | `engine/micchain-core/tests/app_types.rs` |
| Audio processing does not allocate | `engine/micchain-core/tests/realtime_chain.rs` |
| A crashing plugin is set aside, not loaded again | `engine/micchain-engine/tests/plugin_quarantine.rs` |
| Licences and sources of dependencies | `deny.toml` |
| No version behind the stable release | `installer/test-version.ps1` |

## Where things are

- `ui-gpui/`: the app, `yap.exe`. No audio.
- `engine/micchain-core/`: audio and effects. `engine/micchain-engine/`: the
  process around it, `yap-engine.exe`, with plugins and the control pipe.
- `engine/eq-design/`: the equalizer's filters, shared by both.
- `engine/voice/`: what Tune my voice hears and suggests. `engine/mcp/`:
  `yap-mcp.exe`, which lets AI apps help. `community/`: shared presets.
- `app/`: the WinUI app from before 1.6. Not built; do not change it. The
  `tools/verify-*.ps1` scripts that import `YapUiTest.psm1` drive that app and
  do not work with today's.

`CHANGELOG.md` is part of the app. Add to `Unreleased` in words a user would use.
