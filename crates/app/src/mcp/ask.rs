//! Requests the person types in the palette for a connected agent. Studio cannot call an agent
//! itself, so requests wait here: the agent reads them with `get_requests`, does the work in a
//! draft and answers with `answer_request`, naming the draft or saying what is unclear. Studio
//! then opens the draft for review. Nothing here edits the project.

use super::{Agents, ToolError, inspect::uuid};
use crate::session::{Access, Actor, Session};
use serde_json::{Value, json};
use uuid::Uuid;

pub struct Request {
    pub id: Uuid,
    project: Uuid,
    pub text: String,
    context: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The agent's draft, ready to review.
    Draft(Uuid),
    /// What the agent needs to know first. Nothing was changed.
    Unclear(String),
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
    vec![
        json!({ "name": "get_requests",
            "description": "Edits the person asked for from Studio's command palette, with what they had selected (clip, scene, marked range, playhead) when they asked. Do the work in a draft (create_draft, apply_edits), then call answer_request. Review is enough to read.",
            "inputSchema": with(json!({}), &[]) }),
        json!({ "name": "answer_request",
            "description": "Answer a request from get_requests: pass draft when you made the change in a draft (Studio opens it for the person to review; live work is untouched until they accept), or message to say what is unclear. Needs Suggest.",
            "inputSchema": with(json!({
                "request": { "type": "string" },
                "draft": { "type": "string" },
                "message": { "type": "string", "maxLength": 500 }
            }), &["request"]) }),
    ]
}

impl Agents {
    /// Passes the person's request to connected agents. Refused, with nothing queued, when no
    /// agent is connected to this project or agents may not draft.
    pub fn ask(&mut self, text: &str, context: Value, session: &Session) -> Result<Uuid, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Type what you would like changed.".into());
        }
        let project = session.project().id;
        if !self.handles.values().any(|h| h.project == project) {
            return Err(
                "No agent is connected to this project, so nothing was sent or changed.".into(),
            );
        }
        if session.access() < Access::Suggest {
            return Err("Agents can only review. Allow Suggest so they can draft changes.".into());
        }
        let id = Uuid::new_v4();
        // One request at a time: a new one replaces any still waiting.
        self.requests.clear();
        self.requests.push(Request {
            id,
            project,
            text: text.chars().take(500).collect(),
            context,
        });
        Ok(id)
    }

    /// The request still waiting for an agent, if any.
    pub fn waiting(&self) -> Option<&Request> {
        self.requests.first()
    }

    pub fn cancel_request(&mut self) {
        self.requests.clear();
    }

    /// An answer that arrived since last asked, with the request's text.
    pub fn take_answer(&mut self) -> Option<(String, Answer)> {
        self.answers.pop()
    }

    pub(super) fn request_tool(
        &mut self,
        name: &str,
        arguments: &Value,
        session: &Session,
    ) -> Option<Result<Value, ToolError>> {
        let project = session.project().id;
        Some(match name {
            "get_requests" => session
                .allow(Actor::Agent, Access::Review)
                .map_err(|e| ToolError(e.to_string()))
                .map(|()| {
                    let waiting: Vec<_> = self
                        .requests
                        .iter()
                        .filter(|r| r.project == project)
                        .map(|r| json!({ "request": r.id, "text": r.text, "context": r.context }))
                        .collect();
                    json!({ "requests": waiting })
                }),
            "answer_request" => self.answer(arguments, session),
            _ => return None,
        })
    }

    fn answer(&mut self, arguments: &Value, session: &Session) -> Result<Value, ToolError> {
        session
            .allow(Actor::Agent, Access::Suggest)
            .map_err(|e| ToolError(e.to_string()))?;
        let id = uuid(arguments, "request")?;
        let index = self
            .requests
            .iter()
            .position(|r| r.id == id && r.project == session.project().id)
            .ok_or_else(|| {
                ToolError(format!("No waiting request {id}; get_requests lists them."))
            })?;
        let answer = if arguments.get("draft").is_some() {
            let draft = uuid(arguments, "draft")?;
            let found = session
                .draft(draft)
                .ok_or_else(|| ToolError(format!("No draft {draft}.")))?;
            if found.project == found.from {
                return Err(ToolError(
                    "That draft changes nothing yet. Apply edits to it first, or answer with a message."
                        .into(),
                ));
            }
            Answer::Draft(draft)
        } else {
            let message = arguments["message"]
                .as_str()
                .map(str::trim)
                .unwrap_or_default();
            if message.is_empty() {
                return Err(ToolError("Pass the draft you made, or a message.".into()));
            }
            Answer::Unclear(message.chars().take(500).collect())
        };
        let request = self.requests.remove(index);
        self.answers.push((request.text, answer));
        Ok(json!({ "answered": id }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::call;
    use super::*;
    use crate::session::Session;
    use cueframe_core::{Command, Project};

    const S: u64 = 1_000_000;

    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_palette_request_reaches_the_agent_and_comes_back_as_a_draft_without_touching_live() {
        let mut project = Project::new("Ask");
        let music = project.tracks[2].id;
        let asset = Uuid::new_v4();
        project
            .add_asset(cueframe_core::Asset {
                id: asset,
                name: "Bed".into(),
                kind: cueframe_core::AssetKind::Audio,
                file: "bed.wav".into(),
                duration_us: Some(10 * S),
                sound: None,
            })
            .unwrap();
        project
            .insert_clip(
                music,
                cueframe_core::Media::Audio,
                cueframe_core::Clip::new(asset, 0, 0, 10 * S),
            )
            .unwrap();
        let scene = project
            .apply(Command::AddScene {
                name: "Intro".into(),
                start_us: 0,
                end_us: 6 * S,
                id: None,
            })
            .unwrap()
            .created[0];
        let mut session = Session::in_memory(project);
        let live = session.project().clone();
        let mut agents = Agents::default();
        let context = json!({ "scene": { "id": scene, "name": "Intro" } });

        // No agent: refused, nothing waits.
        assert!(
            agents
                .ask("Shorten the intro", context.clone(), &session)
                .unwrap_err()
                .contains("No agent")
        );
        assert!(agents.waiting().is_none());

        let handle = call(&mut agents, 1, &mut session, "connect", json!({}))["structuredContent"]
            ["handle"]
            .clone();
        let request = agents
            .ask("Shorten the intro by two seconds", context, &session)
            .unwrap();
        let read = call(
            &mut agents,
            1,
            &mut session,
            "get_requests",
            json!({ "handle": handle }),
        );
        let waiting = &read["structuredContent"]["requests"][0];
        assert_eq!(waiting["text"], "Shorten the intro by two seconds");
        assert_eq!(waiting["context"]["scene"]["id"], json!(scene));

        // An empty draft and an unknown draft are refused; the request still waits.
        let draft = call(
            &mut agents,
            1,
            &mut session,
            "create_draft",
            json!({ "handle": handle }),
        )["structuredContent"]
            .clone();
        let empty = call(
            &mut agents,
            1,
            &mut session,
            "answer_request",
            json!({ "handle": handle, "request": request, "draft": draft["draft"] }),
        );
        assert_eq!(empty["isError"], json!(true));
        let unknown = call(
            &mut agents,
            1,
            &mut session,
            "answer_request",
            json!({ "handle": handle, "request": request, "draft": Uuid::new_v4() }),
        );
        assert_eq!(unknown["isError"], json!(true));
        // Invalid operations fail and change nothing.
        let invalid = call(
            &mut agents,
            1,
            &mut session,
            "apply_edits",
            json!({ "handle": handle, "draft": draft["draft"], "expected_revision": draft["draft_revision"], "commands": [{ "command": "ripple_delete", "start_us": 9 * S, "end_us": 2 * S }] }),
        );
        assert_eq!(invalid["isError"], json!(true));
        assert!(agents.take_answer().is_none());

        // The agent shortens the scene in the draft and answers with it.
        call(
            &mut agents,
            1,
            &mut session,
            "apply_edits",
            json!({ "handle": handle, "draft": draft["draft"], "expected_revision": draft["draft_revision"], "commands": [{ "command": "ripple_delete", "start_us": 4 * S, "end_us": 6 * S }] }),
        );
        let answered = call(
            &mut agents,
            1,
            &mut session,
            "answer_request",
            json!({ "handle": handle, "request": request, "draft": draft["draft"] }),
        );
        assert_eq!(answered["isError"], json!(false), "{answered}");
        let id: Uuid = draft["draft"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            agents.take_answer(),
            Some(("Shorten the intro by two seconds".into(), Answer::Draft(id)))
        );
        assert_eq!(
            session
                .draft(id)
                .unwrap()
                .project
                .scene(scene)
                .unwrap()
                .end_us,
            4 * S
        );
        assert_eq!(session.project(), &live, "live waits for the person");
        assert!(agents.waiting().is_none());

        // An unclear request comes back as a question, and nothing changes.
        let request = agents.ask("Make it better", json!({}), &session).unwrap();
        call(
            &mut agents,
            1,
            &mut session,
            "answer_request",
            json!({ "handle": handle, "request": request, "message": "Which scene, and shorter or punchier?" }),
        );
        assert_eq!(
            agents.take_answer(),
            Some((
                "Make it better".into(),
                Answer::Unclear("Which scene, and shorter or punchier?".into())
            ))
        );
        assert_eq!(session.project(), &live);
    }
}
