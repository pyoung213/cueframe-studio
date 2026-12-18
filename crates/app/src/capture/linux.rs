//! Run in a dedicated process so cancelling the picker disconnects its private bus.
use rustix::process::{Pid, Signal, kill_process};
use std::{
    collections::HashMap,
    os::{fd::OwnedFd, unix::fs::OpenOptionsExt},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{self, OwnedObjectPath, OwnedValue, Value},
};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const MISSING: &str =
    "Enable xdg-desktop-portal with a ScreenCast backend and PipeWire, then try again.";
const REVOKED: &str = "Window sharing stopped. Choose the window again and allow access.";
const PIPELINE: &str =
    "Check PipeWire and install GStreamer tools with pipewiresrc, VP8 and WebM support.";
type Properties = HashMap<String, OwnedValue>;
type Result<T> = std::result::Result<T, &'static str>;

fn request(
    bus: &Connection,
    portal: &Proxy<'_>,
    method: &str,
    session: Option<&OwnedObjectPath>,
) -> Result<Properties> {
    let sender = bus
        .unique_name()
        .ok_or(MISSING)?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let token = format!("cue{}", uuid::Uuid::new_v4().simple());
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let handle = Proxy::new(
        bus,
        SERVICE,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .map_err(|_| MISSING)?;
    let mut responses = handle.receive_signal("Response").map_err(|_| MISSING)?;
    let mut options = HashMap::from([("handle_token", Value::from(token.as_str()))]);
    let returned: OwnedObjectPath = match session {
        None => {
            options.insert("session_handle_token", Value::from(token.as_str()));
            portal.call(method, &(options,))
        }
        Some(id) if method == "SelectSources" => {
            options.insert("types", Value::from(2u32));
            options.insert("multiple", Value::from(false));
            portal.call(method, &(id, options))
        }
        Some(id) => portal.call(method, &(id, "", options)),
    }
    .map_err(|_| MISSING)?;
    if returned.as_str() != path {
        return Err(MISSING);
    }
    let response = responses.next().ok_or(MISSING)?;
    let (code, values): (u32, Properties) = response.body().deserialize().map_err(|_| MISSING)?;
    match code {
        0 => Ok(values),
        1 => Err("Window selection cancelled. Choose a window to record."),
        _ => Err(
            "The desktop refused window capture. Allow window sharing in your desktop settings.",
        ),
    }
}

enum State {
    Ready(OwnedFd, u32),
    Failed(&'static str),
    Stop,
}

fn share(sender: &mpsc::Sender<State>) -> Result<()> {
    let bus = Connection::session().map_err(|_| MISSING)?;
    let portal = Proxy::new(
        &bus,
        SERVICE,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.ScreenCast",
    )
    .map_err(|_| MISSING)?;
    let mut created = request(&bus, &portal, "CreateSession", None)?;
    let path =
        String::try_from(created.remove("session_handle").ok_or(MISSING)?).map_err(|_| MISSING)?;
    let session = OwnedObjectPath::try_from(path).map_err(|_| MISSING)?;
    let control = Proxy::new(
        &bus,
        SERVICE,
        session.as_str(),
        "org.freedesktop.portal.Session",
    )
    .map_err(|_| MISSING)?;
    let mut closed = control.receive_signal("Closed").map_err(|_| MISSING)?;
    request(&bus, &portal, "SelectSources", Some(&session))?;
    let mut selected = request(&bus, &portal, "Start", Some(&session))?;
    let streams = Vec::<(u32, Properties)>::try_from(selected.remove("streams").ok_or(MISSING)?)
        .map_err(|_| MISSING)?;
    let node = selected_window(&streams)?;
    let remote: zvariant::OwnedFd = portal
        .call(
            "OpenPipeWireRemote",
            &(&session, HashMap::<String, Value>::new()),
        )
        .map_err(|_| REVOKED)?;
    sender
        .send(State::Ready(remote.into(), node))
        .map_err(|_| REVOKED)?;
    closed.next();
    Err(REVOKED)
}

fn selected_window(streams: &[(u32, Properties)]) -> Result<u32> {
    let [(node, properties)] = streams else {
        return Err(REVOKED);
    };
    if properties
        .get("source_type")
        .is_none_or(|kind| u32::try_from(kind).ok() != Some(2))
    {
        return Err(REVOKED);
    }
    Ok(*node)
}

#[test]
fn accepts_one_window_and_refuses_a_screen_or_multiple_sources() {
    let window = (
        9,
        Properties::from([("source_type".into(), OwnedValue::from(2u32))]),
    );
    let screen = (
        3,
        Properties::from([("source_type".into(), OwnedValue::from(1u32))]),
    );
    assert_eq!(selected_window(std::slice::from_ref(&window)), Ok(9));
    assert!(selected_window(std::slice::from_ref(&screen)).is_err());
    assert!(selected_window(&[screen, window]).is_err());
    assert!(selected_window(&[]).is_err());
    assert!(selected_window(&[(1, Properties::new())]).is_err());
}

fn record(file: &Path) -> Result<f64> {
    let (sender, events) = mpsc::channel();
    let input = sender.clone();
    thread::spawn(move || {
        let _ = std::io::stdin().read_line(&mut String::new());
        let _ = input.send(State::Stop);
    });
    thread::spawn(move || {
        if let Err(reason) = share(&sender) {
            let _ = sender.send(State::Failed(reason));
        }
    });
    let (remote, node) = match events.recv().map_err(|_| MISSING)? {
        State::Ready(remote, node) => (remote, node),
        State::Failed(reason) => return Err(reason),
        State::Stop => return Err("Window selection cancelled."),
    };
    let output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .map_err(|_| "Cannot create a temporary recording.")?;
    let mut child = Command::new("gst-launch-1.0")
        .args([
            "-q",
            "-e",
            "pipewiresrc",
            "fd=0",
            &format!("path={node}"),
            "!",
            "queue",
            "!",
            "videoconvert",
            "!",
            "vp8enc",
            "deadline=1",
            "cpu-used=6",
            "!",
            "webmmux",
            "!",
            "fdsink",
            "fd=1",
        ])
        .stdin(Stdio::from(remote))
        .stdout(output)
        .spawn()
        .map_err(|_| PIPELINE)?;
    println!(r#"{{"event":"started"}}"#);
    let mut stop = None;
    loop {
        if let Some(status) = child.try_wait().map_err(|_| PIPELINE)? {
            if !status.success() {
                return Err(PIPELINE);
            }
            if stop.is_none() {
                return Err(REVOKED);
            }
            break;
        }
        if stop.is_some_and(|deadline| Instant::now() >= deadline) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(PIPELINE);
        }
        match events.recv_timeout(Duration::from_millis(100)) {
            Ok(State::Stop) if stop.is_none() => {
                if let Some(pid) = Pid::from_raw(child.id() as i32) {
                    let _ = kill_process(pid, Signal::INT);
                }
                stop = Some(Instant::now() + Duration::from_secs(10));
            }
            Ok(State::Failed(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(REVOKED);
            }
            _ => (),
        }
    }
    let info = crate::video::probe(file)
        .map_err(|_| "Cannot read the recording. Check ffprobe and WebM support.")?;
    Ok(info.duration_us as f64 / 1e6)
}

pub fn run(file: &Path) {
    let message = match record(file) {
        Ok(seconds) => serde_json::json!({"event":"finished","seconds":seconds}),
        Err(reason) => serde_json::json!({"event":"failed","reason":reason}),
    };
    println!("{message}");
}
