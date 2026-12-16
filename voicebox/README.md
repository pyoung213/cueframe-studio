# voicebox (voice engine)

This folder is the Python voice engine from [jamiepine/voicebox](https://github.com/jamiepine/voicebox) (MIT, see
`LICENSE`), with its React, web and Tauri apps removed. Cueframe Studio's Rust app starts it in the background and
talks to it over `http://127.0.0.1:17493`. Nobody runs it as an app.

It is temporary: speech generation stays here until a Rust voice-cloning model with a commercial license replaces it,
then this folder goes. See `../docs/Roadmap.md`.

- Set up: `cargo x setup` (from the repo root) builds `backend/venv`.
- Run by hand for debugging: `cargo x voice`.
- Cueframe's own routes: `backend/routes/narration.py` and `backend/services/narration.py`.
