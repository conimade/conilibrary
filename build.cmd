@echo off
setlocal
chcp 65001 >nul
set "ROOT=%~dp0"
if "%ROOT:~-1%"=="\" set "ROOT=%ROOT:~0,-1%"
set "CHECK_ONLY=0"
for %%A in (%*) do (
    if /i "%%~A"=="-CheckOnly" set "CHECK_ONLY=1"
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
