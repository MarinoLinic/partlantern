//! Written parts and musical time shared by both score export paths.
use crate::project::{Note, Project};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

pub const DIVISIONS: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Clef {
    Treble,
    Alto,
    Bass,
    Percussion,
}

impl Clef {
    pub fn reference(self) -> i32 {
        match self {
            Self::Treble | Self::Percussion => 4 * 7 + 2, // E4
            Self::Alto => 3 * 7 + 3,                      // F3
            Self::Bass => 2 * 7 + 4,                      // G2
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Part {
    pub name: String,
    pub short_name: String,
    pub tracks: Vec<usize>,
    pub clefs: Vec<Clef>,
    pub written_octave: i32,
    pub octave_shift: i32,
    pub strings: bool,
    pub program: u8,
}

#[derive(Debug, Serialize)]
pub struct Bar {
    pub start: f64,
    pub end: f64,
    pub tick: i32,
    pub units: i32,
    pub meter: (u8, u8),
}

#[derive(Debug, Serialize)]
pub struct WrittenNote {
    pub part: usize,
    pub staff: usize,
    pub pitch: i32,
    pub start: f64,
    pub end: f64,
    pub tick: i32,
    pub end_tick: i32,
    pub plucked: bool,
    pub staccato: bool,
}

#[derive(Debug, Deserialize)]
struct StaffOverride {
    track: usize,
    pitch: u8,
    start: f64,
    staff: usize,
}

#[derive(Debug, Serialize)]
pub struct Layout {
    pub parts: Vec<Part>,
    pub bars: Vec<Bar>,
    pub notes: Vec<WrittenNote>,
    pub fifths: i32,
    #[serde(skip)]
    beat_map: Vec<(f64, f64)>,
    #[serde(skip)]
    offset: f64,
}

fn valued<T: serde::de::DeserializeOwned + Default>(project: &Project, key: &str) -> T {
    project
        .extra
        .get(key)
        .and_then(|value| T::deserialize(value).ok())
        .unwrap_or_default()
}

fn articulation(name: &str) -> Option<&str> {
    name.trim()
        .strip_suffix(" pizzicato")
        .or_else(|| name.trim().strip_suffix(" pizz."))
}

fn meter_valid((beats, unit): (u8, u8)) -> bool {
    beats > 0 && matches!(unit, 1 | 2 | 4 | 8 | 16)
}

impl Layout {
    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        let mut writer = BufWriter::new(File::create_new(path)?);
        serde_json::to_writer(&mut writer, self)?;
        writer.flush()?;
        Ok(())
    }

    pub fn new(project: &Project, notes: &[&Note]) -> Self {
        let written: Vec<_> = notes.iter().flat_map(|note| landing_notes(note)).collect();
        let notes = &written;
        let mut pitches = vec![Vec::new(); project.tracks.len()];
        for note in notes {
            pitches[note.track].push(note.pitch);
        }
        let mut parts: Vec<Part> = Vec::new();
        let octaves: BTreeMap<usize, i32> = valued::<Vec<_>>(project, "score_octave_shifts")
            .into_iter()
            .filter(|(_, octave)| matches!(octave, -1 | 1))
            .collect();
        let mut track_to_part = vec![None; project.tracks.len()];
        let mut plucked = vec![false; project.tracks.len()];
        for (index, track) in project.tracks.iter().enumerate() {
            let name = track.name.trim();
            let base = articulation(&name.to_lowercase()).map(str::to_owned);
            let owner = base.as_ref().and_then(|base| {
                project.tracks.iter().position(|candidate| {
                    candidate.name.trim().eq_ignore_ascii_case(base) && !candidate.percussion
                })
            });
            if owner.is_some() || track.percussion {
                plucked[index] = owner.is_some();
            }
            if owner.is_some()
                || pitches[index].is_empty()
                    && !project.tracks.iter().any(|other| {
                        articulation(&other.name.to_lowercase())
                            .is_some_and(|base| base.eq_ignore_ascii_case(name))
                    })
            {
                continue;
            }
            let lower = name.to_lowercase();
            let median = {
                pitches[index].sort_unstable();
                pitches[index]
                    .get(pitches[index].len() / 2)
                    .copied()
                    .unwrap_or(60)
            };
            let (short_name, clef, octave, strings) = if track.percussion {
                (name.to_owned(), Clef::Percussion, 0, false)
            } else if lower.contains("contrabass")
                || lower.contains("double bass")
                || track.program == 43
            {
                ("Cb.".into(), Clef::Bass, 12, true)
            } else if lower.contains("cello") || track.program == 42 {
                ("Vc.".into(), Clef::Bass, 0, true)
            } else if lower.contains("viola") || track.program == 41 {
                ("Vla.".into(), Clef::Alto, 0, true)
            } else if lower.contains("violin") || track.program == 40 {
                (name.replace("Violin", "Vln."), Clef::Treble, 0, true)
            } else {
                (
                    name.to_owned(),
                    if median < 54 {
                        Clef::Bass
                    } else {
                        Clef::Treble
                    },
                    0,
                    false,
                )
            };
            let wide_keys = track.program == 0
                && track.voice == "keys"
                && pitches[index].first().is_some_and(|pitch| *pitch < 55)
                && pitches[index].last().is_some_and(|pitch| *pitch >= 64);
            let clefs = if !track.percussion && (lower.contains("piano") || wide_keys) {
                vec![Clef::Treble, Clef::Bass]
            } else {
                vec![clef]
            };
            track_to_part[index] = Some(parts.len());
            let octave_shift = octaves.get(&index).copied().unwrap_or(0);
            parts.push(Part {
                name: name.to_owned(),
                short_name,
                tracks: vec![index],
                clefs,
                written_octave: octave,
                octave_shift,
                strings,
                program: track.program,
            });
        }
        for (index, track) in project
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, _)| plucked[*i])
        {
            let lower = track.name.to_lowercase();
            let base = articulation(&lower).unwrap();
            if let Some(part) = parts
                .iter()
                .position(|part| part.name.eq_ignore_ascii_case(base))
            {
                track_to_part[index] = Some(part);
                parts[part].tracks.push(index);
            }
        }

        let default_meter = project
            .meter
            .filter(|value| meter_valid(*value))
            .unwrap_or((4, 4));
        let changes: Vec<(usize, u8, u8)> = valued(project, "score_meters");
        let changes: BTreeMap<_, _> = changes
            .into_iter()
            .filter(|(number, n, d)| *number > 0 && meter_valid((*n, *d)))
            .map(|(number, n, d)| (number, (n, d)))
            .collect();
        let barlines: Vec<f64> = valued(project, "score_barlines");
        let barlines = if barlines.first() == Some(&0.)
            && barlines.last().is_some_and(|end| *end <= 300.001)
            && barlines.windows(2).all(|pair| pair[1] - pair[0] > 0.05)
        {
            barlines
        } else {
            Vec::new()
        };
        let mut bars = Vec::new();
        let mut meter = default_meter;
        let mut start = 0.;
        let mut tick = 0;
        let stop = notes.iter().map(|note| note.end).fold(0., f64::max);
        while bars.is_empty() || bars.len() + 1 < barlines.len() || start < stop - 0.001 {
            let number = bars.len() + 1;
            if let Some(next) = changes.get(&number) {
                meter = *next;
            }
            let units = i32::from(meter.0) * DIVISIONS * 4 / i32::from(meter.1);
            let end = barlines
                .get(number)
                .copied()
                .unwrap_or(start + units as f64 * project.beat() / f64::from(DIVISIONS));
            bars.push(Bar {
                start,
                end,
                tick,
                units,
                meter,
            });
            start = end;
            tick += units;
        }
        let beat_map: Vec<(f64, f64)> = valued(project, "score_beat_map");
        let beat_map = if beat_map.len() >= 2
            && beat_map[0] == (0., 0.)
            && beat_map
                .windows(2)
                .all(|pair| pair[1].0 > pair[0].0 && pair[1].1 > pair[0].1)
        {
            beat_map
        } else {
            Vec::new()
        };
        let overrides: Vec<StaffOverride> = valued(project, "score_staff_overrides");
        let overrides: BTreeMap<_, _> = overrides
            .into_iter()
            .filter(|item| item.staff < 2)
            .map(|item| ((item.track, item.pitch, micros(item.start)), item.staff))
            .collect();
        let durations: Vec<(usize, u8, f64, i32)> = valued(project, "score_duration_overrides");
        let durations: BTreeMap<_, _> = durations
            .into_iter()
            .filter(|(_, _, _, length)| (1..=32).contains(length))
            .map(|(track, pitch, onset, length)| ((track, pitch, micros(onset)), length))
            .collect();
        let fifths = valued::<i32>(project, "score_fifths").clamp(-7, 7);
        let offset = valued::<f64>(project, "score_grid_offset").clamp(0., 1.);
        let mut layout = Self {
            parts,
            bars,
            notes: Vec::new(),
            fifths,
            beat_map,
            offset,
        };
        layout.notes = notes
            .iter()
            .filter_map(|note| {
                let part = track_to_part[note.track]?;
                let spec = &layout.parts[part];
                let staff = if spec.clefs.len() == 2 {
                    overrides
                        .get(&(note.track, note.pitch, micros(note.start)))
                        .copied()
                        .unwrap_or(usize::from(note.pitch < 60))
                } else {
                    0
                };
                let final_tick = tick;
                let tick = (layout.position(note.start).round() as i32).clamp(0, final_tick - 1);
                let performed_end =
                    (layout.position(note.end).round() as i32).clamp(tick + 1, final_tick);
                let written = durations.get(&(note.track, note.pitch, micros(note.start)));
                let end_tick =
                    written.map_or(performed_end, |length| (tick + length).min(final_tick));
                Some(WrittenNote {
                    part,
                    staff,
                    pitch: i32::from(note.pitch) + spec.written_octave - spec.octave_shift * 12,
                    start: note.start,
                    end: note.end,
                    tick,
                    end_tick,
                    plucked: plucked[note.track],
                    staccato: written.is_some() && end_tick > performed_end + 1,
                })
            })
            .collect();
        layout
            .notes
            .sort_by_key(|note| (note.part, note.staff, note.tick, note.pitch));
        layout
    }

    pub fn position(&self, time: f64) -> f64 {
        let time = (time - self.offset).max(0.);
        let anchor = self.beat_map.partition_point(|point| point.0 <= time);
        if (1..self.beat_map.len()).contains(&anchor) {
            let (start, beat) = self.beat_map[anchor - 1];
            let (end, next) = self.beat_map[anchor];
            return (beat + (time - start) / (end - start) * (next - beat)) * f64::from(DIVISIONS);
        }
        let index = self
            .bars
            .partition_point(|bar| bar.start <= time)
            .saturating_sub(1);
        let bar = &self.bars[index];
        f64::from(bar.tick) + (time - bar.start) / (bar.end - bar.start) * f64::from(bar.units)
    }
}

fn micros(seconds: f64) -> i64 {
    (seconds * 1_000_000.).round() as i64
}

fn landing_notes(note: &Note) -> Vec<Note> {
    let Some(&(_, final_pitch)) = note.bends.last() else {
        return vec![note.clone()];
    };
    let end = (note.end - note.start, final_pitch);
    let mut landings = Vec::new();
    for (&(start, pitch), &(stop, next)) in note
        .bends
        .iter()
        .zip(note.bends.iter().skip(1).chain(std::iter::once(&end)))
    {
        let key = i32::from(note.pitch) + pitch.round() as i32;
        if stop - start >= 0.13 && (pitch - next).abs() < 0.035 && (0..=127).contains(&key) {
            landings.push(Note {
                pitch: key as u8,
                start: note.start + start,
                end: note.start + stop,
                bends: Vec::new(),
                ..note.clone()
            });
        }
    }
    if landings.is_empty() {
        vec![note.clone()]
    } else {
        landings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Track;
    use serde_json::json;

    #[test]
    fn written_parts_keep_the_piano_grand_staff_and_fold_string_articulations() {
        let mut project = Project {
            tracks: [
                "Piano",
                "Violin 2",
                "Viola",
                "Contrabass",
                "Violin 2 pizzicato",
            ]
            .iter()
            .map(|name| Track {
                name: name.to_string(),
                ..Track::default()
            })
            .collect(),
            ..Project::default()
        };
        project.notes = [(0, 42), (0, 75), (1, 68), (2, 60), (3, 35), (4, 69)]
            .into_iter()
            .map(|(track, pitch)| Note {
                start: 0.,
                end: 2.1,
                pitch,
                velocity: 80,
                track,
                bends: vec![],
            })
            .collect();
        project
            .extra
            .insert("score_meters".into(), json!([[2, 2, 4]]));
        project
            .extra
            .insert("score_barlines".into(), json!([0., 2., 3.1]));
        let layout = Layout::new(&project, &project.notes.iter().collect::<Vec<_>>());
        assert_eq!(layout.parts.len(), 4);
        assert_eq!(layout.parts[0].clefs, [Clef::Treble, Clef::Bass]);
        assert_eq!(layout.parts[1].tracks, [1, 4]);
        assert_eq!(layout.parts[2].clefs, [Clef::Alto]);
        assert_eq!(layout.notes.iter().filter(|n| n.plucked).count(), 1);
        assert!(layout.notes.iter().any(|n| n.staff == 1 && n.pitch == 42));
        assert!(layout.notes.iter().any(|n| n.part == 3 && n.pitch == 47));
        assert_eq!(layout.bars[1].meter, (2, 4));
        assert_eq!(layout.position(3.1), 24.);
    }
}
