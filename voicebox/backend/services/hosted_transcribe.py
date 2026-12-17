"""Cueframe Studio: transcription by a hosted OpenAI-compatible deployment (Azure OpenAI and others).

Used for voice samples when ``CUEFRAME_TRANSCRIBE_MODEL`` is set (see ``env_stt_config``). The
transcript must match the recording word for word for cloning, so the prompt asks for fillers,
repeats and false starts to be kept.
"""

from pathlib import Path
from typing import Optional

import httpx

from ..utils.redact import redact_urls_in_text

TIMEOUT_SECONDS = 120.0

VERBATIM_PROMPT = (
    "Transcribe exactly what is said, word for word. Keep fillers such as um and uh, "
    "repeated words and false starts. Use normal punctuation."
)


async def transcribe(
    path: str,
    config: tuple[str, str, Optional[str]],
    language: Optional[str] = None,
    transport: Optional[httpx.AsyncBaseTransport] = None,
) -> str:
    """The text of the recording at ``path``. Raises ``RuntimeError`` with the server's reason."""
    endpoint, model, api_key = config
    headers = {"Authorization": f"Bearer {api_key}"} if api_key else {}
    data = {"model": model, "response_format": "json", "prompt": VERBATIM_PROMPT}
    if language:
        data["language"] = language
    file = Path(path)
    async with httpx.AsyncClient(timeout=TIMEOUT_SECONDS, transport=transport) as client:
        try:
            response = await client.post(
                f"{endpoint}/audio/transcriptions",
                headers=headers,
                data=data,
                files={"file": (file.name, file.read_bytes(), "audio/wav")},
            )
        except httpx.RequestError as exc:
            raise RuntimeError(f"The transcription service is not answering: {redact_urls_in_text(str(exc))}") from None
    if response.status_code != 200:
        try:
            reason = response.json()["error"]["message"]
        except (ValueError, KeyError, TypeError):
            reason = response.text[:200]
        raise RuntimeError(f"Transcription by {model} failed (HTTP {response.status_code}): {reason}")
    text = (response.json().get("text") or "").strip()
    if not text:
        raise RuntimeError(f"{model} heard no speech in the recording.")
    return text
