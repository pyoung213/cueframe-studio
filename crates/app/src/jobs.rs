//! Long-running work agents start, such as rendering. Each job has an ID, real progress from
//! the worker, and ends done, failed or canceled. Workers write to a temporary file; only the UI
//! thread publishes it, after checking the job was not canceled and agents may still edit, so a
//! canceled, failed or revoked job never leaves partial media behind.

use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use uuid::Uuid;

/// Jobs kept for status checks after they end.
const KEEP: usize = 50;

/// Shared between a job's worker and the UI thread.
#[derive(Debug, Default)]
pub struct Progress {
    /// Thousandths done.
    done: AtomicU32,
    cancel: AtomicBool,
}

impl Progress {
    pub fn set(&self, fraction: f64) {
        self.done.store(
            (fraction.clamp(0.0, 1.0) * 1000.0) as u32,
            Ordering::Relaxed,
        );
    }

    pub fn fraction(&self) -> f64 {
        f64::from(self.done.load(Ordering::Relaxed)) / 1000.0
    }

    pub fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    Done(Value),
    Failed(String),
    Canceled,
}

pub struct Job {
    pub id: Uuid,
    pub kind: &'static str,
    key: Option<String>,
    pub project: Uuid,
    pub progress: Arc<Progress>,
    pub state: State,
}

impl Job {
    pub fn json(&self) -> Value {
        let (state, extra) = match &self.state {
            State::Running => ("running", Value::Null),
            State::Done(result) => ("done", result.clone()),
            State::Failed(error) => ("failed", json!(error)),
            State::Canceled => ("canceled", Value::Null),
        };
        let mut job = json!({
            "job": self.id,
            "kind": self.kind,
            "state": state,
            "progress": if self.state == State::Running { self.progress.fraction() } else { 1.0 },
        });
        match &self.state {
            State::Done(_) => job["result"] = extra,
            State::Failed(_) => job["error"] = extra,
            _ => {}
        }
        job
    }
}

#[derive(Default)]
pub struct Jobs {
    jobs: Vec<Job>,
}

impl Jobs {
    /// Starts a job, or returns the live or finished one already started with the same key for
    /// this project, so a client that reconnects and retries does not duplicate work.
    pub fn start(
        &mut self,
        kind: &'static str,
        key: Option<String>,
        project: Uuid,
    ) -> (&Job, bool) {
        let existing = key.as_ref().and_then(|key| {
            self.jobs.iter().position(|job| {
                job.project == project
                    && job.key.as_ref() == Some(key)
                    && matches!(job.state, State::Running | State::Done(_))
            })
        });
        if let Some(index) = existing {
            return (&self.jobs[index], false);
        }
        if self.jobs.len() >= KEEP
            && let Some(old) = self.jobs.iter().position(|j| j.state != State::Running)
        {
            self.jobs.remove(old);
        }
        self.jobs.push(Job {
            id: Uuid::new_v4(),
            kind,
            key,
            project,
            progress: Arc::default(),
            state: State::Running,
        });
        (self.jobs.last().expect("just pushed"), true)
    }

    pub fn get(&self, id: Uuid) -> Option<&Job> {
        self.jobs.iter().find(|job| job.id == id)
    }

    pub fn running(&self) -> bool {
        self.jobs.iter().any(|job| job.state == State::Running)
    }

    pub fn of(&self, project: Uuid) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(move |job| job.project == project)
    }

    pub fn list(&self, project: Uuid) -> Vec<Value> {
        self.of(project).map(Job::json).collect()
    }

    /// Asks a running job to stop. It ends as canceled once its worker notices.
    pub fn cancel(&mut self, id: Uuid) -> Option<&Job> {
        let job = self.jobs.iter_mut().find(|job| job.id == id)?;
        if job.state == State::Running {
            job.progress.cancel();
        }
        Some(job)
    }

    /// Cancels every running job, for example when another project is opened.
    pub fn cancel_all(&mut self) {
        for job in &mut self.jobs {
            if job.state == State::Running {
                job.progress.cancel();
            }
        }
    }

    /// Records how a job ended. A job asked to cancel ends canceled whatever its worker returned.
    pub fn finish(&mut self, id: Uuid, outcome: Result<Value, String>) {
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
            job.state = match outcome {
                _ if job.progress.canceled() => State::Canceled,
                Ok(result) => State::Done(result),
                Err(error) => State::Failed(error),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retry_with_the_same_key_finds_the_same_job() {
        let mut jobs = Jobs::default();
        let project = Uuid::new_v4();
        let (first, new) = jobs.start("export_audio", Some("mix-1".into()), project);
        let first = first.id;
        assert!(new);
        let (again, new) = jobs.start("export_audio", Some("mix-1".into()), project);
        assert_eq!((again.id, new), (first, false));
        jobs.finish(first, Err("disk full".into()));
        let (retry, new) = jobs.start("export_audio", Some("mix-1".into()), project);
        assert!(new && retry.id != first);
    }

    #[test]
    fn a_canceled_job_never_reports_a_result() {
        let mut jobs = Jobs::default();
        let id = jobs.start("export_audio", None, Uuid::new_v4()).0.id;
        jobs.cancel(id);
        jobs.finish(id, Ok(json!({ "file": "exports/mix.wav" })));
        let job = jobs.get(id).unwrap().json();
        assert_eq!(job["state"], json!("canceled"));
        assert!(job.get("result").is_none());
    }
}
