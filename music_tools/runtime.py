"""Find a native executable built from this source tree or installed locally."""
import os
from pathlib import Path
import shutil
import sys


def workspace_override():
    workspace = os.environ.get("PARTLANTERN_WORKSPACE")
    return Path(workspace).expanduser().resolve() if workspace else None


def project_workspace(file):
    library = file.resolve().parent.parent
    if library.name == "projects" and library.parent.name == ".local":
        return library.parent.parent
    return workspace_override()


def app_data_dir():
    home = Path.home()
    if sys.platform == "win32":
        return Path(os.environ.get("LOCALAPPDATA") or home / "AppData" / "Local") / "MusicTools"
    if sys.platform == "darwin":
        return home / "Library" / "Application Support" / "Partlantern"
    return Path(os.environ.get("XDG_DATA_HOME") or home / ".local" / "share") / "partlantern"


def vst3_dirs():
    home = Path.home()
    if sys.platform == "win32":
        common = Path(os.environ.get("CommonProgramFiles", "C:/Program Files/Common Files"))
        local = Path(os.environ.get("LOCALAPPDATA", home))
        desktops = (Path(value) / "Desktop" / "VSTs" / "VST3" for key in ("OneDrive", "USERPROFILE")
                    if (value := os.environ.get(key)))
        return common / "VST3", local / "Programs" / "Common" / "VST3", *desktops
    if sys.platform == "darwin":
        standard = Path("Library/Audio/Plug-Ins/VST3")
        return home / standard, Path("/") / standard
    return home / ".vst3", Path("/usr/lib/vst3"), Path("/usr/local/lib/vst3")


def voice_midi(workspace):
    root = Path(os.environ.get("PARTLANTERN_VOICE_MIDI_ROOT") or workspace.parent / "tools-voice-midi")
    interpreter = "Scripts/python.exe" if sys.platform == "win32" else "bin/python"
    return root / ".venv" / interpreter, root / "voice_cli.py"


def native_executable(root):
    name = "music-tools.exe" if sys.platform == "win32" else "music-tools"
    if explicit := os.environ.get("PARTLANTERN_NATIVE"):
        return Path(explicit).expanduser() if Path(explicit).expanduser().is_file() else None
    candidates = [root / "target" / mode / name for mode in ("release", "debug")]
    if sys.platform == "win32":
        candidates.insert(0, app_data_dir() / "bin" / name)
    if target := os.environ.get("CARGO_TARGET_DIR"):
        candidates[:0] = [Path(target) / mode / name for mode in ("release", "debug")]
    if executable := shutil.which(name):
        candidates.append(Path(executable))
    return next((candidate for candidate in candidates if candidate.is_file()), None)
