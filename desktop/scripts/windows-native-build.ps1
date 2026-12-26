# SPDX-License-Identifier: MIT
$ErrorActionPreference = 'Stop'
node scripts/build-native.cjs *> "$env:RUNNER_TEMP/native.log"
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Set-Content "$env:RUNNER_TEMP/native.done" -Value $env:GITHUB_SHA
