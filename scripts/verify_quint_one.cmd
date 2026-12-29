@echo off
setlocal
rem Helper for scripts\verify.cmd: check one Quint model with a list of invariants.
rem Usage: verify_quint_one.cmd <quint.cmd> <model.qnt> <Inv1> [Inv2 ...]
rem By default this runs the fast bounded state-space check (`quint run`,
rem random simulation + invariant evaluation). Set QUINT_FULL_VERIFY=1 to call
rem Apalache symbolic verification (`quint verify`) instead.
set "QUINT=%~1"
set "MODEL=%~2"
shift
shift
set "INVARIANTS="
:collect
if "%~1"=="" goto :run
if "%INVARIANTS%"=="" (set "INVARIANTS=%~1") else (set "INVARIANTS=%INVARIANTS% and %~1")
shift
goto :collect
:run
if /i "%QUINT_FULL_VERIFY%"=="1" (
    echo [verify] quint verify %MODEL%
    call "%QUINT%" verify "%MODEL%" --invariant=%INVARIANTS%
) else (
    echo [verify] quint run %MODEL% ^(bounded model check^)
    call "%QUINT%" run "%MODEL%" --max-steps=60 --max-samples=2000 --invariant="%INVARIANTS%"
)
exit /b %ERRORLEVEL%
