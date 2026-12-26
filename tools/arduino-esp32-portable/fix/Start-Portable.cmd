@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "IDE=%~dp0"
if not exist "%IDE%arduino.exe" goto misplaced
if not exist "%IDE%portable\packages\esp32" goto misplaced
powershell.exe -NoLogo -NoProfile -NonInteractive -Command "if ($env:IDE -notmatch '^[A-Za-z]:[\\a-zA-Z0-9_.-]+$' -or $env:IDE.Length -gt 54) { exit 3 }"
if errorlevel 1 goto pathproblem
set "TEMP=%IDE%work\tmp"
set "TMP=%TEMP%"
if not exist "%TEMP%\." mkdir "%TEMP%"
if not exist "%TEMP%\." goto nowrite
if /i "%~1"=="--test" goto test
start "" /D "%IDE%" "%IDE%arduino.exe"
exit /b 0
:test
"%IDE%arduino_debug.exe" --board esp32:esp32:esp32s3:USBMode=hwcdc,CDCOnBoot=cdc,UploadMode=default --verify "%~f2"
exit /b %ERRORLEVEL%
:misplaced
echo Put this launcher next to arduino.exe in the extracted portable IDE.
goto stop
:pathproblem
echo Please move the complete portable IDE to a short English path, e.g. D:\Arduino-ESP32-Portable
goto stop
:nowrite
echo Please use a writable folder on a local drive.
:stop
if /i "%~1"=="--test" exit /b 1
pause
exit /b 1
