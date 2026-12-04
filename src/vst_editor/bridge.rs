use crate::{audio, project};
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    process::{Child, ChildStdin, Stdio},
};
use vst3_host::{Parameter, Plugin, plugin::HostNotification};

pub(super) struct Bridge {
    child: Child,
    stdin: ChildStdin,
    scratch: tempfile::TempDir,
    preset_version: u64,
    restores_presets: bool,
}

impl Bridge {
    pub(super) fn start(
        spec: &project::Plugin,
        plugin: &mut Plugin,
        initial: &[Parameter],
    ) -> Result<Self> {
        let workspace = std::env::current_dir()?;
        let (python, source) = crate::runtime::analysis_setup(&workspace).context(
            "Set up Partlantern's optional analysis dependencies for the plug-in preview.",
        )?;
        let scratch = tempfile::tempdir()?;
        let request = scratch.path().join("piano.json");
        // Electra Demo opens a modal notice instead of accepting host preset restores.
        let restores_presets = !audio::is_electra_demo(spec);
        let preset = if !restores_presets || (spec.state.is_empty() && spec.preset.is_empty()) {
            None
        } else {
            let preset = scratch.path().join("original.vstpreset");
            plugin.save_vstpreset(&preset)?;
            Some(preset)
        };
        let params: BTreeMap<_, _> = initial
            .iter()
            .map(|param| (param.id.to_string(), &param.name))
            .collect();
        let names = |key: &String| params.get(key).copied().unwrap_or(key).clone();
        let mut parameters: BTreeMap<_, _> = spec
            .parameters
            .iter()
            .map(|(key, value)| (names(key), *value))
            .collect();
        if audio::is_swam(spec)
            && !parameters
                .keys()
                .any(|name| name.eq_ignore_ascii_case("Expression"))
        {
            if let Some(&(_, expression)) = spec
                .automation
                .iter()
                .find(|(key, _)| names(key).eq_ignore_ascii_case("Expression"))
                .and_then(|(_, values)| values.first())
            {
                parameters.insert("Expression".into(), expression);
            } else if preset.is_none() {
                parameters.insert("Expression".into(), 0.58);
            }
        }
        serde_json::to_writer(
            File::create_new(&request)?,
            &serde_json::json!({
                "path": &spec.path, "preset": preset, "parameters": parameters,
            }),
        )?;
        let log = File::create_new(scratch.path().join("error.txt"))?;
        let mut child = audio::command(python)
            .current_dir(source)
            .args(["-m", "music_tools.vst_audition"])
            .arg(request)
            .arg(scratch.path().join("piano.ready"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .context("Open compatible piano audio")?;
        let stdin = child.stdin.take().context("Open plug-in MIDI channel")?;
        Ok(Self {
            child,
            stdin,
            scratch,
            preset_version: 0,
            restores_presets,
        })
    }

    pub(super) fn ready(&self) -> bool {
        self.scratch.path().join("piano.ready").is_file()
    }

    pub(super) fn check(&mut self) -> Result<()> {
        if let Ok(error) = fs::read_to_string(self.scratch.path().join("piano.failed")) {
            bail!("{}", error.trim());
        }
        if let Some(status) = self.child.try_wait()? {
            let log = fs::read_to_string(self.scratch.path().join("error.txt")).unwrap_or_default();
            if log.trim().is_empty() {
                bail!("Preview audio stopped ({status}).");
            }
            bail!("{}", log.trim());
        }
        Ok(())
    }

    pub(super) fn notes(&mut self, notes: u128) -> Result<()> {
        let notes: Vec<_> = (0..128)
            .filter(|&note| notes & (1_u128 << note) != 0)
            .collect();
        self.send(serde_json::json!({"notes": notes}))
    }

    pub(super) fn parameter(&mut self, name: &str, value: f64) -> Result<()> {
        self.send(serde_json::json!({"parameters": {name: value}}))
    }

    pub(super) fn synchronize(
        &mut self,
        plugin: &mut Plugin,
        params: &[Parameter],
        rate: u32,
    ) -> Result<()> {
        let flags = plugin.take_restart_flags();
        let program_changed = plugin
            .take_host_notifications()
            .into_iter()
            .any(|notice| matches!(notice, HostNotification::ProgramListChanged { .. }));
        if self.restores_presets && (flags.param_values_changed() || program_changed) {
            super::flush_editor_settings(plugin, rate)?;
            self.preset_version += 1;
            let preset = self
                .scratch
                .path()
                .join(format!("changed-{}.vstpreset", self.preset_version));
            plugin.save_vstpreset(&preset)?;
            self.send(serde_json::json!({"preset": preset}))?;
        }
        let mut parameters = BTreeMap::new();
        for (id, value) in plugin.get_parameter_changes() {
            if let Some(param) = params
                .iter()
                .find(|param| param.id == id && !param.is_read_only && param.flags & (1 << 4) == 0)
            {
                parameters.insert(&param.name, value);
            }
        }
        if !parameters.is_empty() {
            self.send(serde_json::json!({"parameters": parameters}))?;
        }
        Ok(())
    }

    fn send(&mut self, value: serde_json::Value) -> Result<()> {
        let mut packet = serde_json::to_vec(&value)?;
        packet.push(b'\n');
        Ok(self.stdin.write_all(&packet)?)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
