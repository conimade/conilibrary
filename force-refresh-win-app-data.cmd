@echo off
setlocal EnableExtensions
chcp 65001 >nul

rem Force-refresh ConiLibrary Windows desktop user data.
rem Deletes user data under %LOCALAPPDATA%\ConiLibrary and %APPDATA%\ConiLibrary
rem so the app starts as if it had never been installed (books, database,
rem covers, sync certs, window state and reader settings are all removed).
rem Usage: force-refresh-win-app-data.cmd [--yes]

set "LOCAL_DATA=%LOCALAPPDATA%\ConiLibrary"
set "ROAMING_DATA=%APPDATA%\ConiLibrary"
set "ASSUME_YES=0"
if /i "%~1"=="--yes" set "ASSUME_YES=1"

echo ============================================================
echo  ConiLibrary Windows desktop user data reset
echo ============================================================
echo  Local data : %LOCAL_DATA%
echo  Roaming    : %ROAMING_DATA%
echo ============================================================

if "%ASSUME_YES%"=="0" (
    choice /C YN /N /M "Delete all ConiLibrary user data? [Y/N] "
    if errorlevel 2 exit /b 0
)

rem Stop the app so the SQLite database and copied book files are not locked.
taskkill /F /IM ConiLibrary.exe >nul 2>&1
if not errorlevel 1 (
    echo Stopped running ConiLibrary.exe
    timeout /t 1 /nobreak >nul
)

call :remove_dir "%LOCAL_DATA%" || goto :failed
call :remove_dir "%ROAMING_DATA%" || goto :failed

echo.
echo Done. All ConiLibrary user data has been reset.
exit /b 0

:remove_dir
if not exist "%~1" (
    echo Already clean: %~1
    exit /b 0
)
rmdir /S /Q "%~1"
if exist "%~1" (
    echo Failed to remove: %~1
    exit /b 1
)
echo Removed: %~1
exit /b 0

:failed
echo.
echo Reset failed. Please close ConiLibrary and run this script again.
exit /b 1
