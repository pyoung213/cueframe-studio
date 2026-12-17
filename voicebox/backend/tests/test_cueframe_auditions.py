import asyncio
import sys
from pathlib import Path

import pytest
from sqlalchemy import create_engine
from sqlalchemy.orm import Session

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import backend.app  # noqa: F401
from backend import config, models
from backend.database import Base, ProfileSample, VoiceProfile
from backend.services import profiles


@pytest.fixture
def session(tmp_path, monkeypatch):
    monkeypatch.setattr(config, "get_profiles_dir", lambda: tmp_path)
    monkeypatch.setattr(profiles, "clear_profile_cache", lambda _: None)
    engine = create_engine("sqlite://")
    Base.metadata.create_all(engine)
    with Session(engine) as db:
        yield db


def audition(db, name):
    return asyncio.run(profiles.create_profile(models.VoiceProfileCreate(name=name), db, audition=True))


def test_keep_once_and_ignore_late_discard(session):
    voice = audition(session, "Maya")
    assert not asyncio.run(profiles.list_profiles(session))
    with pytest.raises(ValueError):
        profiles.keep_audition(voice.id, session)
    session.add(ProfileSample(profile_id=voice.id, audio_path="sample.wav", reference_text="Hello"))
    session.commit()
    for _ in range(2):
        assert profiles.keep_audition(voice.id, session).id == voice.id
    asyncio.run(profiles.discard_audition(voice.id, session))
    with Session(session.get_bind()) as reopened:
        assert [p.id for p in asyncio.run(profiles.list_profiles(reopened))] == [voice.id]


def test_discard_and_interruption_only_remove_private_auditions(session, tmp_path):
    saved = asyncio.run(profiles.create_profile(models.VoiceProfileCreate(name="Theo"), session))
    hidden = VoiceProfile(name="Dub", dub_project_id="other-project")
    session.add(hidden)
    session.commit()
    first = audition(session, "Trial")
    asyncio.run(profiles.discard_audition(first.id, session))
    assert not (tmp_path / first.id).exists()
    second = audition(session, "Trial")
    asyncio.run(profiles.clear_interrupted_auditions(session))
    assert not (tmp_path / second.id).exists()
    assert {p.id for p in session.query(VoiceProfile)} == {saved.id, hidden.id}


def test_rename_preserves_id_and_metadata_in_another_session(session):
    from backend.routes.profiles import rename_voice

    original = models.VoiceProfileCreate(name="Initial", language="fr", description="Unchanged")
    voice = asyncio.run(profiles.create_profile(original, session))
    asyncio.run(rename_voice(voice.id, models.VoiceProfileCreate(name="New"), session))
    with Session(session.get_bind()) as reopened:
        saved, = asyncio.run(profiles.list_profiles(reopened))
        assert (saved.id, saved.name, saved.language, saved.description) == (voice.id, "New", "fr", "Unchanged")
