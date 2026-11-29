<#
.SYNOPSIS
Builds and tests the user-mode virtual microphone bridge model, without a WDK.
#>
[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release'
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$output = Join-Path $repo 'bench/tmp/driver-prototype'
foreach ($tool in 'cmake', 'ctest') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "'$tool' was not found. Install CMake and MSVC C++ Build Tools."
    }
}
cmake -S (Join-Path $PSScriptRoot 'prototype') -B $output -A x64
if ($LASTEXITCODE -ne 0) { throw 'Bridge prototype configure failed.' }
cmake --build $output --config $Configuration
if ($LASTEXITCODE -ne 0) { throw 'Bridge prototype build failed.' }
ctest --test-dir $output -C $Configuration --output-on-failure --verbose
if ($LASTEXITCODE -ne 0) { throw 'Bridge prototype tests failed.' }
Copy-Item -LiteralPath (Join-Path $output 'Testing/Temporary/LastTest.log') -Destination (Join-Path $output "$Configuration-tests.log")
