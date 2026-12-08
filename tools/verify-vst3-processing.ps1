<#
.SYNOPSIS
Runs actual stereo processing probes in bounded disposable child processes.
This does not capture the mic, write audio, alter live routing, or test native editors.
#>
[CmdletBinding()]
param(
 [Parameter(Mandatory)][string[]]$PluginPaths,
 [string]$EnginePath='target/release/yap-engine.exe',
 [string]$ResultsPath='bench/tmp/vst3-processing.json',
 [ValidateRange(1,60)][int]$TimeoutSeconds=10,
 [string]$Parameter
)
$ErrorActionPreference='Stop'
$engine=[IO.Path]::GetFullPath($EnginePath)
$results=@()
foreach($plugin in $PluginPaths){
 $start=[Diagnostics.ProcessStartInfo]::new($engine)
 $start.UseShellExecute=$false;$start.CreateNoWindow=$true
 $start.RedirectStandardOutput=$true;$start.RedirectStandardError=$true
 $start.ArgumentList.Add('--probe-vst3');$start.ArgumentList.Add([IO.Path]::GetFullPath($plugin))
 if($Parameter){$start.ArgumentList.Add('--param');$start.ArgumentList.Add($Parameter)}
 $process=[Diagnostics.Process]::Start($start)
 try {
  $stdout=$process.StandardOutput.ReadToEndAsync();$stderr=$process.StandardError.ReadToEndAsync()
  $finished=$process.WaitForExit($TimeoutSeconds*1000)
  if(-not $finished){$process.Kill($true);$null=$process.WaitForExit(2000)}
  $output=$stdout.GetAwaiter().GetResult();$errorText=$stderr.GetAwaiter().GetResult()
  $report=$null
  if($finished -and $process.ExitCode-eq0){$report=$output|ConvertFrom-Json}
  $results+=@{path=$plugin;exitCode=$process.ExitCode;timedOut=(-not $finished);report=$report;error=$errorText;stdout=$output}
  "$(Split-Path $plugin -Leaf): $(if(-not $finished){'timed out'}elseif($report){"$($report.processedFrames) frames, peak $($report.outputPeak), non-silent=$($report.nonSilent), buses $($report.layout.inputs) in/$($report.layout.outputs) out"}else{"failed ($($process.ExitCode)): $errorText"})"
 } finally {$process.Dispose()}
}
$destination=[IO.Path]::GetFullPath($ResultsPath)
New-Item -ItemType Directory -Force (Split-Path $destination -Parent) | Out-Null
@{capturedUtc=[DateTime]::UtcNow.ToString('o');sourceHead=(git rev-parse HEAD);dirty=[bool](git status --porcelain);engineSha256=(Get-FileHash $engine).Hash;timeoutSeconds=$TimeoutSeconds;scope='synthetic stereo processing and optional parameter-point probe; live chain, controller metadata/state and native editors remain pending';plugins=$results} | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $destination
if($results | Where-Object {-not $_.report -or -not $_.report.nonSilent}){exit 1}
