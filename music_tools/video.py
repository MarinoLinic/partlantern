"""Use the native desktop editor's video renderer."""
from __future__ import annotations

import json
import os
import subprocess
import tempfile
from pathlib import Path

from .core import ROOT, Project, save_project
from .runtime import native_executable

THEMES = ("pitch-roll", "midnight", "atlantis", "desert")
VIEWS = ("falling", "sideways")
COLORS = ("gradient", "solid")
STYLES = ("stage", "monochrome", "sheet-music")


def export_video(project: Project, target: Path, *, theme="pitch-roll", width=1080, fps=30,
                 waveform: Path | None = None, view="falling", colors="gradient", style="stage",
                 workspace: Path | None = None):
    project.validate()
    if target.suffix.lower() != ".mp4" or target.exists():
        raise ValueError("Choose a new output filename ending in .mp4.")
    if theme not in THEMES or view not in VIEWS or width not in {360, 540, 720, 1080} or fps not in {15, 24, 30}:
        raise ValueError("Select a supported video layout, width, and frame rate.")
    if colors not in COLORS:
        raise ValueError("Choose gradient or solid note colors.")
    if style not in STYLES:
        raise ValueError("Choose stage, monochrome, or sheet-music video style.")
    native = native_executable(ROOT)
    if native is None:
        raise ValueError("Build Partlantern from source to enable the native video renderer.")
    target.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".music-tools-video-", dir=target.parent) as work:
        saved = Path(work) / "project.json"
        staged = Path(work) / target.name
        save_project(saved, project, create=True)
        command = [str(native), "--video", str(workspace or ROOT), str(saved), str(staged.resolve()),
                   view, str(width), str(fps)]
        if waveform is not None:
            command.append(str(waveform.resolve()))
        if colors == "solid":
            command.append("--colors=solid")
        if style != "stage":
            command.append(f"--style={style}")
        result = subprocess.run(command, capture_output=True, encoding="utf-8", errors="replace",
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        if result.returncode:
            raise RuntimeError(result.stderr.strip() or "The piano video renderer failed.")
        if not result.stdout.strip():
            raise RuntimeError("Rebuild Partlantern from source to update the video renderer.")
        meta = json.loads(result.stdout)
        staged.rename(target)
    return {**meta, "file": str(target.resolve()), "theme": theme, "view": view, "colors": colors, "style": style}
