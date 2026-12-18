//! The voice engine: Voicebox's Python backend, started out of sight on first need and
//! stopped when the app closes. It also watches this process and exits if the app dies.

use cueframe_core::Performance;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

const PORT: &str = "17493";
const BASE: &str = "http://127.0.0.1:17493";
/// Engines that ship ready-made voices with a commercial licence.
pub const PRESET_ENGINE: &str = "qwen_custom_voice";

static CHILD: Mutex<Option<Child>> = Mutex::new(None);

fn voicebox_dir() -> PathBuf {
    std::env::var_os("CUEFRAME_VOICEBOX").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../voicebox"),
        PathBuf::from,
    )
}

fn log_path() -> PathBuf {
    std::env::temp_dir().join("cueframe-voice-engine.log")
}

async fn healthy(client: &reqwest::Client) -> bool {
    client
        .get(format!("{BASE}/health"))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

/// Uses an engine already on the port, or starts one and waits until it answers.
pub async fn start() -> Result<(), String> {
    let client = reqwest::Client::new();
    if healthy(&client).await {
        return Ok(());
    }
    spawn()?;
    for _ in 0..240 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if healthy(&client).await {
            return Ok(());
        }
        let exited = CHILD
            .lock()
            .map_err(|_| "engine lock poisoned")?
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten());
        if let Some(status) = exited {
            return Err(format!(
                "The voice engine stopped ({status}). See {}",
                log_path().display()
            ));
        }
    }
    stop();
    Err(format!(
        "The voice engine did not answer within 2 minutes. See {}",
        log_path().display()
    ))
}

fn spawn() -> Result<(), String> {
    let dir = voicebox_dir();
    let python = if cfg!(windows) {
        dir.join("backend/venv/Scripts/python.exe")
    } else {
        dir.join("backend/venv/bin/python")
    };
    if !python.exists() {
        return Err("The voice engine is not installed. Run `cargo x setup`.".into());
    }
    let log = std::fs::File::create(log_path()).map_err(|e| e.to_string())?;
    let child = Command::new(python)
        .args(["-m", "backend.server", "--port", PORT, "--data-dir", "data"])
        .args(["--parent-pid", &std::process::id().to_string()])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|e| format!("Could not start the voice engine: {e}"))?;
    *CHILD.lock().map_err(|_| "engine lock poisoned")? = Some(child);
    Ok(())
}

/// Stops the engine if this app started it.
pub fn stop() {
    if let Some(mut child) = CHILD.lock().ok().and_then(|mut c| c.take()) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub language: String,
    pub voice_type: String,
}

impl std::fmt::Display for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Preset {
    pub voice_id: String,
    pub name: String,
    pub gender: String,
    pub language: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Generation {
    pub status: String,
    pub error: Option<String>,
}

/// A speech model the engine needs before it can speak.
#[derive(Clone, Debug, PartialEq)]
pub struct MissingModel {
    pub model_name: String,
    pub display_name: String,
    pub size_mb: Option<f64>,
}

#[derive(Clone, Debug)]
pub enum GenerateError {
    Missing(MissingModel),
    Failed(String),
}

/// The engine's error text: its `detail` field, as a string or an object with a message.
fn reason(status: reqwest::StatusCode, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("detail").cloned());
    match detail {
        Some(Value::String(s)) => s,
        Some(d) => d
            .get("message")
            .and_then(Value::as_str)
            .map_or_else(|| d.to_string(), str::to_owned),
        None => format!("The voice engine answered {status}."),
    }
}

async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
    let response = request
        .send()
        .await
        .map_err(|e| format!("The voice engine is not answering: {e}"))?;
    if response.status().is_success() {
        Ok(response)
    } else {
        let status = response.status();
        Err(reason(status, &response.text().await.unwrap_or_default()))
    }
}

async fn get<T: for<'de> Deserialize<'de>>(path: &str) -> Result<T, String> {
    let response = send(reqwest::Client::new().get(format!("{BASE}{path}"))).await?;
    response.json().await.map_err(|e| e.to_string())
}

pub async fn profiles() -> Result<Vec<Profile>, String> {
    get("/profiles").await
}

pub async fn presets() -> Result<Vec<Preset>, String> {
    #[derive(Deserialize)]
    struct List {
        voices: Vec<Preset>,
    }
    Ok(get::<List>(&format!("/profiles/presets/{PRESET_ENGINE}"))
        .await?
        .voices)
}

pub async fn add_preset(preset: Preset) -> Result<Profile, String> {
    let body = json!({
        "name": preset.name,
        "language": preset.language,
        "voice_type": "preset",
        "preset_engine": PRESET_ENGINE,
        "preset_voice_id": preset.voice_id,
        "default_engine": PRESET_ENGINE,
    });
    let request = reqwest::Client::new()
        .post(format!("{BASE}/profiles"))
        .json(&body);
    send(request).await?.json().await.map_err(|e| e.to_string())
}

/// Marks the voice cannot perform, such as "cough" or "sad".
pub async fn unsupported(voice: Profile, performance: Performance) -> Result<Vec<String>, String> {
    #[derive(Deserialize)]
    struct Compiled {
        unsupported: Vec<String>,
    }
    let body =
        json!({"profile_id": voice.id, "language": voice.language, "performance": performance});
    let request = reqwest::Client::new()
        .post(format!("{BASE}/narration/compile"))
        .json(&body);
    let compiled: Compiled = send(request)
        .await?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(compiled.unsupported)
}

/// Queues the narration and returns its generation id. The take comes back clean; the
/// Narration track's tone knobs shape it in the mixer.
pub async fn generate(voice: Profile, performance: Performance) -> Result<String, GenerateError> {
    #[derive(Deserialize)]
    struct Queued {
        id: String,
    }
    let body = json!({
        "profile_id": voice.id,
        "language": voice.language,
        "performance": performance,
    });
    let response = reqwest::Client::new()
        .post(format!("{BASE}/narration/generate"))
        .json(&body)
        .send()
        .await
        .map_err(|e| GenerateError::Failed(format!("The voice engine is not answering: {e}")))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if status.is_success() {
        let queued: Queued =
            serde_json::from_str(&text).map_err(|e| GenerateError::Failed(e.to_string()))?;
        return Ok(queued.id);
    }
    let detail = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("detail").cloned());
    if status == reqwest::StatusCode::CONFLICT
        && let Some(d) = detail.filter(|d| d.get("capability").is_some())
    {
        let field = |k: &str| {
            d.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        return Err(GenerateError::Missing(MissingModel {
            model_name: field("model_name"),
            display_name: field("display_name"),
            size_mb: d.get("size_mb").and_then(Value::as_f64),
        }));
    }
    Err(GenerateError::Failed(reason(status, &text)))
}

pub async fn generation(id: String) -> Result<Generation, String> {
    get(&format!("/history/{id}")).await
}

pub async fn audio(id: String) -> Result<Vec<u8>, String> {
    let response = send(reqwest::Client::new().get(format!("{BASE}/audio/{id}"))).await?;
    Ok(response.bytes().await.map_err(|e| e.to_string())?.to_vec())
}

pub async fn download(model_name: String) -> Result<(), String> {
    let request = reqwest::Client::new()
        .post(format!("{BASE}/models/download"))
        .json(&json!({ "model_name": model_name }));
    send(request).await.map(drop)
}

/// Whether the model is on disk yet.
pub async fn downloaded(model_name: String) -> Result<bool, String> {
    #[derive(Deserialize)]
    struct Status {
        model_name: String,
        downloaded: bool,
    }
    #[derive(Deserialize)]
    struct List {
        models: Vec<Status>,
    }
    let list: List = get("/models/status").await?;
    Ok(list
        .models
        .iter()
        .any(|m| m.model_name == model_name && m.downloaded))
}

fn file_part(path: &Path) -> Result<reqwest::multipart::Part, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sample.wav")
        .to_owned();
    Ok(reqwest::multipart::Part::bytes(bytes).file_name(name))
}

/// What was said in a recording.
pub async fn transcribe(path: PathBuf) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Transcript {
        text: String,
    }
    let form = reqwest::multipart::Form::new().part("file", file_part(&path)?);
    let request = reqwest::Client::new()
        .post(format!("{BASE}/transcribe"))
        .multipart(form);
    let transcript: Transcript = send(request)
        .await?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(transcript.text.trim().to_owned())
}

/// The words heard in a recording, each with its time in the file.
pub async fn transcribe_words(path: PathBuf) -> Result<Vec<cueframe_core::align::Heard>, String> {
    #[derive(Deserialize)]
    struct Timed {
        word: String,
        start: f64,
        end: f64,
    }
    #[derive(Deserialize)]
    struct Transcript {
        #[serde(default)]
        words: Vec<Timed>,
    }
    let form = reqwest::multipart::Form::new()
        .part("file", file_part(&path)?)
        .text("model", "whisper-1")
        .text("response_format", "verbose_json")
        .text("timestamp_granularities[]", "word");
    let request = reqwest::Client::new()
        .post(format!("{BASE}/v1/audio/transcriptions"))
        .multipart(form);
    let transcript: Transcript = send(request)
        .await?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let micros = |s: f64| (s.max(0.0) * 1e6).round() as u64;
    Ok(transcript
        .words
        .into_iter()
        .map(|w| cueframe_core::align::Heard {
            word: w.word,
            start_us: micros(w.start),
            end_us: micros(w.end.max(w.start)),
        })
        .collect())
}

/// Fixes misheard words and punctuation with the hosted language model, keeping every word.
pub async fn correct(text: String) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Corrected {
        text: String,
    }
    let request = reqwest::Client::new()
        .post(format!("{BASE}/transcribe/correct"))
        .json(&json!({ "text": text }));
    let corrected: Corrected = send(request)
        .await?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(corrected.text)
}

/// Create a private audition and upload the selected sample.
pub async fn create_voice(
    name: String,
    sample: PathBuf,
    transcript: String,
) -> Result<Profile, String> {
    let file = file_part(&sample)?;
    let client = reqwest::Client::new();
    let request = client
        .post(format!("{BASE}/auditions"))
        .json(&json!({ "name": name, "language": "en", "voice_type": "cloned" }));
    let profile: Profile = send(request)
        .await?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let form = reqwest::multipart::Form::new()
        .part("file", file)
        .text("reference_text", transcript);
    let added = send(
        client
            .post(format!("{BASE}/profiles/{}/samples", profile.id))
            .multipart(form),
    )
    .await;
    if let Err(error) = added {
        let _ = discard_audition(profile.id).await;
        return Err(error);
    }
    Ok(profile)
}

pub async fn keep_audition(id: String) -> Result<Profile, String> {
    send(reqwest::Client::new().post(format!("{BASE}/auditions/{id}/keep")))
        .await?
        .json()
        .await
        .map_err(|error| error.to_string())
}

pub async fn discard_audition(id: String) -> Result<(), String> {
    send(reqwest::Client::new().delete(format!("{BASE}/auditions/{id}")))
        .await
        .map(drop)
}

pub async fn delete_voice(id: String) -> Result<(), String> {
    send(reqwest::Client::new().delete(format!("{BASE}/profiles/{id}")))
        .await
        .map(drop)
}

pub async fn rename_voice(id: String, name: String) -> Result<Profile, String> {
    send(
        reqwest::Client::new()
            .patch(format!("{BASE}/profiles/{id}/name"))
            .json(&json!({"name":name})),
    )
    .await?
    .json()
    .await
    .map_err(|error| error.to_string())
}

pub async fn cancel_generation(id: String) -> Result<(), String> {
    send(reqwest::Client::new().post(format!("{BASE}/generate/{id}/cancel")))
        .await
        .map(drop)
}

pub async fn wait_audio(id: String) -> Result<Vec<u8>, String> {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let generation = generation(id.clone()).await?;
        match generation.status.as_str() {
            "completed" => {
                return audio(id).await;
            }
            "failed" | "cancelled" | "canceled" => {
                return Err(generation
                    .error
                    .unwrap_or_else(|| "Generation stopped. Try again.".into()));
            }
            _ => {}
        }
    }
}
