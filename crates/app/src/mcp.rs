//! Agents reach the running Studio through MCP. Studio listens on a random localhost port and
//! writes the port and a fresh token to a file only this user can read; the `cueframe mcp`
//! adapter, started by the MCP client, reads that file, proves it has the token and then pipes
//! MCP JSON-RPC lines both ways. Tools run on the UI thread against the one session, so agents
//! and the editor never disagree about the project.
//!
//! An agent first calls `connect`, which returns a handle bound to the open project. Every other
//! tool takes that handle. Closing the connection or opening another project invalidates it.

use crate::session::Session;
use iced::futures::{SinkExt, Stream};
pub use inspect::View;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;
use uuid::Uuid;
pub use work::{Output, Start};

mod ask;
mod edit;
#[cfg(test)]
mod exercise;
mod inspect;
mod look;
mod retakes;
mod work;
pub use retakes::RenderedSentence;

const PROTOCOL: &str = "2025-06-18";
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// What the listener hands to the UI thread.
#[derive(Clone, Debug)]
pub enum Event {
    Request {
        connection: u64,
        message: Value,
        reply: mpsc::Sender<Option<Value>>,
    },
    Closed(u64),
    Failed(String),
}

/// Where Studio announces its MCP port and token. `CUEFRAME_MCP_FILE` overrides it; the
/// `cueframe` adapter looks in the same place.
pub fn connection_file() -> PathBuf {
    if let Some(file) = std::env::var_os("CUEFRAME_MCP_FILE") {
        return PathBuf::from(file);
    }
    data_dir().join("mcp.json")
}

/// Where Studio keeps its own files outside projects: the connection file and on-device models.
pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Cueframe Studio")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map_or(home, PathBuf::from)
            .join("Cueframe Studio")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map_or_else(|| home.join(".config"), PathBuf::from)
            .join("cueframe-studio")
    }
}

fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

/// Removes the connection file when Studio quits, so adapters fail fast instead of hanging, unless
/// another Studio wrote it.
pub fn forget() {
    forget_at(&connection_file());
}

fn forget_at(path: &std::path::Path) {
    let ours = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|file| file["pid"].as_u64() == Some(u64::from(std::process::id())));
    if ours {
        let _ = std::fs::remove_file(path);
    }
}

/// Only a refused connection establishes that the recorded listener is gone.
fn served_elsewhere(path: &std::path::Path) -> Option<u64> {
    connection_owner(path, |address| {
        TcpStream::connect_timeout(&address, std::time::Duration::from_millis(300)).map(drop)
    })
}

fn connection_owner(
    path: &std::path::Path,
    probe: impl FnOnce(std::net::SocketAddr) -> std::io::Result<()>,
) -> Option<u64> {
    let file: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let pid = file["pid"].as_u64()?;
    let port = u16::try_from(file["port"].as_u64()?).ok()?;
    if pid == u64::from(std::process::id()) {
        return None;
    }
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    match probe(address) {
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => None,
        _ => Some(pid),
    }
}

/// Listens for adapters for as long as Studio runs.
pub fn listen() -> impl Stream<Item = Event> {
    iced::stream::channel(32, async |mut sender| {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        if let Some(pid) = served_elsewhere(&connection_file()) {
            let _ = sender
                .send(Event::Failed(format!(
                    "Another Studio session (process {pid}) may still own the agent connection. Check that session and local network access, then reopen Studio."
                )))
                .await;
            return std::future::pending::<()>().await;
        }
        let started = TcpListener::bind("127.0.0.1:0").and_then(|listener| {
            let port = listener.local_addr()?.port();
            let file = json!({ "port": port, "token": token, "pid": std::process::id() });
            write_private(&connection_file(), file.to_string().as_bytes())?;
            Ok(listener)
        });
        match started {
            Ok(listener) => {
                let events = sender.clone();
                std::thread::spawn(move || accept(&listener, &token, &events));
            }
            Err(error) => {
                let _ = sender
                    .send(Event::Failed(format!("Agents cannot connect: {error}")))
                    .await;
            }
        }
        std::future::pending::<()>().await;
    })
}

fn accept(
    listener: &TcpListener,
    token: &str,
    events: &iced::futures::channel::mpsc::Sender<Event>,
) {
    for (connection, stream) in (1_u64..).zip(listener.incoming()) {
        let Ok(stream) = stream else { continue };
        let (token, events) = (token.to_owned(), events.clone());
        std::thread::spawn(move || {
            serve(connection, stream, &token, events.clone());
            let _ =
                iced::futures::executor::block_on(events.clone().send(Event::Closed(connection)));
        });
    }
}

fn serve(
    connection: u64,
    stream: TcpStream,
    token: &str,
    mut events: iced::futures::channel::mpsc::Sender<Event>,
) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut lines = BufReader::new(stream).lines();
    let hello: Option<Value> = lines
        .next()
        .and_then(Result::ok)
        .and_then(|line| serde_json::from_str(&line).ok());
    if hello.as_ref().and_then(|h| h["token"].as_str()) != Some(token) {
        let _ = writeln!(writer, "{}", json!({ "ok": false }));
        return;
    }
    if writeln!(writer, "{}", json!({ "ok": true })).is_err() {
        return;
    }
    for line in lines {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => {
                let (reply, answer) = mpsc::channel();
                let request = Event::Request {
                    connection,
                    message,
                    reply,
                };
                if iced::futures::executor::block_on(events.send(request)).is_err() {
                    return;
                }
                answer.recv_timeout(REPLY_TIMEOUT).unwrap_or_else(|_| {
                    Some(error(
                        Value::Null,
                        -32603,
                        "Cueframe Studio did not answer.",
                    ))
                })
            }
            Err(e) => Some(error(Value::Null, -32700, &format!("Not JSON: {e}"))),
        };
        if let Some(reply) = reply
            && writeln!(writer, "{reply}").is_err()
        {
            return;
        }
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A handle an agent got from `connect`: valid for one connection and one opened project.
struct Handle {
    connection: u64,
    project: Uuid,
    opened: u64,
}

/// Agent connections and their handles. Lives on the UI thread beside the session.
#[derive(Default)]
pub struct Agents {
    handles: HashMap<Uuid, Handle>,
    jobs: crate::jobs::Jobs,
    starts: Vec<Start>,
    retakes: Vec<retakes::Request>,
    /// The person's palette request waiting for an agent.
    requests: Vec<ask::Request>,
    answers: Vec<(String, ask::Answer)>,
}

pub use ask::Answer;

/// A tool failure, reported to the agent as an error result it can act on.
#[derive(Debug)]
struct ToolError(String);

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

fn tools() -> Value {
    let handle = json!({
        "type": "object",
        "properties": { "handle": { "type": "string", "description": "From connect." } },
        "required": ["handle"],
        "additionalProperties": false
    });
    let mut tools = vec![
        json!({
            "name": "connect",
            "description": "Start working with the project open in Cueframe Studio. Returns a handle for every other tool, the project's ID and title, and its current revision. Pass project_id to make sure you are editing the project you expect.",
            "inputSchema": {
                "type": "object",
                "properties": { "project_id": { "type": "string", "description": "Fail unless this project is the one open." } },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_revision",
            "description": "The open project's current revision. Every change, undo and redo makes a new one.",
            "inputSchema": handle
        }),
    ];
    tools.extend(inspect::tools(&handle));
    tools.extend(edit::tools(&handle));
    tools.extend(work::tools(&handle));
    tools.extend(retakes::tools(&handle));
    tools.extend(look::tools(&handle));
    tools.extend(ask::tools(&handle));
    Value::Array(tools)
}

impl Agents {
    pub fn closed(&mut self, connection: u64) {
        self.handles.retain(|_, h| h.connection != connection);
    }

    /// Answers one JSON-RPC message, or nothing for a notification.
    pub fn respond(
        &mut self,
        connection: u64,
        message: &Value,
        session: &mut Session,
        view: &View,
    ) -> Option<Value> {
        let id = message.get("id").cloned()?;
        let method = message["method"].as_str().unwrap_or_default();
        let result = match method {
            "initialize" => json!({
                "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "cueframe-studio", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Call connect first. It returns a handle bound to the project open in Cueframe Studio; pass it to every other tool. The person may also ask you for edits from Studio's command palette: get_requests lists them; make the change in a draft and answer_request with it, or with a question if the request is unclear. If a tool says the handle is no longer valid, the person opened another project or your connection restarted: call connect again and re-read before editing."
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let name = message["params"]["name"].as_str().unwrap_or_default();
                let arguments = &message["params"]["arguments"];
                match self.call(connection, name, arguments, session, view) {
                    Ok(mut value) => {
                        // Pictures travel as MCP image content, not inside the JSON.
                        let images = value
                            .as_object_mut()
                            .and_then(|o| o.remove("_images"))
                            .and_then(|v| v.as_array().cloned())
                            .unwrap_or_default();
                        let mut content =
                            vec![json!({ "type": "text", "text": value.to_string() })];
                        content.extend(images.into_iter().map(|image| {
                            json!({ "type": "image", "data": image["data"], "mimeType": image["mimeType"] })
                        }));
                        json!({
                            "content": content,
                            "structuredContent": value,
                            "isError": false
                        })
                    }
                    Err(ToolError(message)) => json!({
                        "content": [{ "type": "text", "text": message }],
                        "isError": true
                    }),
                }
            }
            other => return Some(error(id, -32601, &format!("No method {other}."))),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn call(
        &mut self,
        connection: u64,
        name: &str,
        arguments: &Value,
        session: &mut Session,
        view: &View,
    ) -> Result<Value, ToolError> {
        let project = session.project();
        match name {
            "connect" => {
                if let Some(expected) = arguments["project_id"].as_str()
                    && expected != project.id.to_string()
                {
                    return Err(format!(
                        "Studio has \"{}\" ({}) open, not {expected}.",
                        project.title, project.id
                    )
                    .into());
                }
                let handle = Uuid::new_v4();
                self.handles.insert(
                    handle,
                    Handle {
                        connection,
                        project: project.id,
                        opened: session.opened(),
                    },
                );
                Ok(json!({
                    "handle": handle,
                    "project": { "id": project.id, "title": project.title },
                    "revision": session.revision(),
                    "access": session.access().to_string(),
                }))
            }
            "get_revision" => {
                self.check(connection, arguments, session)?;
                Ok(json!({
                    "revision": session.revision(),
                    "project_id": project.id,
                    "access": session.access().to_string(),
                }))
            }
            other => {
                self.check(connection, arguments, session)?;
                if other == "get_timed_words" {
                    return retakes::words(arguments, session);
                }
                if other == "retake_sentence" {
                    return self.retake(arguments, session);
                }
                if let Some(answer) = inspect::call(other, arguments, session, view) {
                    return answer;
                }
                if let Some(answer) = look::call(other, arguments, session, view) {
                    return answer;
                }
                if let Some(answer) = self.job_tool(other, arguments, session, view) {
                    return answer;
                }
                if let Some(answer) = self.request_tool(other, arguments, session) {
                    return answer;
                }
                edit::call(other, arguments, session, view).unwrap_or_else(|| {
                    Err(
                        format!("No tool {other}. Call tools/list to see what is available.")
                            .into(),
                    )
                })
            }
        }
    }

    fn check(
        &self,
        connection: u64,
        arguments: &Value,
        session: &Session,
    ) -> Result<(), ToolError> {
        let stale = || {
            ToolError(
                "This handle is no longer valid: the connection restarted or another project was opened. Call connect again."
                    .into(),
            )
        };
        let id = arguments["handle"]
            .as_str()
            .and_then(|h| Uuid::parse_str(h).ok())
            .ok_or_else(|| ToolError("Pass the handle that connect returned.".into()))?;
        let handle = self.handles.get(&id).ok_or_else(stale)?;
        if handle.connection != connection
            || handle.project != session.project().id
            || handle.opened != session.opened()
        {
            return Err(stale());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::Project;

    #[test]
    fn a_second_studio_leaves_a_running_ones_connection_file_alone() {
        use std::io::ErrorKind;
        let path = std::env::temp_dir().join(format!("cueframe-mcp-{}.json", Uuid::new_v4()));
        let running = match TcpListener::bind("127.0.0.1:0") {
            Ok(listener) => Some(listener),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => None,
            Err(error) => panic!("{error}"),
        };
        let port = running
            .as_ref()
            .map_or(43210, |listener| listener.local_addr().unwrap().port());
        let other = json!({ "port": port, "token": "t", "pid": 1 });
        std::fs::write(&path, other.to_string()).unwrap();
        // Another Studio answers: this one must not take over the file, nor remove it on quit.
        assert_eq!(
            connection_owner(&path, |address| {
                assert_eq!(address, std::net::SocketAddr::from(([127, 0, 0, 1], port)));
                Ok(())
            }),
            Some(1)
        );
        for kind in [ErrorKind::PermissionDenied, ErrorKind::TimedOut] {
            assert_eq!(connection_owner(&path, |_| Err(kind.into())), Some(1));
        }
        if running.is_some() {
            assert_eq!(served_elsewhere(&path), Some(1));
        }
        forget_at(&path);
        assert!(path.exists());
        // Once that Studio is gone its file is stale and may be replaced.
        if let Some(listener) = running {
            drop(listener);
            // A program another test is starting holds a copy of every open socket until it runs.
            let started = std::time::Instant::now();
            while served_elsewhere(&path).is_some() {
                assert!(started.elapsed() < Duration::from_secs(20), "still served");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert_eq!(
            connection_owner(&path, |_| Err(ErrorKind::ConnectionRefused.into())),
            None
        );
        // A file this Studio wrote is removed when it quits.
        let ours = json!({ "port": port, "token": "t", "pid": std::process::id() });
        std::fs::write(&path, ours.to_string()).unwrap();
        assert_eq!(served_elsewhere(&path), None);
        forget_at(&path);
        assert!(!path.exists());
    }

    fn view() -> View {
        View::default()
    }

    pub(super) fn call(
        agents: &mut Agents,
        connection: u64,
        session: &mut Session,
        name: &str,
        args: Value,
    ) -> Value {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": args } });
        agents
            .respond(connection, &message, session, &view())
            .unwrap()["result"]
            .clone()
    }

    #[test]
    fn a_client_lists_tools_and_reads_the_revision_through_a_handle() {
        let mut session = Session::in_memory(Project::new("Agents"));
        let mut agents = Agents::default();
        let init = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": { "protocolVersion": PROTOCOL } });
        let answer = agents.respond(1, &init, &mut session, &view()).unwrap();
        assert_eq!(answer["result"]["capabilities"]["tools"], json!({}));
        let listed = agents
            .respond(
                1,
                &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
                &mut session,
                &view(),
            )
            .unwrap();
        assert!(listed["result"]["tools"].as_array().unwrap().len() >= 2);
        assert!(
            agents
                .respond(
                    1,
                    &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                    &mut session,
                    &view()
                )
                .is_none()
        );

        let connected = call(&mut agents, 1, &mut session, "connect", json!({}));
        let handle = connected["structuredContent"]["handle"].clone();
        let revision = call(
            &mut agents,
            1,
            &mut session,
            "get_revision",
            json!({ "handle": handle }),
        );
        assert_eq!(
            revision["structuredContent"]["revision"],
            json!(session.revision())
        );
    }

    #[test]
    fn closing_or_switching_projects_invalidates_handles() {
        let mut session = Session::in_memory(Project::new("First"));
        let mut agents = Agents::default();
        let handle = call(&mut agents, 1, &mut session, "connect", json!({}))["structuredContent"]
            ["handle"]
            .clone();
        // Another connection cannot borrow it.
        assert_eq!(
            call(
                &mut agents,
                2,
                &mut session,
                "get_revision",
                json!({ "handle": handle })
            )["isError"],
            json!(true)
        );

        session.open(PathBuf::new(), Project::new("Second"));
        let after_switch = call(
            &mut agents,
            1,
            &mut session,
            "get_revision",
            json!({ "handle": handle }),
        );
        assert_eq!(after_switch["isError"], json!(true));

        let fresh =
            call(&mut agents, 1, &mut session, "connect", json!({}))["structuredContent"]["handle"]
                .clone();
        agents.closed(1);
        assert_eq!(
            call(
                &mut agents,
                1,
                &mut session,
                "get_revision",
                json!({ "handle": fresh })
            )["isError"],
            json!(true)
        );
        let text = serde_json::to_string(&after_switch).unwrap();
        assert!(!text.contains("token") && !text.contains('/'));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_client_fetches_a_real_draft_preview_and_only_edit_publishes_exports() {
        use crate::session::Access;
        use cueframe_core::{Asset, AssetKind, Clip, Media};
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(format!("cueframe-mcp-render-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/video/vfr-red-green.mp4");
        std::fs::copy(&fixture, dir.join("media").join("v.mp4")).unwrap();
        let mut project = Project::new("Renders");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Video,
                file: "v.mp4".into(),
                duration_us: Some(1_000_000),
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        project
            .insert_clip(track, Media::Video, Clip::new(asset, 0, 0, 1_000_000))
            .unwrap();
        let mut session = Session::new(dir.clone(), project);
        let videos = HashMap::from([(asset, Arc::new(crate::video::probe(&fixture).unwrap()))]);
        let audio = crate::mixer::Audio::new();
        let mut agents = Agents::default();
        let handle = call(&mut agents, 1, &mut session, "connect", json!({}))["structuredContent"]
            ["handle"]
            .clone();
        let tool = |agents: &mut Agents, session: &mut Session, name: &str, extra: Value| {
            let mut args = json!({ "handle": handle });
            for (key, value) in extra.as_object().unwrap() {
                args[key] = value.clone();
            }
            call(agents, 1, session, name, args)
        };
        let finish = |agents: &mut Agents, session: &mut Session| {
            for start in agents.take_starts() {
                let job = start.job;
                let rendered = start.run(session.project(), &dir, &videos, &audio);
                agents.publish(job, rendered, session);
            }
        };

        let draft = tool(&mut agents, &mut session, "create_draft", json!({}))["structuredContent"]
            ["draft"]
            .clone();
        session.set_access(Access::Review);
        // Review may look at a draft but may not publish, and no tool takes a destination.
        let preview = tool(
            &mut agents,
            &mut session,
            "render_preview",
            json!({ "start_us": 250_000, "end_us": 750_000, "draft": draft, "width": 64 }),
        );
        assert_eq!(preview["isError"], json!(false), "{preview}");
        let job = preview["structuredContent"]["job"].clone();
        let refused = tool(&mut agents, &mut session, "export_video", json!({}));
        assert_eq!(refused["isError"], json!(true));
        let elsewhere = tool(
            &mut agents,
            &mut session,
            "render_preview",
            json!({ "start_us": 0, "end_us": 1, "path": "/tmp/out.webm" }),
        );
        assert_eq!(elsewhere["isError"], json!(true));
        let unknown = tool(
            &mut agents,
            &mut session,
            "render_preview",
            json!({ "start_us": 0, "end_us": 1, "draft": Uuid::new_v4() }),
        );
        assert_eq!(unknown["isError"], json!(true));
        finish(&mut agents, &mut session);
        let fetched = tool(
            &mut agents,
            &mut session,
            "fetch_render",
            json!({ "job": job }),
        );
        let fetched = &fetched["structuredContent"];
        assert!(fetched["mime"].is_string(), "{fetched}");
        assert_eq!(fetched["mime"], "video/webm");
        assert!(
            fetched["file"]
                .as_str()
                .unwrap()
                .starts_with("cache/previews/")
        );
        // WebM files open with the EBML magic 1A 45 DF A3.
        assert!(fetched["base64"].as_str().unwrap().starts_with("GkXfo"));

        // Edit may publish a final export into exports/.
        session.set_access(Access::Edit);
        let export = tool(
            &mut agents,
            &mut session,
            "export_video",
            json!({ "key": "final" }),
        );
        let export_job = export["structuredContent"]["job"].clone();
        finish(&mut agents, &mut session);
        let done = tool(
            &mut agents,
            &mut session,
            "get_job",
            json!({ "job": export_job }),
        );
        let file = done["structuredContent"]["result"]["file"]
            .as_str()
            .unwrap_or_else(|| panic!("{done}"))
            .to_owned();
        assert!(
            file.starts_with("exports/")
                && std::path::Path::new(&file)
                    .extension()
                    .is_some_and(|e| e == "webm"),
            "{done}"
        );
        assert!(dir.join(&file).is_file());
        let exports: Vec<_> = std::fs::read_dir(dir.join("exports")).unwrap().collect();
        assert_eq!(exports.len(), 1, "no staging files left");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn frames_and_sheets_locate_a_draft_change_and_refuse_unknown_revisions() {
        use crate::session::Actor;
        use cueframe_core::{Asset, AssetKind, Clip, Command, Media};
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(format!("cueframe-mcp-look-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/video/vfr-red-green.mp4");
        std::fs::copy(&fixture, dir.join("media").join("v.mp4")).unwrap();
        let mut project = Project::new("Look");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Video,
                file: "v.mp4".into(),
                duration_us: Some(1_000_000),
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        let clip = project
            .insert_clip(track, Media::Video, Clip::new(asset, 0, 0, 1_000_000))
            .unwrap();
        let mut session = Session::new(dir.clone(), project);
        let view = View {
            videos: HashMap::from([(asset, Arc::new(crate::video::probe(&fixture).unwrap()))]),
            ..View::default()
        };
        let mut agents = Agents::default();
        let message = |name: &str, args: Value| {
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": args } })
        };
        let mut ask = |session: &mut Session, name: &str, args: Value| {
            agents
                .respond(1, &message(name, args), session, &view)
                .unwrap()["result"]
                .clone()
        };
        let handle = ask(&mut session, "connect", json!({}))["structuredContent"]["handle"].clone();
        let draft = ask(&mut session, "create_draft", json!({ "handle": handle }))
            ["structuredContent"]["draft"]
            .clone();
        let draft_id = Uuid::parse_str(draft.as_str().unwrap()).unwrap();
        // The draft cuts the second half of the shot.
        session
            .edit_draft(
                Actor::Agent,
                draft_id,
                None,
                vec![Command::Trim {
                    track,
                    clip,
                    start_us: 0,
                    end_us: 500_000,
                }],
            )
            .unwrap();
        let times = json!([250_000, 750_000, 1_200_000]);
        let live_revision = session.revision();
        let live = ask(
            &mut session,
            "get_frames",
            json!({ "handle": handle, "revision": live_revision, "times_us": times, "width": 64 }),
        );
        assert_eq!(live["isError"], json!(false), "{live}");
        let images: Vec<_> = live["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["type"] == "image")
            .collect();
        assert_eq!(images.len(), 3);
        assert_eq!(images[0]["mimeType"], "image/png");
        // PNG files open with 89 50 4E 47.
        assert!(
            images[0]["data"]
                .as_str()
                .unwrap()
                .starts_with("iVBORw0KGgo")
        );
        let draft_frames = ask(
            &mut session,
            "get_frames",
            json!({ "handle": handle, "revision": 2, "draft": draft, "times_us": times, "width": 64 }),
        );
        let hashes = |answer: &Value| -> Vec<String> {
            answer["structuredContent"]["frames"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["hash"].as_str().unwrap().to_owned())
                .collect()
        };
        let (a, b) = (hashes(&live), hashes(&draft_frames));
        let changed: Vec<u64> = live["structuredContent"]["frames"]
            .as_array()
            .unwrap()
            .iter()
            .zip(a.iter().zip(&b))
            .filter(|(_, (x, y))| x != y)
            .map(|(f, _)| f["t_us"].as_u64().unwrap())
            .collect();
        assert_eq!(
            changed,
            vec![750_000],
            "only the trimmed second half differs"
        );

        // A contact sheet stays within its bounds and samples evenly.
        let sheet = ask(
            &mut session,
            "get_contact_sheet",
            json!({ "handle": handle, "revision": live_revision, "count": 99, "cell_width": 9999 }),
        );
        let sheet = &sheet["structuredContent"];
        assert_eq!(sheet["cells"].as_array().unwrap().len(), look::MAX_CELLS);
        assert!(sheet["width"].as_u64().unwrap() <= 6 * u64::from(look::MAX_CELL_WIDTH) + 10);
        assert_eq!(sheet["cells"][0]["t_us"], json!(1_000_000 / 48));

        // Unknown revisions and too many frames are refused.
        for (name, args) in [
            (
                "get_frames",
                json!({ "handle": handle, "revision": 99, "times_us": [0] }),
            ),
            (
                "get_frames",
                json!({ "handle": handle, "revision": 2, "draft": Uuid::new_v4(), "times_us": [0] }),
            ),
            (
                "get_frames",
                json!({ "handle": handle, "revision": live_revision, "times_us": vec![0; 17] }),
            ),
            ("get_contact_sheet", json!({ "handle": handle })),
        ] {
            assert_eq!(
                ask(&mut session, name, args)["isError"],
                json!(true),
                "{name}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_client_previews_a_focus_in_a_draft_that_returns_to_full_frame() {
        use cueframe_core::{Asset, AssetKind, Clip, Media};
        use std::sync::Arc;
        let dir = std::env::temp_dir().join(format!("cueframe-mcp-camera-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/video/vfr-red-green.mp4");
        std::fs::copy(&fixture, dir.join("media").join("v.mp4")).unwrap();
        let mut project = Project::new("Camera");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Video,
                file: "v.mp4".into(),
                duration_us: Some(1_000_000),
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        let clip = project
            .insert_clip(track, Media::Video, Clip::new(asset, 0, 0, 1_000_000))
            .unwrap();
        let mut session = Session::new(dir.clone(), project);
        let live_before = session.project().clone();
        let view = View {
            videos: HashMap::from([(asset, Arc::new(crate::video::probe(&fixture).unwrap()))]),
            ..View::default()
        };
        let mut agents = Agents::default();
        let mut ask = |session: &mut Session, name: &str, args: Value| {
            let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": args } });
            agents.respond(1, &message, session, &view).unwrap()["result"].clone()
        };
        let handle = ask(&mut session, "connect", json!({}))["structuredContent"]["handle"].clone();
        let created = ask(&mut session, "create_draft", json!({ "handle": handle }));
        let draft = created["structuredContent"]["draft"].clone();
        let revision = created["structuredContent"]["revision"].as_u64().unwrap();
        let focus = |x: f64, width: f64| {
            json!({ "command": "camera_focus", "track": track, "clip": clip,
                "focus": { "x": x, "y": 0.0, "width": width, "height": 0.25 },
                "zoom": 2.0, "dim": 0.5, "start_us": 250_000, "end_us": 750_000 })
        };
        // Invalid regions are refused and change nothing.
        for bad in [focus(0.9, 0.25), focus(0.1, 0.0)] {
            let refused = ask(
                &mut session,
                "apply_edits",
                json!({ "handle": handle, "draft": draft, "expected_revision": revision, "commands": [bad] }),
            );
            assert_eq!(refused["isError"], json!(true), "{refused}");
            assert!(
                refused["structuredContent"]["conflict"].is_null(),
                "{refused}"
            );
        }
        let applied = ask(
            &mut session,
            "apply_edits",
            json!({ "handle": handle, "draft": draft, "expected_revision": revision,
                "commands": [focus(0.0, 0.25)] }),
        );
        assert_eq!(applied["isError"], json!(false), "{applied}");
        let read = |session: &mut Session,
                    ask: &mut dyn FnMut(&mut Session, &str, Value) -> Value,
                    draft: Option<&Value>| {
            let mut args = json!({ "handle": handle });
            if let Some(draft) = draft {
                args["draft"] = draft.clone();
            }
            ask(session, "get_camera", args)["structuredContent"]["clips"].clone()
        };
        let moves = read(&mut session, &mut ask, Some(&draft));
        let item = &moves[0]["moves"][0];
        assert_eq!(
            (item["start_us"].as_u64(), item["end_us"].as_u64()),
            (Some(250_000), Some(750_000))
        );
        assert_eq!(
            read(&mut session, &mut ask, None),
            json!([]),
            "live has no moves"
        );
        assert_eq!(session.project(), &live_before, "live work is untouched");

        // The draft's frames zoom in during the hold and are back to full frame after.
        let times = json!([100_000, 500_000, 900_000]);
        let frames = |session: &mut Session,
                      ask: &mut dyn FnMut(&mut Session, &str, Value) -> Value,
                      draft: Option<&Value>|
         -> Vec<String> {
            let mut args = json!({ "handle": handle, "times_us": times, "width": 64,
                "revision": if draft.is_some() { revision + 1 } else { session.revision() } });
            if let Some(draft) = draft {
                args["draft"] = draft.clone();
            }
            let answer = ask(session, "get_frames", args);
            answer["structuredContent"]["frames"]
                .as_array()
                .unwrap_or_else(|| panic!("{answer}"))
                .iter()
                .map(|f| f["hash"].as_str().unwrap().to_owned())
                .collect()
        };
        let live = frames(&mut session, &mut ask, None);
        let proposed = frames(&mut session, &mut ask, Some(&draft));
        assert_eq!(live[0], proposed[0], "before the focus");
        assert_ne!(live[1], proposed[1], "focused");
        assert_eq!(live[2], proposed[2], "back to full frame");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sound_analysis_of_silence_is_a_valid_report_with_timeline_times() {
        use crate::session::Access;
        use cueframe_core::{Asset, AssetKind, Clip, Media};
        let mut project = Project::new("Quiet");
        let still = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: still,
                name: "Still".into(),
                kind: AssetKind::Image,
                file: "s.png".into(),
                duration_us: None,
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        project
            .insert_clip(track, Media::Video, Clip::new(still, 0, 0, 2_000_000))
            .unwrap();
        let mut session = Session::in_memory(project);
        session.set_access(Access::Review);
        let mut agents = Agents::default();
        let handle = call(&mut agents, 1, &mut session, "connect", json!({}))["structuredContent"]
            ["handle"]
            .clone();
        let started = call(
            &mut agents,
            1,
            &mut session,
            "analyze_audio",
            json!({ "handle": handle, "start_us": 500_000 }),
        );
        let job = started["structuredContent"]["job"].clone();
        let video_track = call(
            &mut agents,
            1,
            &mut session,
            "analyze_audio",
            json!({ "handle": handle, "track": track }),
        );
        assert_eq!(video_track["isError"], json!(true));
        for start in agents.take_starts() {
            let id = start.job;
            let done = start.run(
                session.project(),
                std::path::Path::new(""),
                &HashMap::new(),
                &crate::mixer::Audio::new(),
            );
            agents.publish(id, done, &mut session);
        }
        let report = call(
            &mut agents,
            1,
            &mut session,
            "get_job",
            json!({ "handle": handle, "job": job }),
        );
        let report = &report["structuredContent"]["result"];
        assert_eq!(report["integrated_lufs"], Value::Null);
        assert_eq!(report["peak_dbfs"], Value::Null);
        assert_eq!(report["clipping"], json!([]));
        assert_eq!(
            report["pauses"],
            json!([{ "start_us": 500_000, "end_us": 2_000_000 }]),
            "times are on the timeline"
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn captions_are_read_corrected_and_exported_by_authorized_clients() {
        use crate::session::Access;
        use cueframe_core::align::{Alignment, Heard, align};
        use cueframe_core::{Asset, AssetKind, Clip, Media};
        let dir = std::env::temp_dir().join(format!("cueframe-mcp-captions-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut project = Project::new("Captions");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Audio,
                file: "t.wav".into(),
                duration_us: Some(2_000_000),
                sound: None,
            })
            .unwrap();
        let text = "Hello world.".to_owned();
        let heard = [("Hello", 0), ("world", 500_000)].map(|(w, at)| Heard {
            word: w.into(),
            start_us: at,
            end_us: at + 400_000,
        });
        let words = align(&text, &heard);
        project
            .set_alignment(
                asset,
                Alignment {
                    text,
                    fingerprint: "f".into(),
                    words,
                },
            )
            .unwrap();
        let narration = project.tracks[1].id;
        project
            .insert_clip(narration, Media::Audio, Clip::new(asset, 0, 0, 2_000_000))
            .unwrap();
        let mut session = Session::new(dir.clone(), project);
        session.set_access(Access::Review);
        let mut agents = Agents::default();
        let handle = call(&mut agents, 1, &mut session, "connect", json!({}))["structuredContent"]
            ["handle"]
            .clone();
        let read = call(
            &mut agents,
            1,
            &mut session,
            "get_captions",
            json!({ "handle": handle, "format": "vtt" }),
        );
        let read = &read["structuredContent"];
        assert_eq!(read["cues"][0]["text"], "Hello world.");
        // Every listed inspection tool is reachable, including the edit check.
        let checked = call(
            &mut agents,
            1,
            &mut session,
            "check_edit",
            json!({ "handle": handle }),
        );
        // The take's file was never written here, so the check says export would fail.
        assert_eq!(
            checked["structuredContent"]["errors"],
            json!(1),
            "{checked}"
        );
        assert_eq!(
            read["text"],
            "WEBVTT\n\n00:00:00.000 --> 00:00:00.900\nHello world.\n\n"
        );
        let key = read["cues"][0]["key"].clone();
        let refused = call(
            &mut agents,
            1,
            &mut session,
            "export_captions",
            json!({ "handle": handle, "format": "srt" }),
        );
        assert_eq!(refused["isError"], json!(true));

        session.set_access(Access::Edit);
        let revision = session.revision();
        let fixed = call(
            &mut agents,
            1,
            &mut session,
            "apply_edits",
            json!({
                "handle": handle, "expected_revision": revision,
                "commands": [{ "command": "caption_text", "key": key, "text": "Hello, world!" }],
            }),
        );
        assert_eq!(fixed["isError"], json!(false), "{fixed}");
        let exported = call(
            &mut agents,
            1,
            &mut session,
            "export_captions",
            json!({ "handle": handle, "format": "srt" }),
        );
        let file = exported["structuredContent"]["file"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            file.starts_with("exports/")
                && std::path::Path::new(&file)
                    .extension()
                    .is_some_and(|e| e == "srt"),
            "{exported}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join(&file)).unwrap(),
            "1\n00:00:00,000 --> 00:00:00,900\nHello, world!\n\n"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
