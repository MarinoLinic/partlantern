@echo off
setlocal
set "APP=%LOCALAPPDATA%\MusicTools\bin\music-tools.exe"
if not exist "%APP%" (
    call "%~dp0Setup.cmd" || exit /b 1
)
start "" "%APP%" --root "%~dp0." %*
