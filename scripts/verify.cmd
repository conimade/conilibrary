@echo off
setlocal enabledelayedexpansion
chcp 65001 >nul
rem ============================================================================
rem ConiLibrary formal verification entry point (Verus + Quint).
rem This script is independent from build.cmd / cargo build and never blocks them.
rem Usage:
rem   scripts\verify.cmd            run all available checks (verus + quint)
rem   scripts\verify.cmd verus      run Verus proofs only
rem   scripts\verify.cmd quint      run Quint model checks only
rem ============================================================================
for %%I in ("%~dp0..") do set "ROOT=%%~fI"
set "MODE=%~1"
if "%MODE%"=="" set "MODE=all"

set "VERUS_DIR=%ROOT%\verification\verus"
set "QUINT_DIR=%ROOT%\verification\quint"
set "FAILED=0"
set "VERUS_OK=1"
set "QUINT_OK=1"

set "VERUS_BIN="
where verus >nul 2>nul
if not errorlevel 1 set "VERUS_BIN=verus"
if "%VERUS_BIN%"=="" if exist "D:\soft\verus-x86-win\verus.exe" set "VERUS_BIN=D:\soft\verus-x86-win\verus.exe"

set "QUINT_BIN="
where quint >nul 2>nul
if not errorlevel 1 set "QUINT_BIN=quint"

if "%MODE%"=="all" goto :run_all
if /i "%MODE%"=="verus" goto :run_verus
if /i "%MODE%"=="quint" goto :run_quint
echo Unknown mode: %MODE% (expected: all ^| verus ^| quint)
exit /b 2

:run_all
call :do_verus
call :do_quint
goto :summary

:run_verus
call :do_verus
goto :summary

:run_quint
call :do_quint
goto :summary

:do_verus
if "%VERUS_BIN%"=="" (
    set "VERUS_OK=0"
    echo [verify] Verus not found in PATH. Skipping Verus proofs.
    echo [verify] Install guide: download a Verus release from https://github.com/verus-lang/verus/releases
    echo [verify] and add the folder that contains verus.exe to PATH ^(or set VERUS_BIN^).
    goto :eof
)
echo [verify] Using Verus: %VERUS_BIN%
for %%F in ("%VERUS_DIR%\*.rs") do (
    echo [verify] verus %%~nxF
    "%VERUS_BIN%" "%%~fF"
    if errorlevel 1 (
        set "VERUS_OK=0"
        echo [verify] FAILED: %%~nxF
    )
)
goto :eof

:do_quint
if "%QUINT_BIN%"=="" (
    set "QUINT_OK=0"
    echo [verify] Quint not found in PATH. Skipping Quint model checks.
    echo [verify] Install guide: install Node.js 18+ then run "npm install -g @informalsystems/quint".
    goto :eof
)
echo [verify] Using Quint: %QUINT_BIN%
if exist "%QUINT_DIR%\sync_protocol.qnt" (
    echo [verify] quint verify sync_protocol.qnt
    call "%QUINT_DIR%\..\..\scripts\verify_quint_one.cmd" "%QUINT_BIN%" "%QUINT_DIR%\sync_protocol.qnt" Inv_NoDataLoss Inv_EventualConsistency
    if errorlevel 1 set "QUINT_OK=0"
)
if exist "%QUINT_DIR%\android_lifecycle.qnt" (
    echo [verify] quint verify android_lifecycle.qnt
    call "%QUINT_DIR%\..\..\scripts\verify_quint_one.cmd" "%QUINT_BIN%" "%QUINT_DIR%\android_lifecycle.qnt" Inv_NoUseAfterFreeSurface Inv_NoStalePageCommit
    if errorlevel 1 set "QUINT_OK=0"
)
goto :eof

:summary
echo [verify] Summary: verus=%VERUS_OK% quint=%QUINT_OK%
if not "%VERUS_OK%"=="1" exit /b 1
if not "%QUINT_OK%"=="1" exit /b 1
exit /b 0
