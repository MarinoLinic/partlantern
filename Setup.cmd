@echo off
setlocal
if /i "%~1"=="analysis" goto analysis
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
where cargo >nul 2>nul || (echo Install Rust, then run Setup again. & exit /b 1)
if exist "C:\msys64\mingw64\bin\gcc.exe" (
    set "PATH=C:\msys64\mingw64\bin;%PATH%"
    set "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=C:\msys64\mingw64\bin\gcc.exe"
)
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\MusicTools\build"
if not exist "%LOCALAPPDATA%\MusicTools\bin" mkdir "%LOCALAPPDATA%\MusicTools\bin"
cargo build --release --locked --manifest-path "%~dp0Cargo.toml" || exit /b 1
copy /Y "%CARGO_TARGET_DIR%\release\music-tools.exe" "%LOCALAPPDATA%\MusicTools\bin\music-tools.exe" >nul || exit /b 1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\register-windows.ps1" -Workspace "%~dp0." -Executable "%LOCALAPPDATA%\MusicTools\bin\music-tools.exe" || exit /b 1
echo Partlantern is installed. Open Partlantern from the Start menu.
exit /b 0

:analysis
where uv >nul 2>nul || (echo Install uv and Python 3.12, then run Setup again. & exit /b 1)
set "APP=%~dp0"
if not exist "%APP%.venv\Scripts\python.exe" (
    py -3.12 -m venv --without-pip "%APP%.venv" || exit /b 1
)
uv --no-cache pip install --python "%APP%.venv\Scripts\python.exe" -r "%APP%requirements.txt" || exit /b 1
rem Use Basic Pitch's ONNX backend without installing the incompatible Windows TensorFlow dependency.
uv --no-cache pip install --python "%APP%.venv\Scripts\python.exe" --no-deps basic-pitch==0.4.0 || exit /b 1
call "%APP%bin\mt.cmd" doctor
