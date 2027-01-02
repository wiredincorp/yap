# Distribution: CI and installer (M5)

The CI workflow passes local linting and the unsigned per-user installer
compiles with the pinned Inno Setup 7.1.1 toolchain. The local smoke test
installed into a temporary directory, ran the installed app's plugin Retry
check, then uninstalled and verified that the per-user registration was gone.
Signing, publisher identity, runtime redistribution and release terms are
**open decisions** for the project owner; nothing here decides them.

## CI

[`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs on
`windows-latest` for every pull request, push to `main` and manual dispatch. A
branch without a pull request is not built until you start the workflow for it.
Two jobs run side by side. Both are left out when only the site or the docs
changed, and the website has a small job of its own.

`main` requires one check, **Build, test and package (Release)**. It passes when
every job did, or was rightly left out. Keep its name, or no pull request can merge.

**Checks:** `./build.ps1 -Check -Deny`, the same script as a local build:
`cargo fmt --check`, `cargo clippy -D warnings`, `cargo test` and `cargo deny
check` against [`deny.toml`](../deny.toml). They use the `release-test` profile:
`release` without link-time optimisation, which would take longer than
everything else together.

**Package:**

1. `./build.ps1 -Configuration Release -SkipTests`.
2. Installs a pinned Inno Setup 7.1.1 (SHA-256 checked) and runs
   `./installer/build-installer.ps1 -SkipBuild`.
3. Runs [`installer/test-update.ps1`](../installer/test-update.ps1): installs the
   published 1.5.0-a, updates it with the new installer the way yap does, and
   checks that the old app's files are gone, settings are kept and the new app
   and engine start.
4. Uploads `yap-setup-<version>-x64-unsigned.exe` as a 14-day workflow artifact.
   It is not attached to a release.

CI skips these because hosted runners can't run them:

| Check | Why not in CI |
|---|---|
| Audio hardware, cable routing, soak (`bench/`, `tools/verify-cable-setup.ps1`) | No audio endpoints or cable on hosted runners. The engine and client tests already pass with no devices. |
| Real VST3 plugins (`YAP_VST3_FIXTURE`, `YAP_VST3_EDITOR`) | Third-party plugins aren't installed on runners. Unset, those tests print "skipping" and pass. |
| Kernel driver (`driver/`) | Needs the WDK and test signing. |

Locally, `./build.ps1 -Configuration Release -Deny` covers both. It needs
`cargo install cargo-deny --locked`. Without `-Deny`, `build.ps1` behaves as
before.

## Installer

[`installer/yap.iss`](../installer/yap.iss) is compiled by
[`installer/build-installer.ps1`](../installer/build-installer.ps1):

```powershell
./installer/build-installer.ps1              # Release build + tests, stage, compile
./installer/build-installer.ps1 -SkipBuild   # reuse an existing Release build
./installer/build-installer.ps1 -StageOnly   # stage dist\stage only; no Inno Setup needed
```

The script copies `yap.exe`, `yap-engine.exe` and `yap-mcp.exe` from `target\release` into
`dist\stage`, then calls `ISCC.exe` and writes
`dist\yap-setup-<version>-x64-unsigned.exe`. The version comes from `Cargo.toml`
and may carry a pre-release suffix (`1.6.0-a`). Windows file versions are numeric
only, so the script also passes the part before the suffix (`1.6.0`) as
`AppNumericVersion` for `VersionInfoVersion`.

What the installer does:

- Installs per user to `%LOCALAPPDATA%\Programs\yap` (`PrivilegesRequired=lowest`).
  It needs no admin rights or UAC prompt and writes uninstall data to HKCU.
- Adds a Start menu shortcut, an optional desktop shortcut, an uninstaller and
  the license texts and third-party notices.
- Offers `yap-mcp.exe`, which lets AI apps work with yap ([MCP.md](MCP.md)). It is
  unticked at first. yap's own dialog adds it later: it runs the setup of the same or a
  newer version silently with `/MERGETASKS=mcp`. Silent updates keep the choice, and
  unticking it in a later setup removes the file.
- Closes a running app/engine through Restart Manager before replacing files.
- Removes the files of the WinUI app when it updates 1.5.0-a or earlier. They are
  listed by name in [`winui-files.iss`](../installer/winui-files.iss), so nothing
  else in the folder is touched.
- Warns, without blocking, when the x64 Visual C++ Redistributable is missing. It
  doesn't bundle it.
- On uninstall, leaves settings (`%APPDATA%\MicChain`) and logs
  (`%LOCALAPPDATA%\MicChain`) in place.

What it does **not** do:

- Install the yap Virtual Mic kernel driver (M6) or anything from `driver/`.
- Bundle or install a vendor virtual cable.
- Sign anything. The installer, uninstaller and binaries are unsigned, so
  SmartScreen will warn. `yap.iss` marks where signing goes with
  `SIGNING PLACEHOLDER` (`SignTool=`, `SignedUninstaller=`, per-file `sign` flags).

### Updates

An installed yap updates itself ([`update.rs`](../ui-gpui/src/update.rs)):

1. Ten seconds after it starts, and then every 6 hours, it reads
   `https://api.github.com/repos/wiredincorp/yap/releases`, without signing in.
   Its User-Agent is `yap-updater/<version>` and it sends nothing else.
2. It picks the highest version that is newer than the running one. It skips
   drafts, and skips pre-releases unless the update channel is **Pre-release**
   (Settings › About › Channel). Until the user picks a channel, a pre-release
   build follows pre-releases and a stable build stays on stable. It never
   offers an older version: a pre-release build switched to **Stable** waits for
   a newer stable release. Switching channel drops an update already
   downloaded from the other channel and checks again. The release needs an asset named
   `yap-setup-<version>-x64[-unsigned].exe`, served from this repository's
   `releases/download/` URL, with a `sha256:` digest. GitHub adds that digest to
   every asset it hosts.
3. It downloads to `%LOCALAPPDATA%\MicChain\updates\<asset>.partial`, keeps the
   file only if its SHA-256 matches, and deletes older installers.
4. The update button, in place of the logo at the top left, closes yap. Once the app has exited
   it runs `<installer> /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCANCEL
   /CLOSEAPPLICATIONS /FORCECLOSEAPPLICATIONS /RELAUNCH=1`. `yap.iss` starts yap
   again only when `/RELAUNCH=1` is present. Nothing installs until the button is
   clicked. (Up to 1.5.0-a, quitting yap also installed a downloaded update.)

Only a copy with `unins000.exe` beside `yap.exe` updates itself. A build run
from its output folder shows "Updates apply to installed copies" in About.

To ship an update, publish a GitHub release with the installer from
`build-installer.ps1` attached. The tag is the version, such as
`v1.1.0-a`. Mark it as a pre-release when the version carries a suffix.
The stable channel skips both releases marked as pre-releases and versions with a suffix.

The digest check protects against a damaged or swapped download, but not
against someone who can publish releases to the repository. Signing the
installer (see the open decisions) closes that gap. The updater could then
also check the Authenticode signature before it runs the file.

### Why Inno Setup

| Option | Outcome |
|---|---|
| **Inno Setup 7** (chosen) | Per-user installs are first-class (`PrivilegesRequired=lowest`), it signs nothing unless `SignTool` is set, and one script plus `ISCC.exe` is the whole build. Its [license](https://jrsoftware.org/files/is/license.txt) permits use "for any purpose, including commercial applications". The [project page](https://jrsoftware.org/isinfo.php) *requests* that commercial users buy a license. That is not a license condition, but it belongs with the open distribution-terms decision. |
| WiX v5/v6/v7 (MSI) | Builds with `dotnet build`. But [WiX v6+ releases fall under the Open Source Maintenance Fee](https://docs.firegiant.com/wix/osmf/) for revenue-generating use, and v5 consumer security fixes ended 2026-02-05. Per-user MSI scope is also more fiddly. |
| MSIX | An unsigned MSIX doesn't install without developer mode or extra steps, and packaging would change how the deliberately unpackaged app runs. |

### Building locally

Installing Inno Setup for the current user needs no admin rights:

```powershell
winget install --id JRSoftware.InnoSetup.7 -e -s winget -i   # if asked, choose "Install for me only"
./installer/build-installer.ps1 -SkipBuild
```

If `ISCC.exe` is somewhere else, pass `-IsccPath <path>`. Without Inno Setup,
`-StageOnly` still checks the staging step.

## Decided

- Publisher: **wired-in** (`AppPublisher`, `AppPublisherURL=https://wiredin.dev`).
- The first public build was **1.0.0-alpha.1**, an unsigned pre-release on
  GitHub Releases.
- From 1.1.0-a, an alpha is `major.minor.0-a` and each release raises the
  minor number (1.1.0-a, 1.2.0-a, ...). SemVer needs the hyphen: `1.1.0a`
  doesn't parse in Cargo or the updater. 1.1.0-a ranks above
  1.0.0-alpha.4, so alpha copies update to it. A return to `0.x` would strand
  every installed copy, because the updater only moves to a higher version.

- **1.9.1** is the first stable release. Its version has no suffix and its GitHub release is not
  marked as a pre-release, so both update channels offer it. Alphas after it need a higher
  version, such as 1.10.0-a.
- **A pre-release comes before its stable version, never behind it.** After 1.10.0 the next one is
  1.11.0-a, not 1.10.0-a: updates only go up, so nobody would get it. CI refuses such a version
  ([test-version.ps1](../installer/test-version.ps1)). Everyone behind a stable release gets it, on
  either channel. A copy with a pre-release that is ahead waits for a stable version above it.
- **1.10.0** is shown as **1.10a**: in yap, the changelog, the installer and the release's title. It
  is a stable release, so the tag, the file name and Cargo keep 1.10.0; the updater would take a
  suffix for a pre-release. `SHOWN_VERSION` in `ui-gpui/src/update.rs` holds the shown name.

## Website and user guide

The website offers the highest stable GitHub release with an x64 installer. It
offers a pre-release only when there is no stable one. After publishing, confirm that the installer is attached
and update `VERSION` in [content.ts](../site/src/lib/content.ts). This is the
fallback while GitHub responds or if the release lookup fails.

Edit [guide.md](../site/docs/guide.md) to update the [user guide](https://yap.rip/docs/).
Each second-level heading creates a section link. From `site/`, run
`bun run dev` to preview `/` and `/docs/` on port 5180. Run `bun run build` to
type-check and generate both pages in `site/dist/`.

## Open decisions (owner)

- Code-signing certificate (OV/EV or Azure Trusted Signing), key custody and
  timestamp server. Then fill in the `SIGNING PLACEHOLDER` lines.
- Whether to bundle or chain-install the VC++ Redistributable, or link it
  statically.
- Release channel (GitHub Releases, winget, website) and distribution terms,
  including the Inno Setup commercial-license request above.
- Driver distribution (M6) stays separate from this installer.
