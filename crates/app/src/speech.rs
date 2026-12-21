//! Hearing words in a recording: on-device with `cueframe-stt` once its model is installed, or
//! through the voice engine until then. Installing downloads `OpenAI`'s Whisper base model from
//! Hugging Face into Studio's data folder; a file only takes its place once it arrived whole.

use cueframe_core::align::Heard;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MODEL: &str = "whisper-base";
/// What installing downloads, for the button.
pub const DOWNLOAD_SIZE: &str = "290 MB";

/// The on-device model folder; `CUEFRAME_STT_MODEL` points elsewhere.
pub fn model_dir() -> PathBuf {
    std::env::var_os("CUEFRAME_STT_MODEL").map_or_else(
        || crate::mcp::data_dir().join("models").join(MODEL),
        PathBuf::from,
    )
}

pub fn installed() -> bool {
    cueframe_stt::missing(&model_dir()).is_empty()
}

/// The loaded model, kept between recordings; loading reads 290 MB.
static LOADED: Mutex<Option<(PathBuf, cueframe_stt::Model)>> = Mutex::new(None);

/// The words heard in the audio file at `path`, in `language` (detected when `None`). On-device
/// when installed, else through the voice engine. Setting `cancel` stops on-device work early
/// with an error; nothing is returned in part.
pub async fn heard(
    path: PathBuf,
    language: Option<String>,
    cancel: Arc<AtomicBool>,
) -> Result<Vec<Heard>, String> {
    if !installed() {
        return crate::engine::transcribe_words(path).await;
    }
    Ok(heard_words(transcript(path, language, cancel).await?))
}

async fn transcript(
    path: PathBuf,
    language: Option<String>,
    cancel: Arc<AtomicBool>,
) -> Result<cueframe_stt::Transcript, String> {
    tokio::task::spawn_blocking(move || {
        on_device(&path, &model_dir(), language.as_deref(), &cancel)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn heard_words(transcript: cueframe_stt::Transcript) -> Vec<Heard> {
    transcript
        .words
        .into_iter()
        .map(|w| Heard {
            word: w.text,
            start_us: w.start_us,
            end_us: w.end_us,
        })
        .collect()
}

/// What was said in the audio file at `path`, as plain text: on-device when installed.
pub async fn text(path: PathBuf, downloading: impl FnMut(bool)) -> Result<String, String> {
    if !installed() {
        return crate::engine::transcribe(path, downloading).await;
    }
    Ok(transcript(path, None, Arc::default()).await?.text())
}

fn on_device(
    path: &Path,
    dir: &Path,
    language: Option<&str>,
    cancel: &AtomicBool,
) -> Result<cueframe_stt::Transcript, String> {
    let pcm = crate::media::decode(path)?;
    let mono: Vec<f32> = pcm.frames.iter().map(|[l, r]| (l + r) / 2.0).collect();
    let audio = cueframe_stt::resample(&mono, crate::media::RATE);
    let dir = dir.to_path_buf();
    let mut loaded = LOADED.lock().map_err(|e| e.to_string())?;
    if loaded.as_ref().is_none_or(|(at, _)| *at != dir) {
        *loaded = Some((
            dir.clone(),
            cueframe_stt::Model::load(&dir).map_err(|e| e.to_string())?,
        ));
    }
    let Some((_, model)) = loaded.as_mut() else {
        return Err("The speech recognition model did not load.".into());
    };
    model
        .transcribe(&audio, language, &mut |_| !cancel.load(Ordering::Relaxed))
        .map_err(|e| e.to_string())
}

/// Downloads whichever model files are missing. Each arrives as `<file>.part` and is renamed
/// only when complete, so an interrupted install leaves no half file in place.
pub async fn install() -> Result<(), String> {
    let dir = model_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let client = reqwest::Client::new();
    for file in cueframe_stt::missing(&dir) {
        let partial = dir.join(format!("{file}.part"));
        let result = fetch(&client, &file, &partial).await;
        if let Err(error) = result {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("Could not download {file}: {error}"));
        }
        std::fs::rename(&partial, dir.join(&file)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

async fn fetch(client: &reqwest::Client, file: &str, to: &Path) -> Result<(), String> {
    use std::io::Write;
    let url = format!("https://huggingface.co/openai/{MODEL}/resolve/main/{file}");
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let expected = response.content_length();
    let mut out = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        out.write_all(&chunk).map_err(|e| e.to_string())?;
        received += chunk.len() as u64;
    }
    out.sync_all().map_err(|e| e.to_string())?;
    match expected {
        Some(size) if size != received => Err(format!("got {received} of {size} bytes")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs only with `CUEFRAME_STT_MODEL` set to an installed model folder (`cargo x stt-check`
    /// downloads one to `target/stt-check/whisper-base`).
    #[test]
    fn real_speech_is_heard_a_tone_is_not_and_stopping_returns_nothing() {
        let Some(dir) = std::env::var_os("CUEFRAME_STT_MODEL").map(PathBuf::from) else {
            return;
        };
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        // A person reading into a microphone, imported as compressed AAC.
        let speech = on_device(
            &fixtures.join("speech/lj-speech.m4a"),
            &dir,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(speech.language.as_deref(), Some("en"));
        assert_eq!(
            speech.text().to_lowercase(),
            "the examination and testimony of the experts enabled the commission to conclude \
             that five shots may have been fired"
        );
        assert!(
            speech
                .words
                .windows(2)
                .all(|w| w[0].start_us <= w[1].start_us)
        );
        assert!(speech.words.last().is_some_and(|w| w.end_us <= 7_600_000));
        let tone = fixtures.join("video/blue-with-tone.mp4");
        let heard = on_device(&tone, &dir, None, &AtomicBool::new(false)).unwrap();
        assert!(heard.words.is_empty(), "heard {heard:?} in a tone");
        let stopped = on_device(&tone, &dir, Some("en"), &AtomicBool::new(true));
        assert_eq!(stopped, Err("Transcription was canceled.".to_owned()));
        let unknown = on_device(&tone, &dir, Some("xx"), &AtomicBool::new(false));
        assert!(unknown.unwrap_err().contains("does not know"));
    }
}
