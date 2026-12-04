@echo off
setlocal
if not exist "%~dp0..\.venv\Scripts\python.exe" (
    echo Run Setup.cmd first. 1>&2
    exit /b 1
)
"%~dp0..\.venv\Scripts\python.exe" -X utf8 "%~dp0..\music_tools_entry.py" %*
