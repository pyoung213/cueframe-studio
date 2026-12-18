//! Waveform peaks kept on disk, so reopening a project draws every waveform at once instead of
//! after each file is decoded again. A cache file sits in the project's disposable `cache/peaks`
//! folder and names the source it was made from: its size and modification time and the format
//! version. Any mismatch, or a damaged file, is ignored and rebuilt; the source is only read.

use crate::media::PEAKS_PER_SECOND;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use uuid::Uuid;

const MAGIC: &[u8; 4] = b"CFPK";
/// Bump when the peak representation changes; older files are then rebuilt.
const VERSION: u32 = 1;
const HEADER: usize = 4 + 4 + 4 + 8 + 16 + 4;

/// What a cache entry was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    size: u64,
    modified_ns: u128,
}

impl Source {
    pub fn of(path: &Path) -> Option<Self> {
        let about = std::fs::metadata(path).ok()?;
        Some(Self {
            size: about.len(),
            modified_ns: about
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos(),
        })
    }
}

fn file(project: &Path, asset: Uuid) -> PathBuf {
    project
        .join("cache")
        .join("peaks")
        .join(format!("{}.peaks", asset.simple()))
}

fn encode(source: Source, peaks: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + peaks.len() * 4);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(&PEAKS_PER_SECOND.to_le_bytes());
    bytes.extend_from_slice(&source.size.to_le_bytes());
    bytes.extend_from_slice(&source.modified_ns.to_le_bytes());
    bytes.extend_from_slice(&(peaks.len() as u32).to_le_bytes());
    for peak in peaks {
        bytes.extend_from_slice(&peak.to_le_bytes());
    }
    bytes
}

fn decode(bytes: &[u8], source: Source) -> Option<Vec<f32>> {
    let header = bytes.get(..HEADER)?;
    let u32_at = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap_or_default());
    let fits = &header[..4] == MAGIC
        && u32_at(4) == VERSION
        && u32_at(8) == PEAKS_PER_SECOND
        && u64::from_le_bytes(header[12..20].try_into().ok()?) == source.size
        && u128::from_le_bytes(header[20..36].try_into().ok()?) == source.modified_ns;
    let count = u32_at(36) as usize;
    let body = &bytes[HEADER..];
    if !fits || body.len() != count * 4 {
        return None;
    }
    body.as_chunks::<4>()
        .0
        .iter()
        .map(|b| {
            let peak = f32::from_le_bytes(*b);
            (peak.is_finite() && (0.0..=1e3).contains(&peak)).then_some(peak)
        })
        .collect()
}

/// The cached peaks for `asset`, if they were made from `media` as it is now.
pub fn load(project: &Path, asset: Uuid, media: &Path) -> Option<Vec<f32>> {
    let source = Source::of(media)?;
    decode(&std::fs::read(file(project, asset)).ok()?, source)
}

/// Writes the peaks for `asset`, replacing any older entry atomically.
pub fn store(project: &Path, asset: Uuid, media: &Path, peaks: &[f32]) -> Result<(), String> {
    let source = Source::of(media).ok_or("The media file is missing.")?;
    let path = file(project, asset);
    let failed = |e: std::io::Error| format!("Could not cache the waveform: {e}");
    std::fs::create_dir_all(path.parent().unwrap_or(project)).map_err(failed)?;
    let part = path.with_extension("part");
    std::fs::write(&part, encode(source, peaks)).map_err(failed)?;
    std::fs::rename(&part, &path).map_err(failed)
}

/// Reuses fresh cached peaks or stores the decoded ones, so the next open is instant.
pub fn remember(project: &Path, asset: Uuid, media: &Path, peaks: &[f32]) {
    if load(project, asset, media).as_deref() != Some(peaks) {
        let _ = store(project, asset, media, peaks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Pcm;

    #[test]
    fn unchanged_media_reuses_aligned_peaks_and_stale_or_corrupt_entries_rebuild() {
        let project = std::env::temp_dir().join(format!("cueframe-peaks-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&project).unwrap();
        let media = project.join("song.wav");
        std::fs::write(&media, b"original bytes").unwrap();
        let asset = Uuid::new_v4();
        let frames: Vec<[f32; 2]> = (0..48_000).map(|i| [(i as f32 / 48_000.0), 0.0]).collect();
        let peaks = Pcm::new(frames).peaks;
        assert_eq!(load(&project, asset, &media), None);

        remember(&project, asset, &media, &peaks);
        let cached = load(&project, asset, &media).unwrap();
        assert_eq!(cached, peaks, "same peaks at the same 10 ms positions");

        // A damaged entry is ignored, then rebuilt; the media is never touched.
        std::fs::write(file(&project, asset), b"CFPK garbage").unwrap();
        assert_eq!(load(&project, asset, &media), None);
        remember(&project, asset, &media, &peaks);
        assert_eq!(load(&project, asset, &media).unwrap(), peaks);
        assert_eq!(std::fs::read(&media).unwrap(), b"original bytes");

        // A changed source no longer matches.
        std::fs::write(&media, b"a different, longer file").unwrap();
        assert_eq!(load(&project, asset, &media), None);

        // An entry from another format version is stale.
        let mut old = encode(Source::of(&media).unwrap(), &peaks);
        old[4..8].copy_from_slice(&(VERSION + 1).to_le_bytes());
        assert_eq!(decode(&old, Source::of(&media).unwrap()), None);
        std::fs::remove_dir_all(project).unwrap();
    }
}
