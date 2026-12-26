# SPDX-License-Identifier: MIT
# Automated Windows x64 builder & relocated-path verifier for Arduino for ESP32 - Portable.
# Designed for GitHub Actions (windows-latest) or any clean Windows x64 machine.

[CmdletBinding()]
param(
    [string]$ManifestPath = (Join-Path $PSScriptRoot "libraries.json"),
    [string]$WorkRoot = "C:\arduino-esp32-work",
    [string]$OutDir = (Join-Path (Resolve-Path (Join-Path $PSScriptRoot "..\..")) "dist-arduino-esp32"),
    [string]$Esp32VersionOverride = "",
    [string]$ArduinoCliVersion = "1.3.1",
    [switch]$KeepCache
)

$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $false
$ProgressPreference = "SilentlyContinue"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Invoke-Native([string]$Exe, [string[]]$Arguments, [string]$LogFile = "") {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        if ($LogFile) {
            & $Exe @Arguments 2>&1 | ForEach-Object { "$_" } | Tee-Object -FilePath $LogFile | Out-Host
        } else {
            & $Exe @Arguments 2>&1 | ForEach-Object { "$_" } | Out-Host
        }
        return [int]$LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
}

function Write-Step([string]$Msg) {
    Write-Host ""
    Write-Host "============================================================" -ForegroundColor Cyan
    Write-Host ">>> $Msg" -ForegroundColor Cyan
    Write-Host "============================================================" -ForegroundColor Cyan
}

function Invoke-Download([string]$Url, [string]$OutFile) {
    if (Test-Path $OutFile) {
        Write-Host "Using cached download: $OutFile"
        return
    }
    Write-Host "Downloading $Url -> $OutFile"
    & curl.exe -fSL --retry 4 --retry-delay 3 -o $OutFile $Url
    if ($LASTEXITCODE -ne 0) {
        throw "curl download failed ($LASTEXITCODE): $Url"
    }
}

function Write-Utf8NoBom([string]$Path, [string]$Content) {
    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $enc)
}

function Get-SevenZip() {
    $cmd = Get-Command 7z.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $fallback = "C:\Program Files\7-Zip\7z.exe"
    if (Test-Path $fallback) { return $fallback }
    throw "7z.exe not found on PATH or at $fallback"
}

$manifest = Get-Content -Raw -Encoding UTF8 $ManifestPath | ConvertFrom-Json
$ideVersion = [string]$manifest.ideVersion
$esp32Version = if ($Esp32VersionOverride) { $Esp32VersionOverride } else { [string]$manifest.esp32CoreVersion }
$esp32IndexUrl = [string]$manifest.esp32IndexUrl
$libraries = @($manifest.libraries)

$sevenZip = Get-SevenZip
$cacheDir = Join-Path $WorkRoot "_cache"
$stagingDir = Join-Path $cacheDir "staging"
$cliDir = Join-Path $cacheDir "arduino-cli"
$bundleFolderName = "Arduino-ESP32-Portable"
$ideDir = Join-Path $WorkRoot $bundleFolderName
$portableDir = Join-Path $ideDir "portable"
$sketchbookDir = Join-Path $portableDir "sketchbook"
$archiveBase = "Arduino-$ideVersion-ESP32-$esp32Version-Portable-win64"

if ($esp32Version -notmatch '^\d+\.\d+\.\d+$') { throw "Expected a stable ESP32 version" }
Write-Step "0. Environment & Disk Space Check"
Get-PSDrive C, D -ErrorAction SilentlyContinue | Format-Table Name, @{n='UsedGB';e={[math]::Round($_.Used/1GB,2)}}, @{n='FreeGB';e={[math]::Round($_.Free/1GB,2)}} -AutoSize
Write-Host "IDE Version     : $ideVersion"
Write-Host "ESP32 Core      : $esp32Version"
Write-Host "Libraries Count : $($libraries.Count)"
Write-Host "7-Zip           : $sevenZip"
Write-Host "WorkRoot        : $WorkRoot"
Write-Host "OutDir          : $OutDir"

New-Item -ItemType Directory -Force -Path $cacheDir, $stagingDir, $cliDir, $OutDir | Out-Null

Write-Step "1. Download & Extract Official Arduino IDE $ideVersion + arduino-cli $ArduinoCliVersion"
$ideZip = Join-Path $cacheDir "arduino-$ideVersion-windows.zip"
$cliZip = Join-Path $cacheDir "arduino-cli_${ArduinoCliVersion}_Windows_64bit.zip"
Invoke-Download "https://downloads.arduino.cc/arduino-$ideVersion-windows.zip" $ideZip
Invoke-Download "https://downloads.arduino.cc/arduino-cli/arduino-cli_${ArduinoCliVersion}_Windows_64bit.zip" $cliZip

if ($ideVersion -eq '1.8.19' -and (Get-FileHash $ideZip).Hash -ne 'c704a821089eab2588f1deae775916219b1517febd1dd574ff29958dca873945') { throw "IDE checksum mismatch" }
if ($ArduinoCliVersion -eq '1.3.1' -and (Get-FileHash $cliZip).Hash -ne 'cfece6f356fdc9ca003cc3f0a488470030719c8e0e7bfce5e42ac9410d87441f') { throw "CLI checksum mismatch" }

if (Test-Path $ideDir) { Remove-Item -Recurse -Force $ideDir }
$extractTmp = Join-Path $WorkRoot "_extract_ide"
if (Test-Path $extractTmp) { Remove-Item -Recurse -Force $extractTmp }
& $sevenZip x $ideZip "-o$extractTmp" -y | Out-Null
if ($LASTEXITCODE -ne 0) { throw "Failed to extract $ideZip" }
Move-Item (Join-Path $extractTmp "arduino-$ideVersion") $ideDir
Remove-Item -Recurse -Force $extractTmp

& $sevenZip x $cliZip "-o$cliDir" -y | Out-Null
if ($LASTEXITCODE -ne 0) { throw "Failed to extract $cliZip" }
$cliExe = Join-Path $cliDir "arduino-cli.exe"
if (-not (Test-Path $cliExe)) { throw "arduino-cli.exe missing after extract" }

New-Item -ItemType Directory -Force -Path (Join-Path $sketchbookDir "libraries") | Out-Null

Write-Step "2. Install Official esp32:esp32@$esp32Version (All Boards & Toolchains) into portable\"
$env:ARDUINO_DIRECTORIES_DATA = $portableDir
$env:ARDUINO_DIRECTORIES_DOWNLOADS = $stagingDir
$env:ARDUINO_DIRECTORIES_USER = $sketchbookDir
$env:ARDUINO_NETWORK_CONNECTION_TIMEOUT = "600s"

$rc = Invoke-Native $cliExe @("core", "update-index", "--additional-urls", $esp32IndexUrl)
if ($rc -ne 0) { throw "arduino-cli core update-index failed ($rc)" }

$rc = Invoke-Native $cliExe @("core", "install", "esp32:esp32@$esp32Version", "--additional-urls", $esp32IndexUrl)
if ($rc -ne 0) { throw "arduino-cli core install esp32:esp32@$esp32Version failed ($rc)" }

Invoke-Native $cliExe @("core", "list") | Out-Null

Write-Step "3. Install All $($libraries.Count) Curated Libraries into portable\sketchbook\libraries\"
foreach ($lib in $libraries) {
    Write-Host ">>> Installing library: $lib"
    $rc = Invoke-Native $cliExe @("lib", "install", "--no-deps", $lib)
    if ($rc -ne 0) {
        throw "Failed to install library: $lib ($rc)"
    }
}
Invoke-Native $cliExe @("lib", "list") | Out-Null

Write-Step "4. Clean Temporary Metadata & Write Portable Preferences / Notices"
Remove-Item -Recurse -Force (Join-Path $portableDir "tmp") -ErrorAction SilentlyContinue
Remove-Item -Force (Join-Path $portableDir "inventory.yaml") -ErrorAction SilentlyContinue

$prefsPath = Join-Path $portableDir "preferences.txt"
$prefsContent = @"
boardsmanager.additional.urls=$esp32IndexUrl
board=esp32s3
target_package=esp32
target_platform=esp32
custom_USBMode=esp32s3_hwcdc
custom_CDCOnBoot=esp32s3_cdc
custom_UploadMode=esp32s3_default
editor.linenumbers=true
editor.code_folding=true
update.check=false
build.verbose=false
upload.verbose=true
"@
Write-Utf8NoBom $prefsPath $prefsContent

# Keep the legacy Windows compiler's temporary directory outside the user profile.
$startFile = "Start-Portable.cmd"
Copy-Item -LiteralPath (Join-Path $PSScriptRoot "fix\$startFile") -Destination $ideDir
if ($ideVersion -eq "1.8.19" -and $esp32Version -eq "3.3.12") {
    foreach ($name in @("Check-ESP32S3.cmd", "使用说明.txt")) {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot "fix\$name") -Destination $ideDir
    }
}

$readmeContent = @"
Arduino for ESP32 - 离线便携版（Windows x64）
============================================================
版本：Arduino IDE $ideVersion (原生 portable 模式) + Espressif ESP32 Core $esp32Version
整理：Nodu 开源生态 (https://nodu.top/arduino-esp32/)

一、快速上手（无需安装、无需联网）
1. 请将整个文件夹解压到不含中文和空格的路径，例如 D:\Arduino-ESP32\ 。
2. 双击本目录内的 $startFile 启动 Arduino IDE。请将工程也放在简短的英文路径下。
3. 全部官方 ESP32 板卡包与交叉工具链位于 portable\packages\，
   全部 $($libraries.Count) 个预装开源库位于 portable\sketchbook\libraries\，
   移动时请保留整个 portable 目录。
4. ESP32-S3 原生 USB 串口烧录提示：
   工具 -> 开发板 -> esp32 -> ESP32S3 Dev Module
   工具 -> USB Mode -> Hardware CDC and JTAG
   工具 -> USB CDC On Boot -> Enabled

二、非官方整理与商标声明
本离线便携包包含未修改的官方 Arduino IDE $ideVersion 与 Espressif arduino-esp32 $esp32Version，
并非 Arduino SA 或乐鑫信息科技官方发布的安装包。
Arduino(R) 为 Arduino SA 注册商标；ESP32 与 Espressif(R) 为乐鑫信息科技商标。
完整开源许可证与对应上游源码仓库地址请见同目录 THIRD-PARTY-LICENSES.txt。
"@
Write-Utf8NoBom (Join-Path $ideDir "README-使用说明.txt") $readmeContent

$licensesContent = @"
Third-Party Open-Source Software Notices & Corresponding Source Links
=====================================================================

1. Arduino IDE $ideVersion (unmodified official Windows binary distribution)
   License : GNU General Public License v2.0 (GPL-2.0)
   Source  : https://github.com/arduino/Arduino/releases/tag/$ideVersion

2. Espressif arduino-esp32 Core $esp32Version
   License : GNU Lesser General Public License v2.1 (LGPL-2.1)
   Source  : https://github.com/espressif/arduino-esp32/releases/tag/$esp32Version

3. Espressif Toolchains & Utilities (esp-x32 / esp-rv32 GCC, GDB, OpenOCD, esptool, mklittlefs, mkspiffs, dfu-util)
   License : GPL-2.0 / GPL-3.0 (with GCC Runtime Library Exception) / MIT
   Source  : https://github.com/espressif/crosstool-NG
             https://github.com/espressif/esptool
             https://github.com/espressif/openocd-esp32

4. Pre-installed Third-Party Arduino Libraries ($($libraries.Count) libraries)
   Directory: portable\sketchbook\libraries\<LibraryName>\
   Each library retains its original LICENSE / COPYING and library.properties files.
"@
Write-Utf8NoBom (Join-Path $ideDir "THIRD-PARTY-LICENSES.txt") $licensesContent

# Free raw download cache before verification & compression to keep CI disk usage comfortable
if (-not $KeepCache) {
    Write-Host "Cleaning raw download cache ($cacheDir) to free disk space..."
    Remove-Item -Recurse -Force $cacheDir -ErrorAction SilentlyContinue
}

Write-Step "5. Collect Board & Library Inventory"
$boardsTxt = Join-Path $portableDir "packages\esp32\hardware\esp32\$esp32Version\boards.txt"
# Match top-level keys only. Debug presets also end in .name.
$hiddenBoards = @{}
$boardNames = @{}
$boardMcus = @{}
foreach ($line in Get-Content -Encoding UTF8 $boardsTxt) {
    $trimmed = $line.Trim()
    if ($trimmed -match '^([A-Za-z0-9_-]+)\.name=(.+)$') {
        $boardNames[$Matches[1]] = $Matches[2].Trim()
    } elseif ($trimmed -match '^([A-Za-z0-9_-]+)\.build\.mcu=(.+)$') {
        $boardMcus[$Matches[1]] = $Matches[2].Trim()
    } elseif ($trimmed -match '^([A-Za-z0-9_-]+)\.hide=true$') {
        $hiddenBoards[$Matches[1]] = $true
    }
}
$mcuCounts = @{}
foreach ($k in $boardNames.Keys) {
    $mcu = if ($boardMcus.ContainsKey($k)) { $boardMcus[$k] } else { "unknown" }
    if (-not $mcuCounts.ContainsKey($mcu)) { $mcuCounts[$mcu] = 0 }
    $mcuCounts[$mcu]++
}

$installedLibs = @()
foreach ($dir in (Get-ChildItem -Directory (Join-Path $sketchbookDir "libraries") | Sort-Object Name)) {
    $props = @{}
    $propFile = Join-Path $dir.FullName "library.properties"
    if (Test-Path $propFile) {
        foreach ($ln in Get-Content -Encoding UTF8 $propFile) {
            if ($ln -match '^([^=]+)=(.*)$') {
                $props[$Matches[1].Trim()] = $Matches[2].Trim()
            }
        }
    }
    $installedLibs += [ordered]@{
        folder  = $dir.Name
        name    = if ($props.ContainsKey("name")) { $props["name"] } else { $dir.Name }
        version = if ($props.ContainsKey("version")) { $props["version"] } else { "" }
        author  = if ($props.ContainsKey("author")) { $props["author"] } else { "" }
    }
}
Write-Host "ESP32 Boards Count : $($boardNames.Count)"
Write-Host "Installed Libraries: $($installedLibs.Count)"
if ($installedLibs.Count -ne $libraries.Count) {
    throw "Expected $($libraries.Count) installed libraries, found $($installedLibs.Count)"
}

# This must work with no path overrides from the install process.
Remove-Item Env:ARDUINO_DIRECTORIES_DATA, Env:ARDUINO_DIRECTORIES_DOWNLOADS, Env:ARDUINO_DIRECTORIES_USER
Write-Step "6. Relocated-Path Native Arduino IDE 1.8.19 Verification (ESP32-S3 + ESP32-C3)"
$relocParent = Join-Path $WorkRoot "_relocated_verify"
$relocIdeDir = Join-Path $relocParent "Moved-Arduino-ESP32"
if (Test-Path $relocParent) { Remove-Item -Recurse -Force $relocParent }
New-Item -ItemType Directory -Force -Path $relocParent | Out-Null
Move-Item $ideDir $relocIdeDir

$smokeRoot = Join-Path $PSScriptRoot "smoke-tests"
$verifyResults = @()

try {
    $arduinoDebug = Join-Path $relocIdeDir "arduino_debug.exe"
    $tests = @(
        @{
            id = "esp32s3_washbasin_parity"
            fqbn = "esp32:esp32:esp32s3:USBMode=hwcdc,CDCOnBoot=cdc,UploadMode=default"
            ino = Join-Path $smokeRoot "esp32s3_washbasin_parity\esp32s3_washbasin_parity.ino"
        },
        @{
            id = "esp32c3_common_libs"
            fqbn = "esp32:esp32:esp32c3:CDCOnBoot=cdc"
            ino = Join-Path $smokeRoot "esp32c3_common_libs\esp32c3_common_libs.ino"
        }
    )

    foreach ($t in $tests) {
        Write-Host ">>> Verifying $($t.id) [$($t.fqbn)] from relocated path $relocIdeDir"
        $buildOut = Join-Path $relocParent ("build_" + $t.id)
        New-Item -ItemType Directory -Force -Path $buildOut | Out-Null
        $logFile = Join-Path $OutDir ("verify-" + $t.id + ".log")

        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $exitCode = Invoke-Native $arduinoDebug @("--board", $t.fqbn, "--pref", "build.path=$buildOut", "--verbose-build", "--verify", $t.ino) $logFile
        $sw.Stop()

        if ($exitCode -ne 0) {
            throw "Verification FAILED for $($t.id) (exit code $exitCode)"
        }

        $logText = Get-Content -Raw -Encoding UTF8 $logFile
        if ($logText -match 'AppData\\Local\\Arduino15') {
            throw "Portability violation: build log for $($t.id) referenced AppData\Local\Arduino15!"
        }
        if ($logText -notmatch 'Moved-Arduino-ESP32\\portable\\packages\\esp32') {
            throw "Portability check failed: build log for $($t.id) did not resolve core from relocated portable\packages\esp32!"
        }
        if ($logText -notmatch 'Moved-Arduino-ESP32\\portable\\sketchbook\\libraries') {
            throw "Portability check failed: build log for $($t.id) did not resolve user libraries from relocated portable\sketchbook\libraries!"
        }
        $elfFile = Get-ChildItem -Path $buildOut -Filter "*.elf" | Select-Object -First 1
        $binFile = Get-ChildItem -Path $buildOut -Filter "*.ino.bin" | Select-Object -First 1
        $mergedFile = Get-ChildItem -Path $buildOut -Filter "*.merged.bin" | Select-Object -First 1
        if (-not $elfFile -or -not $binFile) {
            throw "Expected .elf and .ino.bin outputs missing in $buildOut"
        }

        Write-Host "PASSED $($t.id) in $([math]::Round($sw.Elapsed.TotalSeconds, 1))s (bin=$($binFile.Length) B, merged=$(if ($mergedFile) { $mergedFile.Length } else { 0 }) B)" -ForegroundColor Green
        $verifyResults += [ordered]@{
            id = $t.id
            fqbn = $t.fqbn
            durationSeconds = [math]::Round($sw.Elapsed.TotalSeconds, 1)
            binBytes = $binFile.Length
            mergedBinBytes = if ($mergedFile) { $mergedFile.Length } else { 0 }
            status = "passed"
        }
    }
} finally {
    if ((Test-Path $relocIdeDir) -and -not (Test-Path $ideDir)) {
        Move-Item $relocIdeDir $ideDir
    }
    Remove-Item -Recurse -Force $relocParent -ErrorAction SilentlyContinue
}

# Do not ship IDE-generated recent files, build paths, or runner preferences.
Write-Utf8NoBom $prefsPath $prefsContent
Remove-Item -Recurse -Force (Join-Path $portableDir "tmp") -ErrorAction SilentlyContinue

$unpackedBytes = (Get-ChildItem -Recurse -File $ideDir | Measure-Object -Property Length -Sum).Sum
Write-Host ("Unpacked Portable Directory Size: {0:N2} GB" -f ($unpackedBytes / 1GB))

Write-Step "7. Pack Portable Archive with 7-Zip & Generate SHA-256 Checksums"
$singleArchive = Join-Path $OutDir "$archiveBase.7z"
Get-ChildItem -Path $OutDir -Filter "$archiveBase.7z*" -ErrorAction SilentlyContinue | Remove-Item -Force

Push-Location $WorkRoot
try {
    & $sevenZip a -t7z -mx=5 -mmt=on -v1800m $singleArchive $bundleFolderName
    if ($LASTEXITCODE -ne 0) { throw "7z compression failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}

# Write volumes once to keep the CI runner within its disk budget.
$releaseFiles = @(Get-ChildItem -Path $OutDir -Filter "$archiveBase.7z.*" | Sort-Object Name)
if ($releaseFiles.Count -eq 0) { throw "Archive missing" }
if ($releaseFiles.Count -eq 1) {
    Move-Item $releaseFiles[0].FullName $singleArchive
    $releaseFiles = @(Get-Item $singleArchive)
}
& $sevenZip t $releaseFiles[0].FullName
if ($LASTEXITCODE -ne 0) { throw "Archive verification failed" }

$shaLines = @()
$artifactMeta = @()
foreach ($f in $releaseFiles) {
    $hash = (Get-FileHash -Path $f.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $shaLines += "$hash  $($f.Name)"
    $artifactMeta += [ordered]@{
        fileName = $f.Name
        bytes = $f.Length
        sizeMB = [math]::Round($f.Length / 1MB, 1)
        sha256 = $hash
    }
    Write-Host ("Artifact: {0} ({1:N1} MB) SHA256={2}" -f $f.Name, ($f.Length / 1MB), $hash)
}

$shaFile = Join-Path $OutDir "$archiveBase.7z.sha256"
Write-Utf8NoBom $shaFile (($shaLines -join "`n") + "`n")

$inventory = [ordered]@{
    generatedAt = [datetime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ")
    ideVersion = $ideVersion
    esp32CoreVersion = $esp32Version
    esp32BoardsCount = $boardNames.Count
    esp32McuCounts = $mcuCounts
    boards = @($boardNames.Keys | Sort-Object | ForEach-Object {
        [ordered]@{ id = $_; name = $boardNames[$_]; mcu = $boardMcus[$_]; hidden = $hiddenBoards.ContainsKey($_) }
    })
    librariesCount = $installedLibs.Count
    libraries = $installedLibs
    unpackedBytes = $unpackedBytes
    unpackedGB = [math]::Round($unpackedBytes / 1GB, 2)
    verifications = $verifyResults
    artifacts = $artifactMeta
}
$inventoryPath = Join-Path $OutDir "inventory.json"
Write-Utf8NoBom $inventoryPath ($inventory | ConvertTo-Json -Depth 6)

Write-Step "Done! All Artifacts Ready in $OutDir"
Get-ChildItem -Path $OutDir | Format-Table Name, @{n='SizeMB';e={[math]::Round($_.Length/1MB,2)}} -AutoSize
