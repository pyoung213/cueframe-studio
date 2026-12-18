//! Looking at the picture: composed frames at given times and contact sheets of evenly spaced
//! frames, from the live timeline or a draft, pinned to the revision the client read. Each frame
//! comes back with its time, what shot it shows and a hash of its pixels, so a client can compare
//! live and draft frames and find where they differ without decoding the images.

use super::{ToolError, View, inspect::uuid};
use crate::compose::{self, Shot};
use crate::session::Session;
use crate::video::{self, Frame};
use cueframe_core::{Micros, Project};
use serde_json::{Value, json};

pub const MAX_FRAMES: usize = 16;
pub const MAX_FRAME_WIDTH: u32 = 640;
pub const MAX_CELLS: usize = 24;
pub const MAX_CELL_WIDTH: u32 = 320;
const MAX_COLUMNS: usize = 6;
const GAP: u32 = 2;

pub fn tools(handle: &Value) -> Vec<Value> {
    let with = |extra: Value, required: &[&str]| {
        let mut schema = handle.clone();
        for (key, value) in extra.as_object().into_iter().flatten() {
            schema["properties"][key] = value.clone();
        }
        let mut needed = vec![json!("handle"), json!("revision")];
        needed.extend(required.iter().map(|r| json!(r)));
        schema["required"] = json!(needed);
        schema
    };
    let common = json!({
        "revision": { "type": "integer", "description": "The revision you read: the live one, or the draft's when draft is given. Anything else is refused." },
        "draft": { "type": "string" },
    });
    let mut frames = common.clone();
    frames["times_us"] = json!({ "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1, "maxItems": MAX_FRAMES });
    frames["width"] = json!({ "type": "integer", "minimum": 32, "maximum": MAX_FRAME_WIDTH });
    let mut sheet = common;
    sheet["scene"] = json!({ "type": "string" });
    sheet["start_us"] = json!({ "type": "integer", "minimum": 0 });
    sheet["end_us"] = json!({ "type": "integer", "minimum": 0 });
    sheet["count"] = json!({ "type": "integer", "minimum": 1, "maximum": MAX_CELLS });
    sheet["cell_width"] = json!({ "type": "integer", "minimum": 32, "maximum": MAX_CELL_WIDTH });
    vec![
        json!({ "name": "get_frames",
            "description": "Composed frames (PNG images, 16:9, up to 640 px wide) at up to 16 timeline times, each with its time, shot and a pixel hash. Compare a draft's hashes with live ones to find what changed.",
            "inputSchema": with(frames, &["times_us"]) }),
        json!({ "name": "get_contact_sheet",
            "description": "One PNG grid of up to 24 frames sampled evenly across a scene, a range or the whole timeline (each at the middle of its slice), with every cell's time, shot and pixel hash.",
            "inputSchema": with(sheet, &[]) }),
    ]
}

/// Runs a looking tool, or returns `None` when `name` is not one.
pub fn call(
    name: &str,
    arguments: &Value,
    session: &Session,
    view: &View,
) -> Option<Result<Value, ToolError>> {
    if !matches!(name, "get_frames" | "get_contact_sheet") {
        return None;
    }
    Some((|| {
        let (project, revision) = pinned(arguments, session)?;
        let size = |key: &str, default: u32, most: u32| {
            let width =
                (arguments[key].as_u64().unwrap_or(u64::from(default)) as u32).clamp(32, most) & !1;
            let (w, h) = project.aspect.canvas();
            (width, (width * h / w) & !1)
        };
        let mut answer = if name == "get_frames" {
            frames(
                project,
                arguments,
                session,
                view,
                size("width", 320, MAX_FRAME_WIDTH),
            )?
        } else {
            sheet(
                project,
                arguments,
                session,
                view,
                size("cell_width", 240, MAX_CELL_WIDTH),
            )?
        };
        answer["revision"] = json!(revision);
        if let Some(draft) = arguments["draft"].as_str() {
            answer["draft"] = json!(draft);
        }
        Ok(answer)
    })())
}

/// The project the client asked about, if `revision` is the one it is at.
fn pinned<'a>(arguments: &Value, session: &'a Session) -> Result<(&'a Project, u64), ToolError> {
    let asked = arguments["revision"]
        .as_u64()
        .ok_or_else(|| ToolError("Pass the revision you read.".into()))?;
    let (project, now) = match arguments["draft"].as_str() {
        Some(_) => {
            let id = uuid(arguments, "draft")?;
            let draft = session
                .draft(id)
                .ok_or_else(|| ToolError(format!("No draft {id}.")))?;
            (&draft.project, draft.revision)
        }
        None => (session.project(), session.revision()),
    };
    if asked != now {
        return Err(ToolError(format!(
            "Revision {asked} is not available; it is at {now} now. Read it again."
        )));
    }
    Ok((project, now))
}

fn describe(shot: &Shot) -> Value {
    match *shot {
        Shot::Empty => json!({ "kind": "empty" }),
        Shot::Still(asset, _) => json!({ "kind": "still", "asset": asset }),
        Shot::Video(asset, pts, _) => json!({ "kind": "video", "asset": asset, "source_us": pts }),
    }
}

/// FNV-1a over the pixels: equal pictures, equal hashes.
fn hash(frame: &Frame) -> String {
    let hash = frame.rgba.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn compose_at(
    project: &Project,
    session: &Session,
    view: &View,
    t: Micros,
    size: (u32, u32),
) -> Result<(Shot, Frame), ToolError> {
    let shot = compose::shot_at(project, &view.videos, t)
        .ok_or_else(|| ToolError("A video is still being read; try again shortly.".into()))?;
    let mut frame = compose::render(&shot, project, session.dir(), &view.videos, size)?;
    let style = project.caption_style;
    if style.burn_in
        && let Some(text) = crate::burn::text_at(&project.captions().0, style, t)
    {
        crate::burn::caption(&mut frame, &text, style, project.brand.font.as_deref());
    }
    Ok((shot, frame))
}

fn image(frame: &Frame) -> Result<Value, ToolError> {
    Ok(json!({ "data": super::work::base64(&video::png(frame)?), "mimeType": "image/png" }))
}

fn frames(
    project: &Project,
    arguments: &Value,
    session: &Session,
    view: &View,
    size: (u32, u32),
) -> Result<Value, ToolError> {
    let times: Vec<Micros> = arguments["times_us"]
        .as_array()
        .ok_or_else(|| ToolError("Pass times_us as a list of times.".into()))?
        .iter()
        .map(|t| {
            t.as_u64()
                .ok_or_else(|| ToolError("Times are whole microseconds.".into()))
        })
        .collect::<Result<_, _>>()?;
    if times.is_empty() || times.len() > MAX_FRAMES {
        return Err(ToolError(format!("Ask for 1 to {MAX_FRAMES} times.")));
    }
    let mut listed = Vec::new();
    let mut images = Vec::new();
    for t in times {
        let (shot, frame) = compose_at(project, session, view, t, size)?;
        listed.push(json!({ "t_us": t, "shot": describe(&shot), "hash": hash(&frame) }));
        images.push(image(&frame)?);
    }
    Ok(json!({ "width": size.0, "height": size.1, "frames": listed, "_images": images }))
}

fn sheet(
    project: &Project,
    arguments: &Value,
    session: &Session,
    view: &View,
    cell: (u32, u32),
) -> Result<Value, ToolError> {
    let (start, end) = if arguments["scene"].is_string() {
        let id = uuid(arguments, "scene")?;
        let scene = project
            .scene(id)
            .map_err(|_| ToolError(format!("No scene {id}.")))?;
        (scene.start_us, scene.end_us)
    } else {
        (
            arguments["start_us"].as_u64().unwrap_or(0),
            arguments["end_us"]
                .as_u64()
                .unwrap_or_else(|| project.duration_us()),
        )
    };
    if end <= start {
        return Err(ToolError("The range is empty.".into()));
    }
    let count = (arguments["count"].as_u64().unwrap_or(12) as usize).clamp(1, MAX_CELLS);
    let columns = count.min(MAX_COLUMNS);
    let rows = count.div_ceil(columns);
    let width = columns as u32 * (cell.0 + GAP) - GAP;
    let height = rows as u32 * (cell.1 + GAP) - GAP;
    let mut out = Frame {
        width,
        height,
        rgba: [24, 26, 28, 255].repeat((width * height) as usize),
    };
    let span = u128::from(end - start);
    let mut cells = Vec::new();
    for index in 0..count {
        let t = start + (span * (2 * index as u128 + 1) / (2 * count as u128)) as Micros;
        let (shot, frame) = compose_at(project, session, view, t, cell)?;
        let (row, column) = (index / columns, index % columns);
        let (x, y) = (column as u32 * (cell.0 + GAP), row as u32 * (cell.1 + GAP));
        let line = (cell.0 * 4) as usize;
        for r in 0..cell.1 as usize {
            let to = ((y as usize + r) * width as usize + x as usize) * 4;
            out.rgba[to..to + line].copy_from_slice(&frame.rgba[r * line..(r + 1) * line]);
        }
        cells.push(json!({
            "index": index, "row": row, "column": column, "t_us": t,
            "shot": describe(&shot), "hash": hash(&frame),
        }));
    }
    Ok(json!({
        "start_us": start, "end_us": end, "width": width, "height": height,
        "cell": { "width": cell.0, "height": cell.1 }, "columns": columns, "rows": rows,
        "cells": cells, "_images": [image(&out)?],
    }))
}
