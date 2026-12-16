# Cueframe Studio contributor instructions

## Working style
- Work on main when the user authorizes it. Never use codex/ or claude/ branch prefixes.
- Prefer the smallest complete change. No abstractions for hypothetical implementations.
- Read README.md and docs/Architecture.md first. docs/Roadmap.md is future work, not implemented features.
- Keep the UI clean and simple: one timeline, one inspector, few modes. Add a control only when a user needs it.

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

## Verification
- Run `cargo test --workspace` and `cargo clippy --workspace --all-targets` for Rust changes.
- Test behavior and failure boundaries, not implementation details. Keep Cargo.lock committed.
- When changing a stored format, bump its schema version, add migration tests, and never rewrite newer files.
