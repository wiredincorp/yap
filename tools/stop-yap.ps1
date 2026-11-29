<#
.SYNOPSIS
    Closes yap and stops its audio engine cleanly, so a rebuild can replace them.

.DESCRIPTION
    Closes yap's windows, then asks the engine to shut down over its control
    pipe. A clean shutdown matters: an engine killed with plugins loaded makes
    the next one pause plugins as a crash precaution. Anything still running
    after the timeout is stopped forcibly.

.EXAMPLE
    ./tools/stop-yap.ps1
#>
[CmdletBinding()]
param([int]$TimeoutSeconds = 10)

$ErrorActionPreference = 'Stop'

function Wait-Exit([System.Diagnostics.Process[]]$Processes) {
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    foreach ($process in $Processes) {
        $left = [int][Math]::Max(0, ($deadline - (Get-Date)).TotalMilliseconds)
        if (-not $process.WaitForExit($left)) {
            Write-Warning "$($process.ProcessName) ($($process.Id)) did not exit; stopping it."
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        }
    }
}

$apps = @(Get-Process yap -ErrorAction SilentlyContinue)
foreach ($app in $apps) { [void]$app.CloseMainWindow() }
if ($apps) { Wait-Exit $apps; Write-Host "Closed yap." }

$engines = @(Get-Process yap-engine -ErrorAction SilentlyContinue)
if (-not $engines) { Write-Host 'The engine is not running.'; return }

# Same name as the engine's default pipe (engine/micchain-engine/src/pipe.rs).
$session = (Get-Process -Id $PID).SessionId
$pipe = [System.IO.Pipes.NamedPipeClientStream]::new('.', "MicChain.Engine.v2.s$session", [System.IO.Pipes.PipeDirection]::InOut)
try {
    $pipe.Connect(2000)
    $writer = [System.IO.StreamWriter]::new($pipe, [System.Text.UTF8Encoding]::new($false))
    $writer.Write("{`"id`":1,`"method`":`"engine.shutdown`",`"params`":{}}`n")
    $writer.Flush()
    Write-Host 'Asked the engine to shut down.'
}
catch {
    Write-Warning "Could not reach the engine's pipe: $($_.Exception.Message)"
}
finally {
    $pipe.Dispose()
}
Wait-Exit $engines
Write-Host 'Stopped the engine.'
