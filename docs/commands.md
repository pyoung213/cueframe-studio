# Commands

Everything runs through `cargo x <task>` (the `xtask` crate; `.cargo/config.toml` defines the alias).
Tools come from `.mise.toml`, installed by `scripts/bootstrap.sh`.

| Command | What it does |
|---|---|
| `scripts/bootstrap.sh` | Installs mise (Homebrew, else mise.run), then Rust from `rust-toolchain.toml` and Python 3.12, uv and FFmpeg (for video) from `.mise.toml`, then runs `mise run install`, which is `cargo x setup`. Run it again after pulling a tool bump |
| `scripts/render-icons.sh` | Renders the app icon PNGs, the logo and `Cueframe.icns` from the SVGs in `assets/brand`. Run it after changing the artwork |
| `cargo x setup` | Creates `voicebox/backend/venv` with uv on Python 3.12 (recreating it on the wrong version) and installs the voice engine's requirements: CUDA or ROCm PyTorch on Linux machines with those GPUs, MLX on Apple Silicon, Qwen3-TTS, and pytest. Then builds the `cueframe` tool the engine calls |
| `cargo x app` | Builds the `cueframe` tool and runs Cueframe Studio. The app starts the voice engine (`voicebox/backend/venv`, port 17493, `voicebox/data`) unless one is already answering, logs it to `cueframe-voice-engine.log` in the temp folder, and stops it on quit; the engine also exits within seconds if the app dies |
| `cargo x install` | Builds the release app and puts it at `~/Applications/Cueframe Studio.app` (`--to <folder>` for another place), the one copy to open from Finder or with `open "$HOME/Applications/Cueframe Studio.app"`. Run it again to upgrade. The new app must start and name its build before it takes the old one's place, and a copy this command didn't make is never replaced. A copy that is open keeps running and offers **Relaunch**. Signed for this Mac only, and macOS may ask for the microphone again after an upgrade. The voice engine and FFmpeg still come from this checkout and its tools, so keep the checkout. macOS only |
| `cargo x voice` | Builds the `cueframe` tool and runs the voice engine headless on http://localhost:17493 with reload; API docs at http://localhost:17493/docs |
| `cueframe mcp` | The stdio MCP server for agents. Run by an MCP client while Studio is open (see the README's Agents section); `CUEFRAME_MCP_FILE` points it at another Studio's connection file |
| `cargo x check` | `cargo fmt --check`, clippy with warnings as errors, `cargo x licenses`, and the tests of `cueframe-core`, `cueframe-stt`, `cueframe-audio`, `cueframe-cli`, `cueframe-studio` and `xtask`. `--all` also runs the vendored `dsp` crate's parity suite, which is slow |
| `cargo x screens` | Draws the editor in memory (empty, finished, selected, automation at 2×, both drawers, smallest window) and compares it with the reviewed pictures in `crates/app/screens`. Averaged areas absorb font smoothing; a missing or moved control fails, with the differing areas outlined in `target/screens`. After an intended change, look at the new pictures, then run it with `--accept` and commit them. The pictures are from macOS: other systems still draw every state but print `SKIPPED` instead of comparing. In CI run it after `cargo x check`, and keep `target/screens` when it fails |
| `cargo x licenses` | Lists the licences of every third-party crate compiled into `cueframe-studio` and `cueframe` on any target, and fails on a release blocker: no SPDX licence, or no choice of licences that are all on docs/Licensing.md's allowed list. `cargo x check` runs it |
| `cargo x stt-check` | Speaks `fixtures/speech/reference.txt` with macOS `say`, joins the English passages twice over into a 68 s recording, adds silence and hiss, and transcribes all of it with `cueframe-stt` (release build). Fails on a word error rate over 5% (English) or 25% (other languages), a wrongly detected language, words out of order or past the end, a passage whose start is not heard where it is, or any word in silence or hiss. Downloads `openai/whisper-base` to `target/stt-check` unless `--model <folder>` names one. Set `CUEFRAME_STT_MODEL` to that folder to also run Studio's on-device test |
| `cargo x test` | Every Rust test and the voice engine's Cueframe tests (`voicebox/backend/tests/test_cueframe_*`) |

The project is a proof of concept: tests cover what must not break and the math (DSP, timing,
performance edits), not every path. Voicebox runs headless; its React and Tauri UI are not built,
run or checked.
