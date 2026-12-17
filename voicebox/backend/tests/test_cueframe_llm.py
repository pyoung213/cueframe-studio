"""Cueframe Studio: LLM from the environment, reasoning-model requests and transcript correction."""

import pytest

from backend.backends import env_llm_config, get_llm_backend, reset_backends, set_llm_config
from backend.backends.openai_compat_backend import OpenAICompatLLMBackend
from backend.services import refinement
from backend.tests.test_openai_compat_backend import FakeOpenAIServer, _chat_reply

ENV_NAMES = (
    "CUEFRAME_LLM_ENDPOINT",
    "CUEFRAME_LLM_MODEL",
    "CUEFRAME_LLM_API_KEY",
    "AZURE_OPENAI_ENDPOINT",
    "AZURE_OPENAI_API_KEY",
    "CUEFRAME_TRANSCRIBE_MODEL",
)


@pytest.fixture(autouse=True)
def _clean(monkeypatch):
    for name in ENV_NAMES:
        monkeypatch.delenv(name, raising=False)
    reset_backends()
    yield
    reset_backends()


def test_azure_environment_builds_the_v1_endpoint_and_wins_over_saved_settings(monkeypatch):
    monkeypatch.setenv("AZURE_OPENAI_ENDPOINT", "https://example.services.ai.azure.com/")
    monkeypatch.setenv("AZURE_OPENAI_API_KEY", "azure-key")
    assert env_llm_config() is None, "a deployment name is required"
    monkeypatch.setenv("CUEFRAME_LLM_MODEL", "gpt-5.4-mini")
    assert env_llm_config() == ("https://example.services.ai.azure.com/openai/v1", "gpt-5.4-mini", "azure-key")

    set_llm_config("https://saved.example/v1", "saved-model", "saved-key")
    backend = get_llm_backend()
    assert isinstance(backend, OpenAICompatLLMBackend)
    assert (backend.endpoint, backend.model, backend.api_key) == env_llm_config()


def test_an_endpoint_that_is_not_https_is_ignored(monkeypatch):
    monkeypatch.setenv("CUEFRAME_LLM_ENDPOINT", "AZURE_OPENAI_ENDPOINT=https://typo.example")
    monkeypatch.setenv("CUEFRAME_LLM_MODEL", "m")
    assert env_llm_config() is None


@pytest.mark.asyncio
async def test_reasoning_models_get_max_completion_tokens_and_no_temperature():
    def script(_path, _headers, body):
        if "max_tokens" in body or "temperature" in body:
            return 400, {"error": {"message": "Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead."}}
        return _chat_reply("Fixed.")

    with FakeOpenAIServer(script) as server:
        backend = OpenAICompatLLMBackend(endpoint=server.base_url, model="gpt-5.4-mini", api_key="k")
        assert await backend.generate(prompt="a", max_tokens=100, temperature=0.2) == "Fixed."
        assert await backend.generate(prompt="b", max_tokens=100, temperature=0.2) == "Fixed."

    first_try, retry, second_call = (r["body"] for r in server.requests)
    assert first_try["max_tokens"] == 100
    assert retry == {**retry, "max_completion_tokens": 2048} and "temperature" not in retry
    assert "max_tokens" not in second_call, "the switch is remembered"


@pytest.mark.asyncio
async def test_other_errors_are_not_retried():
    with FakeOpenAIServer(lambda *_: (400, {"error": {"message": "Bad request"}})) as server:
        backend = OpenAICompatLLMBackend(endpoint=server.base_url, model="m")
        with pytest.raises(RuntimeError, match="HTTP 400"):
            await backend.generate(prompt="a")
    assert len(server.requests) == 1


@pytest.mark.asyncio
async def test_reference_correction_keeps_every_spoken_word(monkeypatch):
    with FakeOpenAIServer(lambda *_: _chat_reply("  Um, welcome to Cueframe.  ")) as server:
        monkeypatch.setenv("CUEFRAME_LLM_ENDPOINT", server.base_url.replace("http://127.0.0.1", "http://localhost"))
        monkeypatch.setenv("CUEFRAME_LLM_MODEL", "m")
        text, model = await refinement.correct_reference_transcript("um welcome to cue frame", "en")

    assert (text, model) == ("Um, welcome to Cueframe.", "m")
    system = server.requests[0]["body"]["messages"][0]["content"]
    assert "word for word" in system and "Keep every spoken word" in system and "'en'" in system
    assert server.requests[0]["body"]["messages"][-1] == {"role": "user", "content": "um welcome to cue frame"}


@pytest.mark.asyncio
async def test_an_empty_correction_is_an_error(monkeypatch):
    with FakeOpenAIServer(lambda *_: _chat_reply("   ")) as server:
        monkeypatch.setenv("CUEFRAME_LLM_ENDPOINT", server.base_url.replace("http://127.0.0.1", "http://localhost"))
        monkeypatch.setenv("CUEFRAME_LLM_MODEL", "m")
        with pytest.raises(ValueError):
            await refinement.correct_reference_transcript("hello")


def test_transcription_deployment_shares_the_llm_endpoint_and_key(monkeypatch):
    from backend.backends import env_stt_config

    monkeypatch.setenv("AZURE_OPENAI_ENDPOINT", "https://example.services.ai.azure.com")
    monkeypatch.setenv("AZURE_OPENAI_API_KEY", "azure-key")
    assert env_stt_config() is None, "Whisper stays in charge until a deployment is named"
    monkeypatch.setenv("CUEFRAME_TRANSCRIBE_MODEL", "gpt-4o-transcribe")
    assert env_stt_config() == ("https://example.services.ai.azure.com/openai/v1", "gpt-4o-transcribe", "azure-key")


@pytest.mark.asyncio
async def test_hosted_transcription_asks_for_every_word_and_reports_failures(tmp_path):
    import httpx

    from backend.services import hosted_transcribe

    sample = tmp_path / "voice.wav"
    sample.write_bytes(b"RIFF")
    seen = []

    def reply(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        if len(seen) == 1:
            return httpx.Response(200, json={"text": " Um, hello there. "})
        return httpx.Response(401, json={"error": {"message": "Access denied"}})

    config = ("https://example/openai/v1", "gpt-4o-transcribe", "key")
    transport = httpx.MockTransport(reply)
    assert await hosted_transcribe.transcribe(str(sample), config, "en", transport) == "Um, hello there."
    body = seen[0].read().decode(errors="ignore")
    assert seen[0].url.path == "/openai/v1/audio/transcriptions"
    assert seen[0].headers["Authorization"] == "Bearer key"
    assert "gpt-4o-transcribe" in body and "word for word" in body
    with pytest.raises(RuntimeError, match="HTTP 401.*Access denied"):
        await hosted_transcribe.transcribe(str(sample), config, None, transport)
