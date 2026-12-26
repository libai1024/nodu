# SPDX-License-Identifier: MIT
# Only the disposable runner runs installed code. Cover the separate S3-first
# profile as well as the default profile. A closed proxy also blocks Go HTTP.
param(
    [Parameter(Mandatory=$true)][string]$Destination,
    [Parameter(Mandatory=$true)][string]$Report,
    [string]$Pack
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$IsWindows) {
    throw 'This smoke test needs a disposable GitHub-hosted Windows runner'
}
$app = Join-Path $Destination 'Nodu.exe'
$cli = 'Data\arduino\bin\1.5.1\win32-x64\arduino-cli.exe'
$programs = @($app, (Join-Path $Destination $cli))
$arguments = @((Join-Path $PSScriptRoot 'windows-installed-smoke.cjs'), $Report)
if ($Pack) { $arguments += $Pack }
else { $programs += Join-Path "$Destination-S3" $cli }
if (Test-Path -LiteralPath $Report) { throw 'Unexpected existing smoke report' }
$rules = @()
$log = Join-Path $env:RUNNER_TEMP ((Split-Path $Destination -Leaf) + '-smoke')
try {
    foreach ($exe in $programs) {
        $rules += New-NetFirewallRule -DisplayName "Nodu offline smoke $env:GITHUB_RUN_ID" -Direction Outbound -Action Block -Program $exe -Profile Any
    }
    Remove-Item Env:NODE_OPTIONS -ErrorAction SilentlyContinue
    $env:ELECTRON_RUN_AS_NODE = '1'
    $env:HTTP_PROXY = $env:HTTPS_PROXY = 'http://127.0.0.1:1'
    $env:NO_PROXY = ''
    $quoted = $arguments | ForEach-Object { '"' + $_ + '"' }
    $proc = Start-Process $app -ArgumentList $quoted -PassThru -Wait -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err"
    Get-Content "$log.out","$log.err" -Tail 75
    if ($proc.ExitCode -or !(Test-Path -LiteralPath $Report)) { throw "Installed C3/S3 compilation failed ($($proc.ExitCode))" }
} finally {
    foreach ($rule in $rules) { Remove-NetFirewallRule -InputObject $rule }
}
