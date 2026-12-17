# Cueframe Studio contributor instructions

## Working style
- Work on main when the user authorizes it. Never use codex/ or claude/ branch prefixes.
- Prefer the smallest complete change. No abstractions for hypothetical implementations.
- Read README.md and docs/Architecture.md first. docs/Roadmap.md links to planned work in GitHub Issues.
- Keep the UI clean and simple: one timeline, one inspector, few modes. Add a control only when a user needs it.
- For UI work, follow the approved hybrid in docs/Design/README.md. Keep one story-led timeline, focused sample trimming and a contextual inspector.

## Architecture
- `cueframe-core` owns project rules and timeline arithmetic. No I/O, no async, no platform code.
- `cueframe-audio` runs effect chains on top of `dsp`. Processing must not allocate or lock.
- The UI and MCP adapt shared behavior; never duplicate rules in commands, handlers or views.
- `crates/dsp` and `voicebox/` are vendored. Change them freely, but record notable divergence in docs/Licensing.md.
- Do not add dependencies without saying why std or an existing crate is not enough.
- No fake successful capture, generation, export or agent connection. Sample visuals must be labeled.
- Never send credentials or browser session data through MCP, project JSON, logs or source control.

## Licensing
- This is a commercial product. Before adding a dependency, model or model weight, check its licence
  against docs/Licensing.md. No GPL/AGPL code linked into the shipped app, no non-commercial weights.

## Workflow
- New machine or missing tools? `scripts/bootstrap.sh`. Tool versions live in `.mise.toml`.
- Run things through `cargo x` (see docs/commands.md); a new everyday command goes in
  `xtask/src/main.rs` and docs/commands.md.
- Work lands on `main` by direct push, one commit per piece of work. No pull requests unless asked.
- Voicebox runs headless: use its Python backend (models, TTS, transcription) and port its good
  patterns, but never build on its React/Tauri UI. The studio's UI is our own Rust UI.

## Roadmap and bug fixes
- Reserve GitHub Issues for roadmap work. When you find a bug, fix it directly, add a focused
  regression check, run `cargo x check` and land the fix on main in its own commit. Do not open a
  bug issue. Report any blocker if the fix cannot be verified or landed.
- For roadmap work, read the issue and comments, verify prerequisites on main and check for an
  active claim. If choosing work, pick an unclaimed, unblocked issue from docs/Roadmap.md.
- Claim it with a short comment naming the agent and scope. Recheck for competing claims before
  editing. If blocked, leave a handoff describing remaining work and release the claim.
- Verify the acceptance criteria and update README.md and docs/Architecture.md when behavior changes.
  Include `Closes #N` in the roadmap commit. Confirm it reached main and the issue closed, then
  report the commit and checks on the issue. Leave incomplete work open.

## Verification
- This is a proof of concept. `cargo x check` (format, clippy, our crates' tests) must pass before
  you say a change is done; keep it fast.
- Add a few tests for what must not break and for math (DSP, timing, edits); not one per path.
- Test behavior and failure boundaries, not implementation details. Keep Cargo.lock committed.
- When changing a stored format, bump its schema version, add migration tests, and never rewrite newer files.
