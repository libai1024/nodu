@echo off
setlocal EnableExtensions DisableDelayedExpansion
title ESP32S3 - Arduino 1.8.19 - ESP32-S3 - Verify only
set "IDE=%~dp0"
set "SKETCH_IN=%~f1"
if not exist "%IDE%arduino_debug.exe" goto misplaced
if not exist "%IDE%arduino.exe" goto misplaced
if not exist "%IDE%portable\packages\esp32\hardware\esp32\3.3.12\boards.txt" goto core
if not exist "%IDE%portable\packages\esp32\tools\esp-x32\2601\bin\xtensa-esp32s3-elf-g++.exe" goto core
if not exist "%IDE%portable\packages\esp32\tools\esp32s3-libs\3.3.12\flags\includes" goto core
powershell.exe -NoLogo -NoProfile -NonInteractive -Command "if ($env:IDE -notmatch '^[A-Za-z]:[\\a-zA-Z0-9_.-]+$' -or $env:IDE.Length -gt 54) { exit 3 }"
if errorlevel 1 goto pathproblem
set "JOB=%IDE%work\s3-%RANDOM%-%RANDOM%"
if exist "%JOB%" goto exists
mkdir "%JOB%\tmp" || goto nowrite
mkdir "%JOB%\build" || goto nowrite
mkdir "%JOB%\Sketch" || goto nowrite
set "TEMP=%JOB%\tmp"
set "TMP=%TEMP%"
set "LOG=%JOB%\verify.log"
set "INO=%JOB%\Sketch\Sketch.ino"
echo Select the main .ino file (for example esp32_firmware.ino). The original files will not be changed.
powershell.exe -NoLogo -NoProfile -STA -Command "$ErrorActionPreference='Stop'; $p=$env:SKETCH_IN; if (!$p) { Add-Type -AssemblyName System.Windows.Forms; $d=New-Object System.Windows.Forms.OpenFileDialog; $d.Title='ESP32-S3 - Select the main .ino file'; $d.Filter='Arduino sketch (*.ino)|*.ino'; if ($d.ShowDialog() -ne 'OK') {exit 2}; $p=$d.FileName }; if (!(Test-Path -LiteralPath $p -PathType Leaf) -or [IO.Path]::GetExtension($p) -ne '.ino') {throw 'Select the main .ino file'}; $s=[IO.Path]::GetDirectoryName($p); $o=[IO.Path]::GetDirectoryName($env:INO); if (Test-Path -LiteralPath (Join-Path $s 'src') -PathType Container) {throw 'Found a src folder. Use Start-Portable.cmd with a short English project path instead.'}; $others=Get-ChildItem -LiteralPath $s -File | Where-Object { $_.FullName -ne $p -and $_.Extension -in '.ino','.c','.cpp','.h','.hpp','.S','.cc' }; if ($others.Name -contains 'Sketch.ino') {throw 'Cannot copy a second Sketch.ino'}; Copy-Item -LiteralPath $p -Destination $env:INO; foreach ($f in $others) { Copy-Item -LiteralPath $f.FullName -Destination $o }; Write-Host ('Source copy: '+$o)"
if errorlevel 2 goto cancelled
if errorlevel 1 goto missing
if not exist "%INO%" goto missing
echo Verifying ESP32S3 Dev Module. The first build may take several minutes.
echo %LOG%
pushd "%IDE%" || goto nowrite
"%IDE%arduino_debug.exe" --verbose-build --board esp32:esp32:esp32s3:USBMode=hwcdc,CDCOnBoot=cdc,UploadMode=default --pref "build.path=%JOB%\build" --verify "%INO%" >"%LOG%" 2>&1
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" goto failed
if not exist "%JOB%\build\Sketch.ino.bin" goto failed
echo.
echo VERIFIED. No board was flashed. Original sketch unchanged.
echo Working copy: %INO%
echo Binary: %JOB%\build\Sketch.ino.bin
if /i "%~2"=="--check-only" exit /b 0
choice /C YN /M "Open this verified copy in the Arduino IDE now"
if errorlevel 2 exit /b 0
start "" /D "%IDE%" "%IDE%arduino.exe" "%INO%"
exit /b 0
:failed
echo.
echo VERIFY FAILED. First diagnostic:
powershell.exe -NoLogo -NoProfile -NonInteractive -Command "$log=Get-Content -LiteralPath $env:LOG; $m=$log | Select-String -Pattern 'fatal error:|error:|No such file|not found|exception|cannot open|access is denied' | Select-Object -First 1; if($m){$m.Line}else{$log|Select-Object -Last 8}"
echo Full log: %LOG%
goto stop
:misplaced
echo Put Check-ESP32S3.cmd beside arduino.exe inside Arduino-ESP32-Portable.
goto stop
:core
echo Incomplete ESP32 3.3.12 package. Extract the full archive with 7-Zip to a short path.
goto stop
:pathproblem
echo Use a short folder with English letters and no spaces, e.g. D:\Arduino-ESP32-Portable
goto stop
:missing
echo Choose the main .ino file from an extracted sketch with all its source files together.
goto stop
:exists
echo That work folder exists. Please run again to choose a new folder.
goto stop
:nowrite
echo Cannot create the work folder. Use a writable drive such as D:.
goto stop
:cancelled
echo Cancelled.
exit /b 2
:stop
if /i "%~2"=="--check-only" exit /b 1
pause
exit /b 1
