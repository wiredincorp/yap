<#
.SYNOPSIS
    Fails when this version is behind the newest stable release.

.DESCRIPTION
    yap only updates to a higher version, on either channel. A build behind the
    stable release, such as 1.10.0-a after 1.10.0, would reach nobody. Needs the
    GitHub CLI, signed in or with GH_TOKEN.

.EXAMPLE
    ./installer/test-version.ps1
    ./installer/test-version.ps1 -Version 1.10.0-a -Published v1.10.0, v1.9.1
#>
[CmdletBinding()]
param([string]$Version, [string[]]$Published)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
if (-not $Version) {
    $Version = (Select-String -Path (Join-Path $repo 'Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches.Groups[1].Value
}
if (-not $Published) {
    $Published = gh api 'repos/wiredincorp/yap/releases?per_page=100' --jq '.[] | select(.draft | not) | .tag_name'
    if ($LASTEXITCODE -ne 0 -or -not $Published) { throw 'GitHub did not list the releases.' }
}
$own = [semver]$Version
$all = $Published | ForEach-Object { [semver]($_ -replace '^v') } | Sort-Object -Descending
$stable = $all | Where-Object { -not $_.PreReleaseLabel } | Select-Object -First 1
if ($stable -and $own -lt $stable) {
    throw "$own is behind the stable release $stable, so no copy of yap would update to it. The next pre-release is $($stable.Major).$($stable.Minor + 1).0-a."
}
$newest = $all | Select-Object -First 1
if ($own -lt $newest) {
    Write-Warning "Copies with the pre-release $newest are ahead of $own and will not get it."
}
Write-Host "ok: $own is not behind the stable release $stable"
