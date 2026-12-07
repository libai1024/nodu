@echo off
rem SPDX-License-Identifier: MIT
rem Runs the bundled Nodu CLI with Nodu.exe (Electron) in Node mode.
rem Order: NODU_CLI_RUNTIME, the enclosing Nodu installation, then node.exe on PATH.
setlocal
set "NODU_CLI_DIR=%~dp0"
set "NODU_CLI_SCRIPT=%NODU_CLI_DIR%nodu-cli.cjs"
if not exist "%NODU_CLI_SCRIPT%" set "NODU_CLI_SCRIPT=%NODU_CLI_DIR%..\..\lib\node\cli\main.js"
set "NODU_CLI_EXE=%NODU_CLI_RUNTIME%"
if not defined NODU_CLI_EXE if exist "%NODU_CLI_DIR%..\..\..\..\..\..\..\Nodu.exe" set "NODU_CLI_EXE=%NODU_CLI_DIR%..\..\..\..\..\..\..\Nodu.exe"
if not defined NODU_CLI_EXE for %%I in (node.exe) do set "NODU_CLI_EXE=%%~$PATH:I"
if not defined NODU_CLI_EXE (
  echo nodu: Nodu.exe or node.exe not found. Set NODU_CLI_RUNTIME. 1>&2
  exit /b 3
)
set "ELECTRON_RUN_AS_NODE=1"
"%NODU_CLI_EXE%" "%NODU_CLI_SCRIPT%" %*
exit /b %ERRORLEVEL%
