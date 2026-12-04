use crate::project::{Note, Project, Sustain, Track};
use anyhow::{Context, Result, bail};
use midly::{
    Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind,
    num::{u4, u7, u15, u24, u28},
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
};

pub fn write(project: &Project, path: &Path) -> Result<()> {
    project.validate()?;
    let ticks = |time: f64| (time * project.tempo * 16.).round() as u32;
    let mut header = vec![TrackEvent {
        delta: 0.into(),
        kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(
            (60_000_000. / project.tempo).round() as u32,
        ))),
    }];
    if let Some((num, den)) = project.meter {
        header.push(TrackEvent {
            delta: 0.into(),
            kind: TrackEventKind::Meta(MetaMessage::TimeSignature(
                num,
                den.max(1).trailing_zeros() as u8,
                24,
                8,
            )),
        });
    }
    header.push(TrackEvent {
        delta: 0.into(),
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    });
    let mut smf = Smf::new(Header::new(
        Format::Parallel,
        Timing::Metrical(u15::new(960)),
    ));
    smf.tracks.push(header);
    let channels = (0..16_u8).filter(|ch| *ch != 9).collect::<Vec<_>>();
    let reserve = project.tracks.iter().filter(|t| !t.percussion).count();
    let mut track_channel = 0;
    let mut free = channels.iter().copied().skip(reserve).collect::<Vec<_>>();
    for (i, track) in project.tracks.iter().enumerate() {
        let ch = if track.percussion {
            9
        } else {
            let ch = channels[track_channel.min(14)];
            track_channel += 1;
            ch
        };
        let mut available: Vec<(u8, f64)> = Vec::new();
        let mut plain = Vec::new();
        let mut by_channel: BTreeMap<u8, Vec<&Note>> = BTreeMap::new();
        let mut notes = project
            .notes
            .iter()
            .filter(|n| n.track == i)
            .collect::<Vec<_>>();
        notes.sort_by(|a, b| a.start.total_cmp(&b.start));
        for note in notes {
            if note.bends.is_empty() {
                plain.push(note);
            } else {
                let index = available
                    .iter()
                    .position(|(_, until)| *until <= note.start + 1e-8);
                let channel = if let Some(index) = index {
                    available[index].1 = note.end;
                    available[index].0
                } else {
                    let next = free
                        .pop()
                        .context("There are more simultaneous bend voices than MIDI channels.")?;
                    available.push((next, note.end));
                    next
                };
                by_channel.entry(channel).or_default().push(note);
            }
        }
        by_channel.insert(ch, plain);
        for (channel, notes) in by_channel {
            let midi = |message| TrackEventKind::Midi {
                channel: u4::new(channel),
                message,
            };
            let mut events = vec![
                (
                    0,
                    0,
                    TrackEventKind::Meta(MetaMessage::TrackName(track.name.as_bytes())),
                ),
                (
                    0,
                    1,
                    midi(MidiMessage::ProgramChange {
                        program: u7::new(track.program),
                    }),
                ),
            ];
            if channel != ch {
                for (controller, value) in [(101, 0), (100, 0), (6, 48), (38, 0)] {
                    events.push((
                        0,
                        2,
                        midi(MidiMessage::Controller {
                            controller: u7::new(controller),
                            value: u7::new(value),
                        }),
                    ));
                }
            }
            for ped in project.sustain.iter().filter(|p| p.track == i) {
                events.push((
                    ticks(ped.time),
                    3,
                    midi(MidiMessage::Controller {
                        controller: u7::new(64),
                        value: u7::new(ped.value),
                    }),
                ));
            }
            for n in notes {
                let key = u7::new(n.pitch);
                events.push((
                    ticks(n.end),
                    4,
                    midi(MidiMessage::NoteOff { key, vel: 0.into() }),
                ));
                for (at, amount) in &n.bends {
                    let bend = midly::PitchBend::from_int(
                        (amount * 8192. / 48.).round().clamp(-8192., 8191.) as i16,
                    );
                    events.push((
                        ticks(n.start + at),
                        5,
                        midi(MidiMessage::PitchBend { bend }),
                    ));
                }
                events.push((
                    ticks(n.start),
                    6,
                    midi(MidiMessage::NoteOn {
                        key,
                        vel: u7::new(n.velocity),
                    }),
                ));
            }
            events.sort_by_key(|(tick, order, _)| (*tick, *order));
            let mut delta = 0;
            let mut render: Vec<_> = events
                .into_iter()
                .map(|(tick, _, kind)| {
                    let item = TrackEvent {
                        delta: u28::new(tick - delta),
                        kind,
                    };
                    delta = tick;
                    item
                })
                .collect();
            render.push(TrackEvent {
                delta: 0.into(),
                kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
            });
            smf.tracks.push(render);
        }
    }
    smf.write_std(File::options().write(true).create_new(true).open(path)?)?;
    Ok(())
}

pub fn read(path: &Path) -> Result<Project> {
    let bytes = fs::read(path)?;
    let smf = Smf::parse(&bytes)?;
    let Timing::Metrical(pulses) = smf.header.timing else {
        bail!("This MIDI uses SMPTE time.");
    };
    let mut tempos = vec![(0_u64, 500_000_u32)];
    let mut meter = Some((4, 4));
    for track in &smf.tracks {
        let mut tick = 0;
        for event in track {
            tick += u64::from(event.delta.as_int());
            match event.kind {
                TrackEventKind::Meta(MetaMessage::Tempo(v)) => tempos.push((tick, v.as_int())),
                TrackEventKind::Meta(MetaMessage::TimeSignature(top, division, ..))
                    if tick == 0 && division < 7 =>
                {
                    meter = Some((top, 1 << division))
                }
                _ => {}
            }
        }
    }
    tempos.sort_by_key(|x| x.0);
    let mut elapsed = 0.;
    let mut changes = Vec::new();
    for (index, &(tick, tempo)) in tempos.iter().enumerate() {
        if index > 0 {
            let (last, speed) = tempos[index - 1];
            elapsed += ((tick - last) as f64 * f64::from(speed))
                / (1_000_000. * f64::from(pulses.as_int()));
        }
        changes.push((tick, tempo, elapsed));
    }
    let time = |tick: u64| {
        let i = changes.partition_point(|(at, _, _)| *at <= tick);
        let (at, tempo, offset) = changes[i - 1];
        offset + (tick - at) as f64 * f64::from(tempo) / (1_000_000. * f64::from(pulses.as_int()))
    };
    let mut project = Project {
        title: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        tracks: Vec::new(),
        tempo: (60_000_000.
            / f64::from(
                changes[changes.partition_point(|item| item.0 == 0) - 1]
                    .1
                    .max(1),
            ))
        .clamp(20., 300.),
        meter,
        ..Project::default()
    };
    for source in &smf.tracks {
        let mut tick = 0;
        let mut names = String::new();
        let mut lane = BTreeMap::new();
        let mut program = [0; 16];
        let mut held = BTreeMap::<(u8, u8), (f64, u8)>::new();
        for event in source {
            tick += u64::from(event.delta.as_int());
            let at = time(tick);
            if at > 300. {
                bail!("This MIDI exceeds five minutes.");
            }
            if let TrackEventKind::Meta(MetaMessage::TrackName(name)) = event.kind {
                names = String::from_utf8_lossy(name).into();
            }
            let TrackEventKind::Midi { channel, message } = event.kind else {
                continue;
            };
            let channel = channel.as_int();
            if let MidiMessage::ProgramChange { program: value } = message {
                program[channel as usize] = value.as_int();
                continue;
            }
            let index = if let Some(index) = lane.get(&channel) {
                *index
            } else {
                let index = project.tracks.len();
                if index >= 16 {
                    bail!("This MIDI exceeds the 16-track project limit.");
                }
                let name = if names.is_empty() {
                    format!("MIDI {}", index + 1)
                } else {
                    names.clone()
                };
                project.tracks.push(Track {
                    name,
                    program: program[channel as usize],
                    percussion: channel == 9,
                    ..Track::default()
                });
                lane.insert(channel, index);
                index
            };
            match message {
                MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                    let pitch = key.as_int();
                    if let Some((start, velocity)) = held
                        .insert((channel, pitch), (at, vel.as_int()))
                        .filter(|(start, _)| at - start >= 0.002)
                    {
                        project.notes.push(Note {
                            start,
                            end: at,
                            pitch,
                            velocity,
                            track: index,
                            bends: Vec::new(),
                        });
                    }
                }
                MidiMessage::NoteOff { key, .. } | MidiMessage::NoteOn { key, .. } => {
                    let pitch = key.as_int();
                    if let Some((start, velocity)) = held
                        .remove(&(channel, pitch))
                        .filter(|(start, _)| at - start >= 0.002)
                    {
                        project.notes.push(Note {
                            start,
                            end: at,
                            pitch,
                            velocity,
                            track: index,
                            bends: Vec::new(),
                        });
                    }
                }
                MidiMessage::Controller { controller, value } if controller.as_int() == 64 => {
                    project.sustain.push(Sustain {
                        time: at,
                        value: value.as_int(),
                        track: index,
                    })
                }
                _ => {}
            }
        }
    }
    if project.notes.is_empty() {
        bail!("This MIDI does not contain any notes.");
    }
    project.validate()?;
    Ok(project)
}
