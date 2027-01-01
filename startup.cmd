@echo off
setlocal
pushd "%~dp0source" || exit /b 1
if /i "%~1"=="finance-demo" (
    if not "%~3"=="" exit /b 2
    python tests\finance_acceptance.py "%~2"
) else if "%~1"=="" (
    cargo run --locked -- serve
) else (
    cargo run --locked -- %*
)
set "NEXUS_EXIT=%ERRORLEVEL%"
popd
exit /b %NEXUS_EXIT%
