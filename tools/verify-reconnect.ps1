param(
    [Parameter(Mandatory)][string]$AppPath,
    [string]$OutDir = 'bench/tmp/reconnect'
)
# Checks that a saved input is found again by name when Windows has given it a
# new endpoint ID, keeping its channel, and that an input which is really gone
# is waited for, with a notice in the mixer, and not replaced by another. Uses the
# default input of this machine, so it needs one capture device; the route is
# muted, as in every UI test session.
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'YapUiTest.psm1') -Force
New-Item -ItemType Directory -Force $OutDir | Out-Null
$engine = Join-Path (Split-Path $AppPath) 'yap-engine.exe'
$default = ((& $engine --list-devices 2>$null) -join "`n" | ConvertFrom-Json) | Where-Object { $_.flow -eq 'capture' -and $_.isDefault } | Select-Object -First 1
if (-not $default) { throw 'This check needs a default input device' }
# An ID Windows never hands out, standing in for the endpoint that went away.
$stale = '{0.0.1.00000000}.{00000000-0000-4000-8000-00000000ab1e}'
$cases = @(@{Label='exact name'; Name=$default.name; Found=$true})
if ($default.name -match '^(.*\()(.*\))$') {
    # Windows renumbers a device that returns beside its old entry: "(2- Focusrite USB Audio)".
    $cases += @{Label='renumbered name'; Name="$($Matches[1])2- $($Matches[2])"; Found=$true}
}
$cases += @{Label='device gone'; Name='Analogue 1 + 2 (Interface yap never saw)'; Found=$false}
foreach ($case in $cases) {
    $null = New-YapSession -AppPath $AppPath -Name reconnect -Settings @{
        version=1; audio=@{enabled=$true; captureDeviceId=$stale; captureDeviceName=$case.Name; captureChannel=1
            enginePreset='auto'; chain=@{bypassed=$false; effects=@()}}
    } -Ui @{Width=1000;Height=760}
    try {
        Start-YapApp
        $state = Wait-Until { $s = (Send-YapRequest 'audio.getState').result; if ($s.streams -or ($s.error -and -not $case.Found)) { $s } } 'the streams to open' 30
        Invoke-Pump 1000
        $null = Save-YapCapture (Join-Path $OutDir "$($case.Label -replace ' ','-').png")
        if ($case.Found -and $state.streams.capture.deviceId -ne $default.id) { throw "$($case.Label): running on '$($state.streams.capture.deviceName)', not '$($default.name)'" }
        if ($state.settings.captureChannel -ne 1) { throw "$($case.Label): the saved channel was not kept" }
        $saved = (Get-YapSavedSettings).audio
        $bar = Find-Id 'AudioProblemBar'
        $notice = [bool]($bar -and -not $bar.Current.BoundingRectangle.IsEmpty)
        if ($case.Found) {
            if (@($state.deviceFallbacks).Count -gt 0 -or $notice) { throw "$($case.Label): reported a fallback for a device that was found" }
            if ($saved.captureDeviceId -ne $default.id -or $saved.captureDeviceName -ne $default.name) { throw "$($case.Label): the new ID and name were not saved" }
            Write-Host "PASS A saved input under a stale ID and its $($case.Label) is found again, keeps channel 2, and its new ID is saved"
        } else {
            if (@($state.deviceFallbacks).Count -eq 0 -or -not $notice) { throw "$($case.Label): the missing input was not reported" }
            if ($state.streams) { throw "$($case.Label): recording from '$($state.streams.capture.deviceName)' instead" }
            if ($saved.captureDeviceId -ne $stale) { throw "$($case.Label): the missing device's ID was not kept for its return" }
            Write-Host "PASS A missing input is waited for, is named in the mixer, and stays saved for its return"
        }
    } finally { Stop-YapApp }
}
