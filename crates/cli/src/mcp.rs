//! `cueframe mcp`: the stdio MCP server an MCP client starts. It finds the running Cueframe
//! Studio through the connection file Studio writes, proves it holds Studio's token, then pipes
//! JSON-RPC lines between the client and Studio. It never prints the token.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::PathBuf;

/// Must match `connection_file` in crates/app/src/mcp.rs.
fn connection_file() -> PathBuf {
    if let Some(file) = std::env::var_os("CUEFRAME_MCP_FILE") {
        return PathBuf::from(file);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Cueframe Studio")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map_or(home, PathBuf::from)
            .join("Cueframe Studio")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map_or_else(|| home.join(".config"), PathBuf::from)
            .join("cueframe-studio")
    };
    dir.join("mcp.json")
}

fn connect() -> Result<TcpStream, String> {
    let not_running = "Cueframe Studio is not running. Open it, then restart this MCP server.";
    let file: Value = std::fs::read(connection_file())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or(not_running)?;
    let port = file["port"].as_u64().and_then(|p| u16::try_from(p).ok());
    let token = file["token"].as_str();
    let (Some(port), Some(token)) = (port, token) else {
        return Err(not_running.into());
    };
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|_| not_running)?;
    writeln!(stream, "{}", json!({ "token": token })).map_err(|e| e.to_string())?;
    let mut answer = String::new();
    BufReader::new(stream.try_clone().map_err(|e| e.to_string())?)
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    let accepted = serde_json::from_str::<Value>(&answer).is_ok_and(|a| a["ok"] == true);
    if !accepted {
        return Err("Cueframe Studio refused the connection. Restart Studio and try again.".into());
    }
    Ok(stream)
}

pub fn run() -> Result<(), String> {
    let stream = connect()?;
    let reader = stream.try_clone().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let mut stdout = std::io::stdout().lock();
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else { break };
            if writeln!(stdout, "{line}")
                .and_then(|()| stdout.flush())
                .is_err()
            {
                break;
            }
        }
        // Studio went away: end the server so the client sees it disconnect.
        std::process::exit(0);
    });
    let mut writer = stream;
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        writeln!(writer, "{line}").map_err(|_| "Cueframe Studio closed the connection.")?;
    }
    Ok(())
}
