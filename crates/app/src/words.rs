//! Word timings for a sound asset: the recogniser's timed words, aligned to the passage's own
//! text when there is one (generated narration) or taken as the text when there is not (imported
//! speech). The result names the audio by a fingerprint of its bytes, so replacing the file makes
//! the timings stale instead of wrong.

use cueframe_core::align::{self, Alignment};
use cueframe_core::{Asset, Direction, Performance};
use std::path::{Path, PathBuf};

/// The length and FNV-1a hash of a file's bytes.
pub fn fingerprint(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let failed = |e: std::io::Error| format!("Could not read {}: {e}", path.display());
    let mut file = std::fs::File::open(path).map_err(failed)?;
    // In pieces, since footage can be larger than memory.
    let mut piece = vec![0; 1 << 20];
    let (mut length, mut hash) = (0, 0xcbf2_9ce4_8422_2325_u64);
    loop {
        let read = file.read(&mut piece).map_err(failed)?;
        if read == 0 {
            return Ok(format!("{length}-{hash:016x}"));
        }
        length += read;
        hash = piece[..read].iter().fold(hash, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
        });
    }
}

/// Fingerprints, off the UI thread, of every asset in `assets`.
pub async fn fingerprints(
    files: Vec<(uuid::Uuid, PathBuf)>,
) -> std::collections::HashMap<uuid::Uuid, String> {
    tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .filter_map(|(id, path)| fingerprint(&path).ok().map(|f| (id, f)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Times the words of `asset`'s audio against the `script` it was made from, or against what was heard when
/// there is none, listening for `language` (detected when `None`). Setting `cancel` stops it with an
/// error and no timings.
pub async fn time(
    dir: PathBuf,
    asset: Asset,
    script: Option<(Performance, Direction)>,
    language: Option<String>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Alignment, String> {
    let path = crate::store::media_path(&dir, &asset);
    let file = path.clone();
    let fingerprint = tokio::task::spawn_blocking(move || fingerprint(&file))
        .await
        .map_err(|e| e.to_string())??;
    let heard = crate::speech::heard(path, language, cancel).await?;
    if heard.is_empty() {
        return Err("No words were heard in this audio.".into());
    }
    let (text, words) = if let Some((written, direction)) = script {
        (written.plain_text(), direction.align(&written, &heard))
    } else {
        let said: Vec<_> = heard.iter().map(|h| h.word.trim()).collect();
        let text = said.join(" ");
        let words = align::align(&text, &heard);
        (text, words)
    };
    Ok(Alignment {
        text,
        fingerprint,
        words,
    })
}

/// How many words are heard, estimated and untimed.
pub fn summary(alignment: &Alignment) -> String {
    let count = |want: fn(&align::Timing) -> bool| {
        alignment.words.iter().filter(|w| want(&w.timing)).count()
    };
    let heard = count(|t| matches!(t, align::Timing::Heard { .. }));
    let estimated = count(|t| matches!(t, align::Timing::Uncertain { .. }));
    let untimed = count(|t| matches!(t, align::Timing::Unavailable));
    let mut parts = vec![format!("{heard} words timed")];
    if estimated > 0 {
        parts.push(format!("{estimated} estimated"));
    }
    if untimed > 0 {
        parts.push(format!("{untimed} untimed"));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_file_gets_a_new_fingerprint() {
        let dir = std::env::temp_dir().join(format!("cueframe-words-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("take.wav");
        std::fs::write(&file, b"first take").unwrap();
        let first = fingerprint(&file).unwrap();
        assert_eq!(fingerprint(&file).unwrap(), first);
        std::fs::write(&file, b"second take").unwrap();
        assert_ne!(fingerprint(&file).unwrap(), first);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
