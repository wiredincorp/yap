; Per-user, unsigned installer for the yap app and engine (Inno Setup 6.3+ or 7).
;
; Build it with installer/build-installer.ps1, which stages the files and passes
; the defines below. See docs/DISTRIBUTION.md.
;
; Scope, on purpose:
;   * Installs yap.exe, yap-engine.exe and the Windows App SDK files
;     into %LOCALAPPDATA%\Programs\yap. No admin rights, no UAC prompt.
;   * Does NOT install the yap Virtual Mic kernel driver (driver/), does NOT
;     bundle or install a vendor virtual cable, and does NOT bundle the .NET or
;     Visual C++ runtimes. It only warns when those runtimes are missing.
;   * Is NOT signed. Signing is an open decision; see the SIGNING placeholders.

#ifndef AppVersion
  #error AppVersion is not defined. Run installer/build-installer.ps1.
#endif
; VersionInfoVersion takes only numbers, so for a pre-release such as
; 1.0.0-alpha.1 build-installer.ps1 passes AppNumericVersion=1.0.0.
#ifndef AppNumericVersion
  #define AppNumericVersion AppVersion
#endif
#ifndef StageDir
  #error StageDir is not defined. Run installer/build-installer.ps1.
#endif
#ifndef RepoRoot
  #define RepoRoot ".."
#endif
#ifndef OutputDir
  #define OutputDir RepoRoot + "\dist"
#endif

#define AppName "yap"
#define AppExeName "yap.exe"

[Setup]
; Keep this AppId fixed for the life of the product: upgrades and uninstall find
; the existing install by it.
AppId={{CB119DE7-2424-4FF2-9D82-FCA4DE34FADE}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=wired-in
AppPublisherURL=https://wiredin.dev
VersionInfoVersion={#AppNumericVersion}
VersionInfoTextVersion={#AppVersion}
VersionInfoCompany=wired-in
VersionInfoProductName={#AppName}

; Per-user install. With "lowest", {autopf} is %LOCALAPPDATA%\Programs and
; uninstall information goes to HKCU.
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
UsePreviousAppDir=yes

; The engine is built for x86_64-pc-windows-msvc and the app targets Windows 11.
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000

; Close a running app and engine (Restart Manager) before replacing files.
CloseApplications=yes
RestartApplications=no

SetupIconFile={#RepoRoot}\assets\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=yap-setup-{#AppVersion}-x64-unsigned

; ---------------------------------------------------------------------------
; SIGNING PLACEHOLDER. Nothing below is active. Signing the installer, the
; uninstaller and the binaries is an open decision (certificate type, who holds
; the key, timestamp server). Once decided, define a sign tool in the compiler
; (ISCC /S"yapsign=signtool.exe sign /fd SHA256 /tr <timestamp-url> /td SHA256 ... $f")
; and uncomment:
;
; SignTool=yapsign
; SignedUninstaller=yes
; ---------------------------------------------------------------------------

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; Staged by build-installer.ps1 from the Release build output of MicChain.App,
; which already contains yap-engine.exe from the Release cargo build.
; SIGNING PLACEHOLDER: add the "sign" flag to binaries once signing is decided.
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#RepoRoot}\LICENSE-MIT"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#RepoRoot}\LICENSE-APACHE"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#RepoRoot}\THIRD-PARTY-NOTICES.md"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#RepoRoot}\LICENSES\*"; DestDir: "{app}\licenses\LICENSES"; Flags: ignoreversion recursesubdirs createallsubdirs skipifsourcedoesntexist

[InstallDelete]
; Before 1.0 the executables were MicChain.exe and micchain-engine.exe. Remove
; them on upgrade so the old app cannot be started from the install folder.
Type: files; Name: "{app}\MicChain.exe"
Type: files; Name: "{app}\MicChain.dll"
Type: files; Name: "{app}\MicChain.pri"
Type: files; Name: "{app}\MicChain.deps.json"
Type: files; Name: "{app}\MicChain.runtimeconfig.json"
Type: files; Name: "{app}\micchain-engine.exe"

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
; yap's own updater runs this installer silently with /RELAUNCH=1 when the user
; chooses "Restart to update"; without it (an update on quit) yap stays closed.
Filename: "{app}\{#AppExeName}"; Flags: nowait; Check: RelaunchRequested

; Settings (%APPDATA%\MicChain) and logs (%LOCALAPPDATA%\MicChain) are user
; data and are left in place on uninstall.

[Code]
// The app is framework-dependent and the engine links the MSVC runtime
// dynamically. Bundling either runtime is a distribution decision, so setup
// only checks for them and tells the user what is missing.

// Looks for the runtime's files, where yap.exe itself looks. The registry is
// no guide: .NET records its versions in the 32-bit view, and can keep entries
// for versions that are no longer installed. The app needs only the base
// runtime (see yap.runtimeconfig.json), which the Desktop Runtime includes.
function HasDotNetRuntime10(): Boolean;
var
  Found: TFindRec;
begin
  Result := FindFirst(ExpandConstant('{commonpf64}\dotnet\shared\Microsoft.NETCore.App\10.*'), Found);
  if Result then
    FindClose(Found);
end;

function HasVCRuntime(): Boolean;
var
  Installed: Cardinal;
begin
  Result := RegQueryDWordValue(HKLM64, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Installed', Installed)
    and (Installed = 1);
end;

function InitializeSetup(): Boolean;
var
  Missing: String;
begin
  Result := True;
  Missing := '';
  if not HasDotNetRuntime10() then
    Missing := Missing + #13#10 + '  - .NET 10 Desktop Runtime (x64)';
  if not HasVCRuntime() then
    Missing := Missing + #13#10 + '  - Microsoft Visual C++ Redistributable (x64)';
  if Missing <> '' then
    Result := SuppressibleMsgBox(
      '{#AppName} needs these runtimes, which this setup does not install:' + Missing + #13#10#13#10 +
      'Install them from Microsoft before starting {#AppName}. Continue with setup anyway?',
      mbConfirmation, MB_YESNO, IDYES) = IDYES;
end;

// Set by yap's updater (AppUpdate.cs) for "Restart to update".
function RelaunchRequested(): Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;
