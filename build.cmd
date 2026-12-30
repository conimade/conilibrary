@echo off
setlocal
chcp 65001 >nul
set "ROOT=%~dp0"
if "%ROOT:~-1%"=="\" set "ROOT=%ROOT:~0,-1%"

set "CHOICE="
set "CHECK_ONLY=0"
for %%A in (%*) do (
    if /i "%%~A"=="1" set "CHOICE=1"
    if /i "%%~A"=="2" set "CHOICE=2"
    if /i "%%~A"=="3" set "CHOICE=3"
    if /i "%%~A"=="4" set "CHOICE=4"
    if /i "%%~A"=="5" set "CHOICE=5"
    if /i "%%~A"=="-CheckOnly" set "CHECK_ONLY=1"
)

rem V2.0 targets: 1=All(Windows+Android) 2=Windows full NSIS 3-component installer
rem               3=Android dual APK 4=Windows library only 5=Windows reader only
if not "%CHOICE%"=="" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%ROOT%\scripts\build-v2.ps1" -Choice %CHOICE%
    set "EXIT_CODE=%ERRORLEVEL%"
    exit /b %EXIT_CODE%
)

if "%CHECK_ONLY%"=="0" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%ROOT%\scripts\fetch_classifier_model.ps1"
    if errorlevel 1 (
        echo Failed to fetch classifier model assets.
        exit /b 1
    )
)
set "PS1=%ROOT%\tools\build_gui.ps1"
if not exist "%PS1%" (
    echo Missing build helper: %PS1%
    exit /b 1
)
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%PS1%" %*
set "EXIT_CODE=%ERRORLEVEL%"
exit /b %EXIT_CODE%
