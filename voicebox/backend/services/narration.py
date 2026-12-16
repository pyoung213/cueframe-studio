"""Narration: a performed line rendered as several takes, joined into one generation."""

from __future__ import annotations

import asyncio
import tempfile
import time
import traceback
from pathlib import Path
from typing import Any, Optional

from ..database import get_db
from ..utils.tasks import get_task_manager
from . import cueframe_cli, history, profiles
from .generation import (
    _notify_speak_end,
    _record_generation_time,
    _save_generate,
    describe_generation_error,
    release_generation_memory,
)


def performance_abilities(engine: str, model_size: Optional[str]) -> dict[str, Any]:
    """What this engine and size can perform, in the shape the cueframe tool reads."""
    from ..backends import get_tts_model_configs
    from .engine_capabilities import ENGINE_PARALINGUISTIC_TAGS, INSTRUCT_STYLES

    models = [c for c in get_tts_model_configs() if c.engine == engine]
    sized = [c for c in models if c.model_size == model_size] or models
    instruct = INSTRUCT_STYLES.get(engine) == "prose" and any(c.supports_instruct for c in sized)
    return {"tags": list(ENGINE_PARALINGUISTIC_TAGS.get(engine, ())), "instruct": instruct}


TONE_EFFECT = "cueframe_tone"
"""Effect type marking a generation version rendered through the hidden tone chain."""


def tone_of(version) -> Optional[dict]:
    """The tone knobs a version was rendered with, if it is a tone version."""
    chain = version.effects_chain or []
    first = chain[0] if len(chain) == 1 else None
    if first is None:
        return None
    effect = first if isinstance(first, dict) else first.model_dump()
    return effect.get("params") if effect.get("type") == TONE_EFFECT else None


def apply_tone(generation_id: str, tone: dict, db):
    """Render the generation's clean take through the tone chain as its new default version.

    Earlier tone versions are replaced, so moving a knob never piles up versions.
    """
    import uuid

    from .. import config
    from . import versions as versions_mod

    existing = versions_mod.list_versions(generation_id, db)
    clean = next((v for v in existing if not v.effects_chain), None)
    if clean is None:
        raise ValueError("This generation has no clean take to tone.")
    source = config.resolve_storage_path(clean.audio_path)
    if source is None or not source.is_file():
        raise ValueError("The clean take's audio file is missing.")

    out = config.get_generations_dir() / f"{generation_id}_tone_{uuid.uuid4().hex[:8]}.wav"
    cueframe_cli.call("tone-render", {"input": str(source), "out": str(out), "tone": tone})
    try:
        version = versions_mod.create_version(
            generation_id=generation_id,
            label="tone",
            audio_path=config.to_storage_path(out),
            db=db,
            effects_chain=[{"type": TONE_EFFECT, "enabled": True, "params": tone}],
            is_default=True,
            source_version_id=clean.id,
        )
    except Exception:
        out.unlink(missing_ok=True)
        raise
    for old in existing:
        if tone_of(old) is not None:
            versions_mod.delete_version(old.id, db)
    return version


def compile_performance(performance: dict, engine: str, model_size: Optional[str]) -> dict[str, Any]:
    return cueframe_cli.call(
        "performance-compile",
        {"performance": performance, "abilities": performance_abilities(engine, model_size)},
    )


async def run_narration(
    *,
    generation_id: str,
    profile_id: str,
    takes: list[dict],
    language: str,
    engine: str,
    model_size: Optional[str],
    seed: Optional[int],
    tone: Optional[dict] = None,
) -> None:
    """Synthesize each take, render them with pitch and gaps, and persist one generation.

    The clean render is kept as the original version; with a tone, the toned render becomes
    the default, so the knobs can change later without synthesizing again.
    """
    from ..backends import engine_needs_trim, engine_retries_runaway, get_tts_backend_for_engine, load_engine_model
    from ..utils.audio import has_tts_runaway, load_audio, normalize_audio, save_audio, trim_tts_output
    from ..utils.chunked_tts import generate_chunked_for_engine

    task_manager = get_task_manager()
    bg_db = next(get_db())
    tts_model = None
    started = time.monotonic()
    try:
        tts_model = get_tts_backend_for_engine(engine)
        if not tts_model.is_loaded():
            await history.update_generation_status(generation_id, "loading_model", bg_db)
        await load_engine_model(engine, model_size)
        voice_prompt = await profiles.create_voice_prompt_for_profile(profile_id, bg_db, use_cache=True, engine=engine)
        await history.update_generation_status(generation_id, "generating", bg_db)

        with tempfile.TemporaryDirectory(prefix="narration-") as workdir:
            pieces: list[dict] = []
            sample_rate = None
            for index, take in enumerate(takes):
                if take["kind"] == "silence":
                    pieces.append({"silence_ms": take["ms"]})
                    continue
                audio, sample_rate = await generate_chunked_for_engine(
                    tts_model,
                    take["text"],
                    voice_prompt,
                    engine=engine,
                    language=language,
                    seed=seed,
                    instruct=take.get("instruct"),
                    trim_fn=trim_tts_output if engine_needs_trim(engine) else None,
                    runaway_detector=has_tts_runaway if engine_retries_runaway(engine) else None,
                )
                path = Path(workdir) / f"take-{index}.wav"
                save_audio(audio, str(path), sample_rate)
                pieces.append({"wav": str(path), "pitch_semitones": take.get("pitch_semitones", 0.0)})

            rendered = Path(workdir) / "narration.wav"
            result = await asyncio.to_thread(cueframe_cli.call, "narration-render", {"pieces": pieces, "out": str(rendered)})
            audio, sample_rate = load_audio(str(rendered), sample_rate=result["sample_rate"])

        audio = normalize_audio(audio)
        final_path = _save_generate(
            generation_id=generation_id,
            audio=audio,
            sample_rate=sample_rate,
            effects_chain=None,
            save_audio=save_audio,
            db=bg_db,
        )
        if tone is not None:
            final_path = apply_tone(generation_id, tone, bg_db).audio_path
        _record_generation_time(generation_id, time.monotonic() - started, bg_db, sample_rate=sample_rate)
        await history.update_generation_status(
            generation_id=generation_id,
            status="completed",
            db=bg_db,
            audio_path=final_path,
            duration=len(audio) / sample_rate,
        )
    except asyncio.CancelledError:
        await history.update_generation_status(generation_id=generation_id, status="failed", db=bg_db, error="Generation cancelled")
        _notify_speak_end(generation_id, status="cancelled")
    except Exception as e:
        traceback.print_exc()
        error = str(e) if isinstance(e, cueframe_cli.CueframeError) else describe_generation_error(e, engine, model_size)
        await history.update_generation_status(generation_id=generation_id, status="failed", db=bg_db, error=error)
        _notify_speak_end(generation_id, status="failed")
    else:
        _notify_speak_end(generation_id, status="completed")
    finally:
        task_manager.complete_generation(generation_id)
        bg_db.close()
        release_generation_memory(tts_model)

