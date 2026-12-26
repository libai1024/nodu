# SPDX-License-Identifier: MIT
# Only the disposable runner runs installed code. Cover the separate S3-first
# profile as well as the default profile. A closed proxy also blocks Go HTTP.
param(
    [Parameter(Mandatory=$true)][string]$Destination,
    [Parameter(Mandatory=$true)][string]$Report,
    [string]$Pack,
    [string]$LanguageReport
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$IsWindows) {
    throw 'This smoke test needs a disposable GitHub-hosted Windows runner'
}
$app = Join-Path $Destination 'Nodu.exe'
$cli = 'Data\arduino\bin\1.5.1\win32-x64\arduino-cli.exe'
$programs = @($app, (Join-Path $Destination $cli), (Join-Path "$Destination-S3" $cli))
$arguments = @((Join-Path $PSScriptRoot 'windows-installed-smoke.cjs'), $Report)
if ($Pack) { $arguments += $Pack }
if ($LanguageReport) {
    $resources = Join-Path $Destination 'resources\app\node_modules\@scope\studio-extension\resources'
    $bin = Join-Path $resources 'bin\win32-x64'
    if ($Pack) {
        $pin = (Get-Content -LiteralPath (Join-Path $resources 'arduino\offline\required.json') -Raw | ConvertFrom-Json).optionalPack
        if ($pin.schema -ne 2 -or $pin.sha256 -cnotmatch '^[0-9a-f]{64}$' -or $pin.storageKey -cnotmatch '^[0-9a-f]{64}$') { throw 'Invalid ESP32 package pin' }
        $bin = Join-Path $Destination "Data\arduino\offline-packs\$($pin.storageKey)\editor"
    }
    foreach ($tool in 'arduino-language-server.exe','arduino-clangd-launcher.exe','arduino-clangd\bin\clangd.exe') {
        $programs += Join-Path $bin $tool
    }
}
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
    if ($proc.ExitCode -or !(Test-Path -LiteralPath $Report)) { throw "Installed ESP32 / STM32 verification failed ($($proc.ExitCode))" }
    if ($LanguageReport) {
        # Profile measurements above must not include the LSP's test projects or caches.
        $env:NODU_ARDUINO_HOME = Join-Path $Destination 'Data\arduino'
        $env:NODU_ARDUINO_RESOURCES = Join-Path $resources 'arduino'
        $env:NODU_ARDUINO_OFFLINE_BUNDLES = Join-Path $resources 'arduino\offline'
        $evidence = Join-Path $env:RUNNER_TEMP 'Nodu LSP 测试'
        New-Item -ItemType Directory -Path $evidence | Out-Null
        node "$PSScriptRoot/arduino-language.e2e.cjs" --middleware --incremental --check-libraries "--installed-bin=$bin" "--evidence=$evidence"
        if ($LASTEXITCODE) {
            Get-ChildItem $evidence -Filter '*-stderr.txt' | ForEach-Object { Get-Content $_.FullName -Tail 35 }
            throw "Installed Arduino language test failed ($LASTEXITCODE)"
        }
        $checks = Get-Content "$evidence/result.json" -Raw | ConvertFrom-Json
        if ($checks.results.Count -ne 2) { throw 'Both targets must pass the language test' }
        $summary = @{
            commit = $env:GITHUB_SHA
            version = $env:VERSION
            results = @($checks.results | Select-Object -Property * -ExcludeProperty project)
        }
        $summary | ConvertTo-Json -Depth 12 | Set-Content -Encoding utf8 -LiteralPath $LanguageReport
    }
} finally {
    foreach ($rule in $rules) { Remove-NetFirewallRule -InputObject $rule }
}
