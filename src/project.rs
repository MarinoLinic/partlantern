use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

pub type Extra = Map<String, Value>;

fn workspace_assets(project_path: &Path) -> Option<PathBuf> {
    let library = project_path.parent()?.parent()?;
    let local = library.parent()?;
    if library.file_name()? != "projects" || local.file_name()? != ".local" {
        return None;
    }
    fs::canonicalize(local).ok()
}

fn relocate_asset(value: &mut String, local: &Path) {
    let parts: Vec<_> = value.split(['/', '\\']).collect();
    let Some(index) = parts.iter().rposition(|part| *part == ".local") else {
        return;
    };
    let tail = &parts[index + 1..];
    let drive = parts[0].as_bytes();
    let absolute = parts[0].is_empty()
        || (drive.len() == 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':');
    if !absolute
        || tail.is_empty()
        || tail
            .iter()
            .any(|part| matches!(*part, "" | "." | "..") || part.contains(':'))
        || Path::new(value).exists()
    {
        return;
    }
    let path = tail
        .iter()
        .fold(local.to_path_buf(), |path, part| path.join(part));
    if path.exists()
        && let Some(path) = path.to_str()
    {
        // Avoid serializing the extended-length prefix added by Windows canonicalize.
        *value = path
            .strip_prefix("\\\\?\\UNC\\")
            .map(|tail| format!("\\\\{tail}"))
            .unwrap_or_else(|| path.strip_prefix("\\\\?\\").unwrap_or(path).to_owned());
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Note {
    pub start: f64,
    pub end: f64,
    pub pitch: u8,
    #[serde(default = "velocity")]
    pub velocity: u8,
    #[serde(default)]
    pub track: usize,
    #[serde(default)]
    pub bends: Vec<(f64, f32)>,
}

fn velocity() -> u8 {
    90
}

impl Note {
    pub fn offset(&self, time: f64) -> f32 {
        let elapsed = time - self.start;
        let index = self.bends.partition_point(|point| point.0 <= elapsed);
        match (index, self.bends.len()) {
            (_, 0) => 0.,
            (0, _) => self.bends[0].1,
            (i, len) if i == len => self.bends[i - 1].1,
            (i, _) => {
                let (t0, a) = self.bends[i - 1];
                let (t1, b) = self.bends[i];
                a + (b - a) * ((elapsed - t0) / (t1 - t0)) as f32
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plugin {
    pub path: String,
    pub plugin_name: String,
    pub preset: String,
    pub parameters: std::collections::BTreeMap<String, f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub state: Vec<u8>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub automation: std::collections::BTreeMap<String, Vec<(f64, f64)>>,
}

impl Plugin {
    fn relocate_assets(&mut self, local: &Path) {
        relocate_asset(&mut self.path, local);
        relocate_asset(&mut self.preset, local);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Effect {
    pub kind: String,
    pub settings: std::collections::BTreeMap<String, f32>,
    pub bypass: bool,
    pub vst: Option<Plugin>,
    #[serde(flatten)]
    pub extra: Extra,
}

fn relocate_effects(effects: &mut [Effect], local: &Path) {
    for plugin in effects.iter_mut().filter_map(|effect| effect.vst.as_mut()) {
        plugin.relocate_assets(local);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mix {
    pub gain_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub reverb_send: f32,
    pub effects: Vec<Effect>,
    pub automation: std::collections::BTreeMap<String, Vec<(f64, f32)>>,
}

impl Mix {
    pub fn value(&self, key: &str, time: f64, fallback: f32) -> f32 {
        let Some(points) = self.automation.get(key).filter(|points| !points.is_empty()) else {
            return fallback;
        };
        let end = points.partition_point(|point| point.0 <= time);
        if end == points.len() {
            return points[end - 1].1;
        }
        let (t0, a) = if end == 0 {
            (0., fallback)
        } else {
            points[end - 1]
        };
        let (t1, b) = points[end];
        a + (b - a) * ((time - t0) / (t1 - t0).max(f64::EPSILON)) as f32
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Master {
    pub gain_db: f32,
    pub reverb: f32,
    pub room_size: f32,
    pub damping: f32,
    pub width: f32,
    pub reverb_return_db: f32,
    pub delay: f32,
    pub delay_ms: f32,
    pub feedback: f32,
    pub effects: Vec<Effect>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for Master {
    fn default() -> Self {
        Self {
            gain_db: 0.,
            reverb: 0.,
            room_size: 0.72,
            damping: 0.55,
            width: 1.,
            reverb_return_db: 0.,
            delay: 0.,
            delay_ms: 320.,
            feedback: 0.32,
            effects: Vec::new(),
            extra: Extra::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub name: String,
    pub voice: String,
    pub program: u8,
    pub percussion: bool,
    pub instrument: Option<Plugin>,
    pub mix: Mix,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for Track {
    fn default() -> Self {
        Self {
            name: "Piano".into(),
            voice: "keys".into(),
            program: 0,
            percussion: false,
            instrument: None,
            mix: Mix::default(),
            extra: Extra::new(),
        }
    }
}

impl Track {
    pub fn soundfont(&self, root: &Path) -> Option<PathBuf> {
        self.extra
            .get("soundfont")
            .and_then(Value::as_str)
            .map(|file| root.join(file))
    }

    pub fn instrument_name(&self) -> String {
        if let Some(plugin) = &self.instrument {
            if !plugin.plugin_name.is_empty() {
                return plugin.plugin_name.clone();
            }
            return plugin_label(Path::new(&plugin.path));
        }
        if let Some(font) = self
            .extra
            .get("soundfont")
            .and_then(Value::as_str)
            .and_then(|path| Path::new(path).file_stem())
            .and_then(|name| name.to_str())
        {
            return if font == "yamaha-grand-lite" {
                "Yamaha Grand".into()
            } else {
                font.into()
            };
        }
        VOICES
            .iter()
            .find(|item| item.0 == self.voice)
            .map(|item| item.1)
            .unwrap_or("Piano")
            .into()
    }
}

pub const VOICES: &[(&str, &str)] = &[
    ("keys", "Piano"),
    ("strings", "Strings"),
    ("bass", "Bass"),
    ("sub", "Sub bass"),
    ("mallet", "Mallets"),
    ("glide", "Synth"),
    ("strings_keys", "Strings + piano"),
    ("strings_mallet", "Strings + mallets"),
];

pub fn plugin_label(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    if stem.eq_ignore_ascii_case("M1") {
        "KORG M1".into()
    } else {
        stem.into_owned()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioClip {
    pub file: String,
    pub start: f64,
    pub duration: f64,
    pub source_duration: f64,
    #[serde(default)]
    pub trim_start: f64,
}

impl AudioClip {
    pub fn end(&self) -> f64 {
        self.start + self.duration
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioTrack {
    pub name: String,
    #[serde(flatten)]
    pub source: AudioClip,
    #[serde(default)]
    pub mix: Mix,
    #[serde(default)]
    pub clips: Option<Vec<AudioClip>>,
    #[serde(default)]
    pub takes: Vec<AudioClip>,
}

impl AudioTrack {
    pub fn active(&self) -> &[AudioClip] {
        self.clips
            .as_deref()
            .unwrap_or(std::slice::from_ref(&self.source))
    }
    pub fn editable(&mut self) -> &mut Vec<AudioClip> {
        self.clips.get_or_insert_with(|| vec![self.source.clone()])
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sustain {
    pub time: f64,
    pub value: u8,
    #[serde(default)]
    pub track: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Marker {
    pub time: f64,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MidiClip {
    pub track: usize,
    pub start: f64,
    pub end: f64,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    pub tracks: Vec<Track>,
    pub notes: Vec<Note>,
    pub sustain: Vec<Sustain>,
    pub chords: Vec<Marker>,
    pub midi_clips: Vec<MidiClip>,
    pub audio_tracks: Vec<AudioTrack>,
    pub master: Master,
    pub tempo: f64,
    pub meter: Option<(u8, u8)>,
    pub source_file: String,
    pub source_seconds: f64,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            title: "Untitled".into(),
            folder: String::new(),
            tracks: vec![Track::default()],
            notes: Vec::new(),
            sustain: Vec::new(),
            chords: Vec::new(),
            midi_clips: Vec::new(),
            audio_tracks: Vec::new(),
            master: Master::default(),
            tempo: 120.,
            meter: Some((4, 4)),
            source_file: String::new(),
            source_seconds: 0.,
            extra: Extra::new(),
        }
    }
}

impl Project {
    pub fn sound_signature(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        let bytes = serde_json::to_vec(&(
            &self.tracks,
            &self.notes,
            &self.sustain,
            &self.audio_tracks,
            &self.master,
            self.length(),
            self.tempo,
        ))?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read(path).with_context(|| format!("open {}", path.display()))?;
        let mut project: Self =
            serde_json::from_slice(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&raw))?;
        project.validate()?;
        project.relocate_assets_for(path);
        Ok(project)
    }

    pub(crate) fn relocate_assets_for(&mut self, path: &Path) {
        if let Some(local) = workspace_assets(path) {
            self.relocate_assets(&local);
        }
    }

    fn relocate_assets(&mut self, local: &Path) {
        relocate_asset(&mut self.source_file, local);
        for track in &mut self.tracks {
            if let Some(plugin) = track.instrument.as_mut() {
                plugin.relocate_assets(local);
            }
            if let Some(Value::String(soundfont)) = track.extra.get_mut("soundfont") {
                relocate_asset(soundfont, local);
            }
            relocate_effects(&mut track.mix.effects, local);
        }
        for track in &mut self.audio_tracks {
            relocate_asset(&mut track.source.file, local);
            for clip in track.clips.iter_mut().flatten().chain(&mut track.takes) {
                relocate_asset(&mut clip.file, local);
            }
            relocate_effects(&mut track.mix.effects, local);
        }
        relocate_effects(&mut self.master.effects, local);
        if let Some(Value::String(file)) = self
            .extra
            .get_mut("approved_mix")
            .and_then(|mix| mix.get_mut("file"))
        {
            relocate_asset(file, local);
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let parent = path.parent().context("choose a project folder")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        {
            let mut writer = BufWriter::new(file.as_file_mut());
            serde_json::to_writer_pretty(&mut writer, self)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if self.folder.chars().count() > 64 || self.folder.chars().any(char::is_control) {
            bail!("Use a folder name with up to 64 characters and no control characters.");
        }
        if self.tracks.is_empty() || self.tracks.len() > 16 {
            bail!("A project needs 1–16 MIDI tracks.");
        }
        if !(20. ..=300.).contains(&self.tempo) || self.title.trim().is_empty() {
            bail!("Invalid title or tempo.");
        }
        for n in &self.notes {
            if n.track >= self.tracks.len()
                || n.pitch > 127
                || n.velocity == 0
                || n.velocity > 127
                || n.start < 0.
                || n.end > 300.
                || n.end - n.start < 0.00199
            {
                bail!("A MIDI note is out of range.");
            }
        }
        let mut notes: Vec<_> = self.notes.iter().collect();
        notes.sort_by(|a, b| {
            (a.track, a.pitch)
                .cmp(&(b.track, b.pitch))
                .then(a.start.total_cmp(&b.start))
        });
        if notes.windows(2).any(|pair| {
            pair[0].track == pair[1].track
                && pair[0].pitch == pair[1].pitch
                && pair[0].end > pair[1].start + 1e-7
        }) {
            bail!("Two notes on the same track and pitch overlap.");
        }
        Ok(())
    }

    pub fn performance_end(&self) -> f64 {
        self.notes
            .iter()
            .map(|n| n.end)
            .chain(self.sustain.iter().map(|e| e.time))
            .chain(
                self.audio_tracks
                    .iter()
                    .flat_map(|t| t.active().iter().map(AudioClip::end)),
            )
            .fold(0., f64::max)
    }

    pub fn length(&self) -> f64 {
        self.midi_clips
            .iter()
            .map(|c| c.end)
            .fold(self.performance_end().max(self.source_seconds), f64::max)
    }

    pub fn beat(&self) -> f64 {
        60. / self.tempo
    }
    pub fn bar(&self) -> f64 {
        let (top, bottom) = self.meter.unwrap_or((4, 4));
        self.beat() * f64::from(top.max(1)) * 4. / f64::from(bottom.max(1))
    }

    pub fn regions(&self) -> Vec<MidiClip> {
        let mut clips = self.midi_clips.clone();
        let mut notes_by_track = vec![Vec::new(); self.tracks.len()];
        for note in &self.notes {
            if let Some(notes) = notes_by_track.get_mut(note.track)
                && !note.start.is_nan()
            {
                notes.push(note);
            }
        }
        for (track, notes) in notes_by_track.iter_mut().enumerate() {
            let mut occupied: Vec<_> = clips
                .iter()
                .filter(|c| c.track == track)
                .map(|c| (c.start, c.end))
                .collect();
            occupied.sort_by(|a, b| a.0.total_cmp(&b.0));
            let has_explicit = !occupied.is_empty();
            if has_explicit {
                notes.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
            }
            let mut lower = 0.;
            for (upper, next) in occupied
                .iter()
                .copied()
                .chain(std::iter::once((300.001, 300.001)))
            {
                let candidates = if has_explicit {
                    let first = notes.partition_point(|note| note.start < lower);
                    let last = notes.partition_point(|note| note.start < upper);
                    notes.get(first..last).unwrap_or_default()
                } else {
                    notes.as_slice()
                };
                let (start, end) = candidates
                    .iter()
                    .filter(|n| n.start >= lower && n.start < upper)
                    .fold((300.001_f64, 0_f64), |(a, b), n| {
                        (a.min(n.start), b.max(n.end))
                    });
                if end > start {
                    let (start, end) = if has_explicit {
                        (start, end.min(upper))
                    } else {
                        self.sustain
                            .iter()
                            .filter(|p| p.track == track)
                            .fold((start, end), |(a, b), p| (a.min(p.time), b.max(p.time)))
                    };
                    clips.push(MidiClip {
                        track,
                        start,
                        end,
                        name: self.tracks[track].name.clone(),
                    });
                }
                lower = next;
            }
        }
        clips.sort_by(|a, b| a.track.cmp(&b.track).then(a.start.total_cmp(&b.start)));
        clips
    }
}

#[derive(Clone)]
pub struct LibraryEntry {
    pub file: PathBuf,
    pub title: String,
    pub folder: String,
}

pub fn library(path: &Path) -> Vec<LibraryEntry> {
    let mut entries: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let file = entry.ok()?.path().join("project.json");
            let project = Project::load(&file).ok()?;
            Some(LibraryEntry {
                file,
                title: project.title,
                folder: project.folder,
            })
        })
        .collect();
    entries.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.file.cmp(&b.file))
    });
    entries
}

pub fn pitch_name(pitch: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(pitch % 12)],
        i16::from(pitch / 12) - 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implicit_regions_respect_explicit_clip_edges_and_track_sustain() {
        let note = |track, start, end| Note {
            start,
            end,
            pitch: 60,
            velocity: 80,
            track,
            bends: Vec::new(),
        };
        let clip = |start, end, name: &str| MidiClip {
            track: 0,
            start,
            end,
            name: name.into(),
        };
        let project = Project {
            tracks: vec![
                Track {
                    name: "Lead".into(),
                    ..Track::default()
                },
                Track {
                    name: "Keys".into(),
                    ..Track::default()
                },
            ],
            notes: vec![
                note(0, 4., 4.5),
                note(0, 2., 2.5),
                note(1, 1., 2.),
                note(0, 1., 1.5),
                Note {
                    pitch: 61,
                    ..note(0, 0.25, 1.1)
                },
            ],
            sustain: vec![
                Sustain {
                    track: 1,
                    time: 0.5,
                    value: 127,
                },
                Sustain {
                    track: 1,
                    time: 2.5,
                    value: 0,
                },
            ],
            midi_clips: vec![clip(3., 4., "Second"), clip(1., 2., "First")],
            ..Project::default()
        };
        let regions = project.regions();
        let spans = regions
            .iter()
            .map(|clip| (clip.track, clip.start, clip.end, clip.name.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            spans,
            [
                (0, 0.25, 1., "Lead"),
                (0, 1., 2., "First"),
                (0, 2., 2.5, "Lead"),
                (0, 3., 4., "Second"),
                (0, 4., 4.5, "Lead"),
                (1, 0.5, 2.5, "Keys"),
            ]
        );
    }

    #[test]
    fn load_relocates_missing_managed_preset_without_modifying_project() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("moved/.local/projects/study/project.json");
        let preset_name = "instrument.vstpreset";
        let preset = file.with_file_name(preset_name);
        let external = temp.path().join("external.vst3").display().to_string();
        let former = temp
            .path()
            .join("former/.local/projects/study")
            .join(preset_name);
        let mut project = Project::default();
        project.tracks[0].instrument = Some(Plugin {
            path: external.clone(),
            preset: former.display().to_string(),
            ..Default::default()
        });
        project.save(&file)?;
        fs::write(&preset, [])?;
        let original = fs::read(&file)?;

        let loaded = Project::load(&file)?;
        let instrument = loaded.tracks[0].instrument.as_ref().unwrap();
        assert_eq!(
            fs::canonicalize(&instrument.preset)?,
            fs::canonicalize(preset)?
        );
        assert_eq!(instrument.path, external);
        assert_eq!(fs::read(&file)?, original);
        Ok(())
    }
}
