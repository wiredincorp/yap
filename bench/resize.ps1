param(
    [string]$AppPath = 'app/MicChain.App/bin/x64/Release/net10.0-windows10.0.26100.0/win-x64/yap.exe',
    [string]$OutFile = 'bench/results/resize.json',
    [ValidateSet('100', '125', '150')][string]$Scale = '100',
    [int]$Runs = 5
)
<#
Measures live-resize cost in an isolated, muted test session (see
tools/YapUiTest.psm1). The window shows a docked eight-band EQ (the busiest
built-in editor) and the app sweeps its own size one step per frame; see
app/MicChain.App/ResizeProbe.cs for what each number covers.
#>
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot '../tools/YapUiTest.psm1') -Force
$bands = @(
    @{shape='lowCut';enabled=$true;frequencyHz=80;gainDb=0;q=0.707;slopeDb=24},
    @{shape='lowShelf';enabled=$true;frequencyHz=120;gainDb=2;q=0.707},
    @{shape='bell';enabled=$true;frequencyHz=250;gainDb=-3;q=2.2;rangeDb=-6;thresholdDb=-30},
    @{shape='bell';enabled=$true;frequencyHz=900;gainDb=1.5;q=1.4},
    @{shape='bell';enabled=$true;frequencyHz=2800;gainDb=3;q=1.8;rangeDb=-6;thresholdDb=-30},
    @{shape='bell';enabled=$true;frequencyHz=6200;gainDb=-2.5;q=4.5},
    @{shape='highShelf';enabled=$true;frequencyHz=10000;gainDb=2.5;q=0.707},
    @{shape='highCut';enabled=$true;frequencyHz=16000;gainDb=0;q=0.707;slopeDb=18}
)
$effects = @(@{kind='equalizer';enabled=$true;bands=$bands}, @{kind='compressor';enabled=$true;thresholdDb=-18;ratio=3}, @{kind='limiter';enabled=$true;ceilingDb=-1})
$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutFile)
New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
Remove-Item -ErrorAction SilentlyContinue $out, "$out.go"
$null = New-YapSession -AppPath $AppPath -Name resize -Settings @{version=1;audio=@{enabled=$false;chain=@{bypassed=$false;effects=$effects}}} -Ui @{Width=1200;Height=900;ChainWidth=300;Scale=[int]$Scale}
try {
    Start-YapApp -Environment @{ YAP_UI_RESIZE_PROBE = $out }
    $null = Get-Id 'EffectResponsePlot'
    Invoke-Pump 1000
    $reports = foreach ($run in 1..$Runs) {
        Remove-Item -ErrorAction SilentlyContinue $out
        Set-Content "$out.go" 'go'
        $null = Wait-Until { Test-Path $out } 'the resize probe' 180
        Invoke-Pump 300
        $report = Get-Content $out -Raw | ConvertFrom-Json
        if ($report.error) { throw $report.error }
        $report
    }
    # The median of each figure across runs: other work on the machine makes single runs noisy.
    function Median([double[]]$values) { $s = $values | Sort-Object; $s[[int][math]::Floor(($s.Count - 1) / 2)] }
    $summary = foreach ($phase in $reports[0].phases.phase) {
        $phaseRuns = $reports | ForEach-Object { $_.phases | Where-Object phase -eq $phase }
        $sections = [ordered]@{}
        foreach ($name in ($phaseRuns.sections | ForEach-Object { $_.PSObject.Properties.Name } | Sort-Object -Unique)) {
            $sections[$name] = Median ($phaseRuns | ForEach-Object { if ($_.sections.$name) { $_.sections.$name.msPerStep } else { 0 } })
        }
        [pscustomobject]@{
            Phase = $phase; Steps = $phaseRuns[0].steps
            'Step mean' = Median $phaseRuns.stepMs.mean; 'Step p95' = Median $phaseRuns.stepMs.p95
            'Frame p50' = Median $phaseRuns.frameIntervalMs.p50; 'Frame p95' = Median $phaseRuns.frameIntervalMs.p95
            'Frames >20ms' = Median $phaseRuns.framesOver20ms; 'KB/step' = Median $phaseRuns.managedKBPerStep
            Sections = ($sections.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' '
        }
    }
    $summary | Format-Table -AutoSize -Wrap | Out-String -Width 220 | Write-Host
    @{ runs = $Runs; scale = $Scale; median = @($summary); raw = @($reports) } | ConvertTo-Json -Depth 8 | Set-Content $out
    Write-Host "Medians of $Runs runs. Raw: $out"
}
finally {
    Stop-YapApp
}
