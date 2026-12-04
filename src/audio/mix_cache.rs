use super::Stereo;
use crate::project::{Plugin, Project};
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

// Two 307-second, stereo, 48 kHz mixes require at most 225 MiB. Keep
// rendered audio independent of the instrument stem budget.
const SLOTS: usize = 2;
const TAG: &[u8] = b"partlantern-mix-v1";
static LOCKS: [Mutex<()>; SLOTS] = [const { Mutex::new(()) }; SLOTS];

pub fn render(
    root: &Path,
    project: &Project,
    rate: u32,
    produce: impl FnOnce() -> Result<Vec<Stereo>>,
) -> Result<Vec<Stereo>> {
    let Some((directory, key)) = cache_key(root, project, rate) else {
        return produce();
    };
    let slot = usize::from(key[0]) % SLOTS;
    let path = directory.join(format!("mix-{slot}.pcm"));
    let _slot = LOCKS[slot]
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(samples) = read(&path, &key, rate) {
        return Ok(samples);
    }
    let samples = produce()?;
    if let Err(error) = save(&path, &directory, &key, &samples) {
        eprintln!("Could not save the prepared mix: {error}");
    }
    Ok(samples)
}

fn cache_key(root: &Path, project: &Project, rate: u32) -> Option<(PathBuf, [u8; 32])> {
    if rate > 48_000 || std::env::var_os("PARTLANTERN_DISABLE_MIX_CACHE").is_some() {
        return None;
    }
    let plugins = project
        .tracks
        .iter()
        .filter_map(|track| track.instrument.as_ref())
        .chain(
            project
                .tracks
                .iter()
                .flat_map(|track| &track.mix.effects)
                .chain(
                    project
                        .audio_tracks
                        .iter()
                        .flat_map(|track| &track.mix.effects),
                )
                .chain(&project.master.effects)
                .filter(|effect| !effect.bypass)
                .filter_map(|effect| effect.vst.as_ref()),
        );
    let plugins: Vec<_> = plugins.collect();
    if plugins.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(TAG);
    hash.update(rate.to_le_bytes());
    hash.update(project.sound_signature().ok()?);
    let mut paths = Vec::new();
    for Plugin { path, preset, .. } in plugins {
        paths.push(root.join(path));
        if !preset.is_empty() {
            paths.push(root.join(preset));
        }
    }
    paths.extend(
        project
            .tracks
            .iter()
            .filter_map(|track| track.soundfont(root)),
    );
    paths.extend(
        project
            .audio_tracks
            .iter()
            .flat_map(|track| track.active())
            .map(|clip| root.join(&clip.file)),
    );
    paths.sort();
    paths.dedup();
    for path in paths {
        let resolved = path.canonicalize().ok()?;
        let meta = resolved.metadata().ok()?;
        hash.update(resolved.to_string_lossy().as_bytes());
        hash.update(meta.len().to_le_bytes());
        hash.update(
            meta.modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_nanos()
                .to_le_bytes(),
        );
    }
    Some((
        crate::runtime::cache_dir()?.join("mix-cache"),
        hash.finalize().into(),
    ))
}

fn read(path: &Path, key: &[u8; 32], rate: u32) -> Option<Vec<Stereo>> {
    let file = File::open(path).ok()?;
    let bytes = usize::try_from(file.metadata().ok()?.len())
        .ok()?
        .checked_sub(32)?;
    if bytes == 0 || bytes % 8 != 0 || bytes / 8 > rate as usize * 307 {
        return None;
    }
    let mut reader = BufReader::with_capacity(32768, file);
    let mut stored = [0; 32];
    reader.read_exact(&mut stored).ok()?;
    if &stored != key {
        return None;
    }
    let mut samples = Vec::with_capacity(bytes / 8);
    let mut block = [0; 32768];
    let mut remaining = bytes;
    while remaining > 0 {
        let count = remaining.min(block.len());
        reader.read_exact(&mut block[..count]).ok()?;
        samples.extend(block[..count].chunks_exact(8).map(|pair| {
            let (left, right) = pair.split_at(4);
            [
                f32::from_le_bytes(left.try_into().unwrap()),
                f32::from_le_bytes(right.try_into().unwrap()),
            ]
        }));
        remaining -= count;
    }
    Some(samples)
}

fn save(path: &Path, directory: &Path, key: &[u8; 32], samples: &[Stereo]) -> Result<()> {
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut writer = BufWriter::with_capacity(32768, temporary.as_file_mut());
        writer.write_all(key)?;
        let mut bytes = Vec::with_capacity(32768);
        for chunk in samples.chunks(4096) {
            bytes.clear();
            for sample in chunk.iter().flatten() {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            writer.write_all(&bytes)?;
        }
        writer.flush()?;
    }
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_float_mix_is_exact_and_wrong_key_is_a_miss() {
        let temp = tempfile::tempdir().unwrap();
        let slot = temp.path().join("mix-0.pcm");
        let samples = vec![[0.12345, -0.6], [-0.1, 0.89]];
        save(&slot, temp.path(), &[1; 32], &samples).unwrap();
        assert_eq!(read(&slot, &[1; 32], 48000).unwrap(), samples);
        assert!(read(&slot, &[2; 32], 48000).is_none());
        save(&slot, temp.path(), &[2; 32], &samples).unwrap();
        assert!(read(&slot, &[1; 32], 48000).is_none());
        assert_eq!(read(&slot, &[2; 32], 48000).unwrap(), samples);
    }
}
