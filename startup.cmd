@echo off
setlocal
pushd "%~dp0source" || exit /b 1
if "%~1"=="" (
    cargo run --locked -- serve
) else (
    cargo run --locked -- %*
)
set "NEXUS_EXIT=%ERRORLEVEL%"
popd
exit /b %NEXUS_EXIT%
