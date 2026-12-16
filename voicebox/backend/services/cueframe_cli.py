"""Calls the studio's Rust `cueframe` tool, which owns performance rules and narration rendering.

The tool reads one JSON request on stdin and answers with one JSON object. Its location is
``CUEFRAME_CLI``; in the installed app it is the sidecar beside the frozen voice engine; in
development it is the workspace build next to this repository.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

_REPO_ROOT = Path(__file__).resolve().parents[3]
_TIMEOUT_S = 120


class CueframeError(Exception):
    """The tool refused the request; the message is written for people."""


def cli_path() -> Path:
    configured = os.environ.get("CUEFRAME_CLI", "").strip()
    name = "cueframe.exe" if sys.platform == "win32" else "cueframe"
    if configured:
        candidates = [Path(configured)]
    elif getattr(sys, "frozen", False):
        candidates = [Path(sys.executable).parent / name]
    else:
        candidates = [_REPO_ROOT / "target" / "release" / name, _REPO_ROOT / "target" / "debug" / name]
    for candidate in candidates:
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise RuntimeError(
        "The cueframe tool is missing. Build it with `cargo build -p cueframe-cli` or set CUEFRAME_CLI to its path."
    )


def call(command: str, request: dict[str, Any]) -> dict[str, Any]:
    result = subprocess.run(
        [str(cli_path()), command],
        input=json.dumps(request),
        capture_output=True,
        text=True,
        timeout=_TIMEOUT_S,
        check=False,
    )
    try:
        answer = json.loads(result.stdout)
    except ValueError:
        raise RuntimeError(f"The cueframe tool failed: {result.stderr.strip()[:300] or 'no output'}") from None
    if result.returncode != 0:
        raise CueframeError(answer.get("error") or "The cueframe tool failed.")
    return answer
