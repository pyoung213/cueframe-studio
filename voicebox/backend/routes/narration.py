"""Narration endpoints: edit a performance, see what a voice can perform, and generate it.

Performance rules live in the Rust `cueframe` tool; these routes only adapt them to HTTP.
"""

import uuid
from typing import Any, Optional

from fastapi import APIRouter, Depends, HTTPException
from pydantic import BaseModel, Field
from sqlalchemy.orm import Session

from .. import models
from ..database import get_db
from ..services import history, narration, profiles
from ..services.cueframe_cli import CueframeError
from ..services.task_queue import enqueue_generation
from ..utils.tasks import get_task_manager
from .generations import _check_controls, _resolve_generation_engine, _resolve_generation_model_size

router = APIRouter()


class NarrationEditRequest(BaseModel):
    performance: Optional[dict[str, Any]] = None
    edit: dict[str, Any]


class NarrationVoice(BaseModel):
    profile_id: str
    engine: Optional[str] = None
    model_size: Optional[str] = None
    language: str = "en"


class NarrationCompileRequest(NarrationVoice):
    performance: dict[str, Any]


class NarrationGenerateRequest(NarrationVoice):
    performance: dict[str, Any]
    seed: Optional[int] = Field(None, ge=0)
    tone: Optional[dict[str, Any]] = None


class ToneRequest(BaseModel):
    tone: dict[str, Any]


def _tool(fn, *args):
    try:
        return fn(*args)
    except CueframeError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from None
    except RuntimeError as exc:
        raise HTTPException(status_code=503, detail=str(exc)) from None


async def _voice(body: NarrationVoice, text: str, db: Session):
    """The profile, engine and size this narration will use, checked like a normal generation."""
    profile = await profiles.get_profile(body.profile_id, db)
    if not profile:
        raise HTTPException(status_code=404, detail="Profile not found")
    fields = {"profile_id": body.profile_id, "text": text, "language": body.language, "engine": body.engine}
    if body.model_size:
        fields["model_size"] = body.model_size
    try:
        request = models.GenerationRequest(**fields)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from None
    engine = _resolve_generation_engine(request, profile)
    try:
        profiles.validate_profile_engine(profile, engine)
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from None
    model_size = _resolve_generation_model_size(request, profile, engine)
    _check_controls(request, profile, engine, model_size)
    return request, engine, model_size


@router.post("/narration/edit")
async def edit_performance(body: NarrationEditRequest):
    """Apply one edit (from_text, style_range, insert_cue, remove_cue) and return the new performance."""
    from ..services import cueframe_cli

    return _tool(cueframe_cli.call, "performance-edit", {"performance": body.performance, "edit": body.edit})


@router.post("/narration/compile")
async def compile_narration(body: NarrationCompileRequest, db: Session = Depends(get_db)):
    """The takes this voice would synthesize, and the marks it cannot perform."""
    text = _performance_text(body.performance)
    _, engine, model_size = await _voice(body, text, db)
    compiled = _tool(narration.compile_performance, body.performance, engine, model_size)
    return {"engine": engine, **compiled}


def _performance_text(performance: dict[str, Any]) -> str:
    parts = performance.get("parts") if isinstance(performance, dict) else None
    text = "".join(p.get("text", "") for p in parts or [] if isinstance(p, dict) and p.get("kind") == "text")
    if not text.strip():
        raise HTTPException(status_code=400, detail="Write some narration first.")
    return text


@router.post("/narration/generate", response_model=models.GenerationResponse)
async def generate_narration(body: NarrationGenerateRequest, db: Session = Depends(get_db)):
    """Queue a narration; it appears in history like any generation."""
    from ..backends import engine_has_model_sizes
    from ..services.readiness import require_speech_model_downloaded

    text = _performance_text(body.performance)
    request, engine, model_size = await _voice(body, text, db)
    compiled = _tool(narration.compile_performance, body.performance, engine, model_size)
    if not any(take["kind"] == "speak" for take in compiled["takes"]):
        raise HTTPException(status_code=400, detail="Nothing to say: add some words.")
    tone = _checked_tone(body.tone) if body.tone is not None else None
    require_speech_model_downloaded(engine, model_size)

    generation_id = str(uuid.uuid4())
    generation = await history.create_generation(
        profile_id=body.profile_id,
        text=text,
        language=request.language,
        audio_path="",
        duration=0,
        seed=body.seed,
        db=db,
        generation_id=generation_id,
        status="generating",
        engine=engine,
        model_size=model_size if engine_has_model_sizes(engine) else None,
        source="narration",
    )
    get_task_manager().start_generation(task_id=generation_id, profile_id=body.profile_id, text=text)
    enqueue_generation(
        generation_id,
        narration.run_narration(
            generation_id=generation_id,
            profile_id=body.profile_id,
            takes=compiled["takes"],
            language=request.language,
            engine=engine,
            model_size=model_size,
            seed=body.seed,
            tone=tone,
        ),
    )
    return generation


def _checked_tone(tone: Optional[dict[str, Any]]) -> dict[str, Any]:
    from ..services import cueframe_cli

    return _tool(cueframe_cli.call, "tone", {"tone": tone} if tone is not None else {})["tone"]


@router.get("/narration/tone")
async def default_tone():
    """The tone a new voice track starts with."""
    return {"tone": _checked_tone(None)}


@router.put("/narration/{generation_id}/tone", response_model=models.GenerationVersionResponse)
async def set_generation_tone(generation_id: str, body: ToneRequest, db: Session = Depends(get_db)):
    """Re-render a finished generation's clean take with new tone knobs, without synthesizing again."""
    generation = await history.get_generation(generation_id, db)
    if not generation:
        raise HTTPException(status_code=404, detail="Generation not found")
    if (generation.status or "completed") != "completed":
        raise HTTPException(status_code=409, detail="Wait for this generation to finish first.")
    tone = _checked_tone(body.tone)
    try:
        # The chain renders far faster than real time; keep the session on this thread.
        return narration.apply_tone(generation_id, tone, db)
    except ValueError as exc:
        raise HTTPException(status_code=409, detail=str(exc)) from None
    except CueframeError as exc:
        raise HTTPException(status_code=500, detail=str(exc)) from None
