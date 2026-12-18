//! Job tools: start an export, check on it, list jobs and cancel one. Jobs belong to the open
//! project, not to a connection, so a client that reconnects can pick up where it left off.

use super::{Agents, ToolError, inspect::uuid};
use crate::jobs::Progress;
use crate::session::{Access, Actor, Session};
use crate::store;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

/// Work the UI thread should start after answering.
pub struct Start {
    pub job: Uuid,
    pub progress: Arc<Progress>,
    /// Where the worker writes; never visible as a finished file.
    pub staging: PathBuf,
}

pub fn tools(handle: &Value) -> Vec<Value> {
    let with = |properties: Value, required: &[&str]| {
        let mut schema = handle.clone();
        for (key, value) in properties.as_object().into_iter().flatten() {
            schema["properties"][key] = value.clone();
        }
        let mut needed = vec![json!("handle")];
        needed.extend(required.iter().map(|r| json!(r)));
        schema["required"] = json!(needed);
        schema
    };
    let job = json!({ "job": { "type": "string" } });
    vec![
        json!({ "name": "export_audio",
            "description": "Render the live mix to a WAV in the project's exports folder as a job. Needs Edit. Pass a key you choose: starting again with the same key returns the same job instead of rendering twice.",
            "inputSchema": with(json!({ "key": { "type": "string", "maxLength": 100 } }), &[]) }),
        json!({ "name": "get_job", "description": "A job's state (running, done, failed, canceled), progress from 0 to 1, and its result or error.",
            "inputSchema": with(job.clone(), &["job"]) }),
        json!({ "name": "list_jobs", "description": "Jobs started for the open project, finished ones included.",
            "inputSchema": with(json!({}), &[]) }),
        json!({ "name": "cancel_job", "description": "Stop a running job. Nothing it was making is kept. Needs Suggest.",
            "inputSchema": with(job, &["job"]) }),
    ]
}

impl Agents {
    /// Runs a job tool, or returns `None` when `name` is not one.
    pub(super) fn job_tool(
        &mut self,
        name: &str,
        arguments: &Value,
        session: &Session,
    ) -> Option<Result<Value, ToolError>> {
        let project = session.project().id;
        Some(match name {
            "export_audio" => (|| {
                session
                    .allow(Actor::Agent, Access::Edit)
                    .map_err(|e| ToolError(e.to_string()))?;
                let key = arguments["key"]
                    .as_str()
                    .map(|k| k.chars().take(100).collect());
                let (job, new) = self.jobs.start("export_audio", key, project);
                let answer = job.json();
                if new {
                    let staging = store::exports_dir(session.dir())
                        .join(format!(".{}.wav.part", job.id.simple()));
                    self.starts.push(Start {
                        job: job.id,
                        progress: job.progress.clone(),
                        staging,
                    });
                }
                Ok(answer)
            })(),
            "get_job" => uuid(arguments, "job").and_then(|id| {
                self.jobs
                    .get(id)
                    .filter(|job| job.project == project)
                    .map(crate::jobs::Job::json)
                    .ok_or_else(|| {
                        ToolError(format!("No job {id}. list_jobs shows this project's jobs."))
                    })
            }),
            "list_jobs" => Ok(json!({ "jobs": self.jobs.list(project) })),
            "cancel_job" => (|| {
                session
                    .allow(Actor::Agent, Access::Suggest)
                    .map_err(|e| ToolError(e.to_string()))?;
                let id = uuid(arguments, "job")?;
                self.jobs
                    .cancel(id)
                    .filter(|job| job.project == project)
                    .map(crate::jobs::Job::json)
                    .ok_or_else(|| {
                        ToolError(format!("No job {id}. list_jobs shows this project's jobs."))
                    })
            })(),
            _ => return None,
        })
    }

    /// Jobs answered tools asked for, for the UI thread to start.
    pub fn take_starts(&mut self) -> Vec<Start> {
        std::mem::take(&mut self.starts)
    }

    pub fn jobs_mut(&mut self) -> &mut crate::jobs::Jobs {
        &mut self.jobs
    }
}
