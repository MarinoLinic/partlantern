use anyhow::{Context, Result};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub fn data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("MusicTools"));
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home.map(|path| path.join("Library/Application Support/Partlantern"))
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|path| path.join(".local/share")))
            .map(|path| path.join("partlantern"))
    }
}

pub fn cache_dir() -> Option<PathBuf> {
    if let Some(path) = env::var_os("PARTLANTERN_CACHE_DIR") {
        return Some(path.into());
    }
    if cfg!(windows) {
        return data_dir();
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home.map(|path| path.join("Library/Caches/Partlantern"))
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|path| path.join(".cache")))
            .map(|path| path.join("partlantern"))
    }
}

fn source_workspace(path: &Path) -> bool {
    path.join("Cargo.toml").is_file() && path.join("music_tools_entry.py").is_file()
}

fn find_source(from: &Path) -> Option<PathBuf> {
    from.ancestors()
        .find(|path| source_workspace(path))
        .map(Path::to_path_buf)
}

fn registered_workspace(bin: &Path) -> Option<PathBuf> {
    let record = fs::read_to_string(bin.join("workspace.txt")).ok()?;
    let path = PathBuf::from(record.trim_start_matches('\u{feff}').trim());
    (path.is_absolute() && path.is_dir()).then_some(path)
}

pub fn workspace(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit.or_else(|| env::var_os("PARTLANTERN_WORKSPACE").map(PathBuf::from))
    {
        return fs::canonicalize(&path)
            .with_context(|| format!("Open workspace {}", path.display()));
    }
    let executable = env::current_exe()?;
    if let Some(bin) = executable.parent() {
        if let Some(path) = registered_workspace(bin) {
            return Ok(path);
        }
        if let Some(source) = find_source(bin) {
            return Ok(source);
        }
    }
    if let Ok(cwd) = env::current_dir()
        && let Some(source) = find_source(&cwd)
    {
        return Ok(source);
    }
    data_dir().context("Partlantern could not locate the user's app data directory.")
}

fn venv_python(root: &Path) -> Option<PathBuf> {
    let path = root.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    });
    path.is_file().then_some(path)
}

fn source_for_analysis(workspace: &Path) -> Result<PathBuf> {
    if let Some(source) = env::var_os("PARTLANTERN_SOURCE").map(PathBuf::from) {
        anyhow::ensure!(
            source_workspace(&source),
            "PARTLANTERN_SOURCE does not point to a Partlantern checkout: {}",
            source.display()
        );
        return fs::canonicalize(&source)
            .with_context(|| format!("Open Partlantern checkout {}", source.display()));
    }
    env::current_exe()
        .ok()
        .and_then(|executable| {
            let bin = executable.parent()?;
            registered_workspace(bin)
                .and_then(|registered| find_source(&registered))
                .or_else(|| find_source(bin))
        })
        .or_else(|| env::current_dir().ok().and_then(|cwd| find_source(&cwd)))
        .or_else(|| find_source(workspace))
        .context("Set PARTLANTERN_SOURCE to the Partlantern checkout to use the analysis tools.")
}

pub fn analysis_setup(workspace: &Path) -> Result<(PathBuf, PathBuf)> {
    let source = source_for_analysis(workspace)?;
    let python = env::var_os("PARTLANTERN_PYTHON")
        .map(PathBuf::from)
        .or_else(|| venv_python(&source))
        .with_context(|| {
            format!(
                "Set up the analysis environment in {} or set PARTLANTERN_PYTHON.",
                source.display()
            )
        })?;
    Ok((python, source))
}

pub fn voice_midi(workspace: &Path) -> Option<(PathBuf, PathBuf)> {
    let root = if let Some(path) = env::var_os("PARTLANTERN_VOICE_MIDI_ROOT") {
        PathBuf::from(path)
    } else {
        let source = source_for_analysis(workspace).ok()?;
        source.parent()?.join("tools-voice-midi")
    };
    let entry = root.join("voice_cli.py");
    let python = venv_python(&root)?;
    entry.is_file().then_some((python, entry))
}
