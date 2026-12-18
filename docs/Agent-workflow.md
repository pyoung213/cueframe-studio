# Agent workflow

How an agent works a cut through MCP: inspect picture and sound, propose edits in a draft, check
them, revise, render and look at the result, then hand the draft to the person. Every step is a
plain MCP tool call; nothing reaches live work until the person accepts.

## Run it

The fixture is `fixtures/video/rough-cut.mp4`: one second each of red, green and blue under a
440 Hz tone, made with FFmpeg test sources.

1. Write it as a project Studio will open, then start Studio on that folder:

   ```bash
   export CUEFRAME_PROJECTS=/tmp/cueframe-demo CUEFRAME_MCP_FILE=/tmp/cueframe-demo/mcp.json
   cargo test -p cueframe-studio demo_project -- --ignored
   cargo x app
   ```

2. In another terminal with the same two variables, run the client. It starts `cueframe mcp`,
   the same stdio adapter an MCP client such as Claude Code runs, and needs only Python's
   standard library:

   ```bash
   python3 scripts/agent_workflow.py target/debug/cueframe
   ```

3. In Studio, choose Review on the draft chip, compare Before and After, then Accept or Discard.

Agent access must be at least Suggest (the default). The same flow runs in-process, without a
window, as `cargo test -p cueframe-studio an_agent_checks_its_own_draft`.

## The steps

| Step | Calls | What the agent learns or does |
| --- | --- | --- |
| Connect | `connect`, `get_project` | A handle for this project, its tracks, scenes and length. |
| Inspect sound | `analyze_audio` → `get_job` | Loudness, peak, clipping and pauses with timeline times. |
| Inspect picture | `analyze_video` → `get_job`, `get_frames` | Cuts and holds; frame hashes and pictures. |
| Propose | `create_draft`, `apply_edits {draft}` | Each batch becomes a proposal; live work is untouched. |
| Check | `check_edit {draft}` | Gaps, missing media, overruns, unfaded music, flash frames, caption speed, with severity and measurement. |
| Revise | `decide_proposal {reject}`, `apply_edits {draft}` | Drop the proposal that caused the problem and propose a better one. |
| Render | `render_preview {draft}` → `get_job`, `fetch_render` | A real low-resolution WebM of the draft; `analyze_video {draft}` checks it. |
| Present | `get_draft` | The summary by scene and each proposal's status, for the person to decide. |

In the fixture run, lifting the green second leaves a one-second gap that `check_edit` reports;
the agent rejects that proposal and ripple-deletes the same range instead, the check comes back
clean, the preview renders two seconds of red then blue, and the draft waits with one rejected
and one pending proposal.

## When a check fails

A check never fixes anything and a failed render never reports success. If media goes missing,
`check_edit` reports an error with `export_blocked: true`, `render_preview` ends as a `failed` job
with the reason, `fetch_render` refuses, and the draft stays for the person and the agent to
inspect. The client script stops at that point and says so instead of presenting the draft.
