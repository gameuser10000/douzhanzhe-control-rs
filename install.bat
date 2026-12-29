@echo off
rem ---------------------------------------------------------------------------
rem  Douzhanzhe Control v3 - one-click installer entry point.
rem  Keep this file ASCII-only: cmd.exe parses .bat with the OEM codepage, so
rem  UTF-8 multibyte characters corrupt line parsing. All localized output is
rem  produced by setup.ps1 (saved as UTF-8 with BOM).
rem ---------------------------------------------------------------------------
setlocal EnableExtensions
title Douzhanzhe Control v3 Setup

set "SETUP=%~dp0setup.ps1"
if not exist "%SETUP%" (
    echo [ERROR] setup.ps1 not found. Extract the whole archive before running.
    pause
    exit /b 1
)

rem check     = environment report only, no administrator required
rem elevated  = internal marker set after the UAC prompt succeeded
if /i "%~1"=="check" goto :checkonly
if /i "%~1"=="elevated" goto :run_direct

net session >nul 2>&1
if %ERRORLEVEL%==0 goto :run_direct

echo Requesting administrator privileges, please click "Yes" in the UAC prompt...
powershell -NoProfile -ExecutionPolicy Bypass -Command "try { Start-Process -FilePath '%~f0' -Verb RunAs -ArgumentList 'elevated' } catch { Write-Host ''; Write-Host '[CANCELLED] Administrator consent was declined, nothing was installed.' }"
exit /b 0

:run_direct
powershell -NoProfile -ExecutionPolicy Bypass -File "%SETUP%"
echo.
pause
exit /b 0

:checkonly
powershell -NoProfile -ExecutionPolicy Bypass -File "%SETUP%" -Mode CheckOnly
echo.
pause
exit /b 0