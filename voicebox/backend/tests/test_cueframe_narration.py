"""Cueframe Studio narration: abilities per engine, the cueframe tool, and rendering takes into one generation."""

import asyncio
import sys
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import pytest
import soundfile as sf
from sqlalchemy import create_engine
from sqlalchemy.orm import sessionmaker

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import backend.app  # noqa: F401
from backend import config
from backend.database import Base, Generation as DBGeneration, VoiceProfile
from backend.services import cueframe_cli, narration

pytestmark = pytest.mark.skipif(
    not any(p.is_file() for p in (Path(__file__).resolve().parents[3] / "target").glob("*/cueframe")),
    reason="build the cueframe tool first: cargo build -p cueframe-cli",
)


def test_abilities_follow_the_engine():
    turbo = narration.performance_abilities("chatterbox_turbo", None)
    assert "laugh" in turbo["tags"] and "angry" in turbo["tags"] and turbo["instruct"] is False
    qwen = narration.performance_abilities("qwen_custom_voice", "1.7B")
    assert qwen == {"tags": [], "instruct": True}
    assert narration.performance_abilities("qwen", "1.7B") == {"tags": [], "instruct": False}


def _performance():
    made = cueframe_cli.call("performance-edit", {"edit": {"from_text": "Hello there. Sad news."}})["performance"]
    styled = cueframe_cli.call(
        "performance-edit",
        {"performance": made, "edit": {"style_range": {"start": 13, "end": 22, "style": {"emotion": "sad", "pitch_semitones": -2}}}},
    )["performance"]
    return cueframe_cli.call("performance-edit", {"performance": styled, "edit": {"insert_cue": {"at": 13, "cue": {"cue": "pause", "ms": 500}}}})["performance"]


def test_tool_errors_reach_people_as_cueframe_errors():
    with pytest.raises(cueframe_cli.CueframeError, match="Select some words"):
        cueframe_cli.call("performance-edit", {"performance": _performance(), "edit": {"style_range": {"start": 5, "end": 500, "style": {}}}})


def test_compile_uses_prose_for_qwen_and_reports_tags_it_lacks():
    compiled = narration.compile_performance(_performance(), "qwen_custom_voice", "1.7B")
    assert compiled["takes"] == [
        {"kind": "speak", "text": "Hello there.", "pitch_semitones": 0.0},
        {"kind": "silence", "ms": 500},
        {"kind": "speak", "text": "Sad news.", "instruct": "Speak in a sad, subdued tone.", "pitch_semitones": -2.0},
    ]
    assert narration.compile_performance(_performance(), "chatterbox_turbo", None)["unsupported"] == ["sad"]


@pytest.fixture
def studio(tmp_path, monkeypatch):
    """A fresh database and data folder, with synthesis faked as one second of tone per take."""
    from backend import backends
    from backend.utils import chunked_tts

    engine = create_engine(f"sqlite:///{tmp_path / 'test.db'}")
    Base.metadata.create_all(bind=engine)
    session_local = sessionmaker(autocommit=False, autoflush=False, bind=engine)
    db = session_local()
    db.add(VoiceProfile(id="p", name="Narrator", language="en"))
    db.add(DBGeneration(id="g", profile_id="p", text="x", language="en", audio_path="", duration=0, status="generating"))
    db.commit()
    db.close()

    monkeypatch.setattr(config, "_data_dir", tmp_path)
    monkeypatch.setattr(narration, "get_db", lambda: iter([session_local()]))
    monkeypatch.setattr(narration, "_notify_speak_end", lambda *_a, **_k: None)
    monkeypatch.setattr(narration, "release_generation_memory", lambda _m: None)
    monkeypatch.setattr(backends, "get_tts_backend_for_engine", lambda _e: SimpleNamespace(is_loaded=lambda: True))

    async def nothing(*_a, **_k):
        return {}

    calls = []

    async def fake_generate(_model, text, _prompt, **kwargs):
        calls.append((text, kwargs.get("instruct")))
        t = np.arange(24_000) / 24_000
        return (0.3 * np.sin(2 * np.pi * 220 * t)).astype(np.float32), 24_000

    monkeypatch.setattr(backends, "load_engine_model", nothing)
    monkeypatch.setattr(narration.profiles, "create_voice_prompt_for_profile", nothing)
    monkeypatch.setattr(chunked_tts, "generate_chunked_for_engine", fake_generate)

    return SimpleNamespace(session=session_local, calls=calls)


def test_run_narration_synthesizes_each_take_and_saves_one_joined_generation(studio):
    session_local, calls = studio.session, studio.calls
    takes = narration.compile_performance(_performance(), "qwen_custom_voice", "1.7B")["takes"]
    asyncio.run(
        narration.run_narration(
            generation_id="g", profile_id="p", takes=takes, language="en",
            engine="qwen_custom_voice", model_size="1.7B", seed=None,
        )
    )

    assert calls == [("Hello there.", None), ("Sad news.", "Speak in a sad, subdued tone.")]
    db = session_local()
    row = db.query(DBGeneration).filter_by(id="g").one()
    assert row.status == "completed", row.error
    assert row.duration == pytest.approx(2.5, abs=0.01)
    audio, rate = sf.read(config.resolve_storage_path(row.audio_path) if hasattr(config, "resolve_storage_path") else row.audio_path)
    assert rate == 24_000 and len(audio) == 60_000
    assert np.all(audio[24_000:36_000] == 0), "the pause is silent"
    db.close()


def test_tone_renders_from_the_clean_take_and_replaces_itself(studio):
    from backend.services import versions

    takes = narration.compile_performance(_performance(), "qwen_custom_voice", "1.7B")["takes"]
    warm = {"warmth": 0.8, "clarity": 0.0, "air": 0.0, "evenness": 0.5}
    asyncio.run(
        narration.run_narration(
            generation_id="g", profile_id="p", takes=takes, language="en",
            engine="qwen_custom_voice", model_size="1.7B", seed=None, tone=warm,
        )
    )
    db = studio.session()
    row = db.query(DBGeneration).filter_by(id="g").one()
    assert row.status == "completed", row.error
    first = versions.get_default_version("g", db)
    assert narration.tone_of(first) == warm and row.audio_path == first.audio_path
    clean, _ = sf.read(config.resolve_storage_path(versions.list_versions("g", db)[0].audio_path))
    toned, _ = sf.read(config.resolve_storage_path(first.audio_path))
    assert len(toned) == len(clean) and not np.allclose(toned, clean)

    bright = {"warmth": -0.5, "clarity": 1.0, "air": 1.0, "evenness": 0.0}
    second = narration.apply_tone("g", bright, db)
    kept = versions.list_versions("g", db)
    assert [narration.tone_of(v) for v in kept] == [None, bright], "one clean take, one tone version"
    assert second.source_version_id == kept[0].id and second.is_default
    assert not config.resolve_storage_path(first.audio_path).exists(), "the replaced render is deleted"

    with pytest.raises(cueframe_cli.CueframeError, match="Warmth"):
        narration.apply_tone("g", {"warmth": 3}, db)
    assert len(versions.list_versions("g", db)) == 2
    db.close()
