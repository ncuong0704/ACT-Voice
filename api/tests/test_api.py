import io
import sqlite3
import time
import wave
from concurrent.futures import ThreadPoolExecutor
from threading import Event
from uuid import uuid4

import pytest
from fastapi.testclient import TestClient


AUTH = {"Authorization": "Bearer test-token"}
TEXT = "Chào bạn hôm nay."
TRANSCRIPT = "Xin chào."


def wav(seconds=1, sample_rate=8_000, sample=b"\x00\x00"):
    output = io.BytesIO()
    with wave.open(output, "wb") as writer:
        writer.setparams((1, 2, sample_rate, 0, "NONE", "not compressed"))
        writer.writeframes(sample * (sample_rate * seconds))
    return output.getvalue()


SOURCE = wav()
GENERATED = wav(sample_rate=24_000, sample=b"\x01\x00")


def generate(text, ref_text, reference, result):
    assert (text, ref_text, reference.read_bytes()) == (TEXT, TRANSCRIPT, SOURCE)
    result.write_bytes(GENERATED)


def client_for(path, backend=generate, **kwargs):
    from voice_api.app import create_app

    app = create_app(token="test-token", data_dir=path, load_adapter=lambda: backend, **kwargs)
    return TestClient(app)


def submit(client, request_id=None, source=SOURCE, **fields):
    data = {"text": TEXT, "ref_text": TRANSCRIPT, "client_request_id": str(request_id or uuid4())}
    data.update(fields)
    return client.post(
        "/v1/generations", headers=AUTH, data=data, files={"voice_reference": ("ref.wav", source, "audio/wav")}
    )


def wait_status(client, job_id, status):
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        response = client.get(f"/v1/jobs/{job_id}", headers=AUTH)
        assert response.status_code == 200, response.text
        body = response.json()
        if body["status"] == status:
            return body
        time.sleep(0.01)
    pytest.fail(f"Expected status {status}, received {body}")


def assert_error(response, http_status, code, retryable=False):
    assert response.status_code == http_status, response.text
    error = response.json()["error"]
    assert error["code"] == code
    assert error["message"]
    assert error["retryable"] is retryable


@pytest.mark.parametrize(
    ("method", "path"),
    [
        ("GET", "/health"),
        ("GET", "/openapi.json"),
        ("POST", "/v1/generations"),
        ("GET", "/v1/jobs/invalid"),
        ("GET", "/v1/jobs/invalid/result"),
        ("POST", "/v1/jobs/invalid/cancel"),
    ],
)
def test_all_endpoints_require_bearer_authentication(tmp_path, method, path):
    with client_for(tmp_path) as client:
        assert_error(client.request(method, path), 401, "unauthorized")
        assert_error(client.request(method, path, headers={"Authorization": "Bearer wrong"}), 401, "unauthorized")


def test_authenticated_job_returns_the_generated_wav(tmp_path):
    with client_for(tmp_path) as client:
        assert client.get("/health", headers=AUTH).json() == {"status": "ok", "clone_options": True, "speech_tags": True, "voice_design": True}
        accepted = submit(client)
        assert accepted.status_code == 202, accepted.text
        assert accepted.json()["status"] == "queued"
        job_id = accepted.json()["job_id"]
        assert wait_status(client, job_id, "succeeded")["error"] is None
        result = client.get(f"/v1/jobs/{job_id}/result", headers=AUTH)
        assert result.status_code == 200
        assert result.headers["content-type"] == "audio/wav"
        assert result.content == GENERATED
        assert all(path.read_bytes() != SOURCE for path in tmp_path.rglob("*.wav"))


def test_worker_recovers_from_a_temporary_claim_failure(tmp_path, monkeypatch):
    from voice_api.jobs import Jobs

    original = Jobs.claim
    failed = False

    def claim(store):
        nonlocal failed
        if not failed:
            failed = True
            raise sqlite3.OperationalError("database is locked")
        return original(store)

    monkeypatch.setattr(Jobs, "claim", claim)
    with client_for(tmp_path) as client:
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            if client.get("/health", headers=AUTH).status_code == 200 and failed:
                break
            time.sleep(0.01)
        accepted = submit(client)
        assert accepted.status_code == 202
        wait_status(client, accepted.json()["job_id"], "succeeded")


def test_unrecoverable_worker_failure_requests_service_shutdown(tmp_path, monkeypatch):
    from voice_api.jobs import Jobs

    shutdown = Event()

    def claim(_store):
        raise RuntimeError("unexpected worker failure")

    monkeypatch.setattr(Jobs, "claim", claim)
    with pytest.raises(RuntimeError, match="unexpected worker failure"):
        with client_for(tmp_path, on_worker_failure=shutdown.set):
            assert shutdown.wait(2)


def test_worker_retries_saving_result_without_generating_again(tmp_path, monkeypatch):
    from voice_api.jobs import Jobs

    original = Jobs.finish
    failed = False
    generations = 0

    def finish(*args, **kwargs):
        nonlocal failed
        if not failed:
            failed = True
            raise sqlite3.OperationalError("database is locked")
        return original(*args, **kwargs)

    def backend(*args):
        nonlocal generations
        generations += 1
        generate(*args)

    monkeypatch.setattr(Jobs, "finish", finish)
    with client_for(tmp_path, backend) as client:
        job_id = submit(client).json()["job_id"]
        wait_status(client, job_id, "succeeded")
        assert generations == 1
        assert client.get(f"/v1/jobs/{job_id}/result", headers=AUTH).content == GENERATED
        assert not list(tmp_path.rglob("*.reference.wav"))


def test_openapi_describes_the_authenticated_upload_and_download(tmp_path):
    with client_for(tmp_path) as client:
        response = client.get("/openapi.json", headers=AUTH)
        assert response.status_code == 200
        schema = response.json()
        assert schema["security"] == [{"BearerAuth": []}]
        assert schema["components"]["securitySchemes"]["BearerAuth"]["scheme"] == "bearer"
        upload = schema["paths"]["/v1/generations"]["post"]["requestBody"]["content"]["multipart/form-data"]
        assert set(upload["schema"]["required"]) == {"text", "client_request_id"}
        clone, design = upload["schema"]["oneOf"]
        assert set(clone["required"]) == {"ref_text", "voice_reference"}
        assert set(design["required"]) == {"voice", "generation_settings"}
        assert upload["schema"]["properties"]["voice_reference"]["format"] == "binary"
        responses = schema["paths"]["/v1/jobs/{job_id}/result"]["get"]["responses"]
        assert "audio/wav" in responses["200"]["content"]


def submit_design(client, request_id=None, **fields):
    data = {"text": TEXT, "client_request_id": str(request_id or uuid4()),
            "generation_settings": '{"instruct":"female, low pitch","language":"vi"}'}
    return client.post("/v1/generations", headers=AUTH, data={**data, **fields},
                       files={"voice": (None, "design")})


def test_design_and_clone_share_queue_and_replay(tmp_path):
    started = Event()
    release = Event()

    def backend(text, ref_text, reference, result, *, options=None):
        if reference is None:
            assert ref_text is None and options == {"instruct": "female, low pitch", "language": "vi"}
            assert not list(tmp_path.rglob("*.reference.wav"))
            started.set()
            assert release.wait(3)
            result.write_bytes(GENERATED)
        else:
            generate(text, ref_text, reference, result)

    with client_for(tmp_path, backend=backend) as client:
        request_id = uuid4()
        design = submit_design(client, request_id)
        assert design.status_code == 202, design.text
        assert started.wait(2)
        try:
            clone = submit(client)
            assert clone.status_code == 202 and clone.json()["status"] == "queued"
            assert submit_design(client, request_id).json()["job_id"] == design.json()["job_id"]
            assert_error(submit(client, request_id), 409, "idempotency_conflict")
        finally:
            release.set()
        for job in (design, clone):
            job_id = job.json()["job_id"]
            wait_status(client, job_id, "succeeded")
            assert client.get(f"/v1/jobs/{job_id}/result", headers=AUTH).content == GENERATED
    with client_for(tmp_path, backend=backend) as client:
        response = submit_design(client, request_id)
        assert response.json()["job_id"] == design.json()["job_id"]
        assert response.json()["status"] == "succeeded"


@pytest.mark.parametrize("fields,code", [
    ({"generation_settings": "{}"}, "invalid_generation_settings"),
    ({"generation_settings": '{"instruct":"male, female"}'}, "invalid_generation_settings"),
    ({"ref_text": TRANSCRIPT}, "invalid_form"),
    ({"text": "Chào [pause] bạn"}, "invalid_speech_tags"),
])
def test_invalid_design_is_rejected_before_generation(tmp_path, fields, code):
    with client_for(tmp_path) as client:
        assert_error(submit_design(client, **fields), 422, code)


def test_clone_options_are_validated_and_preserved_in_the_generation_job(tmp_path):
    seen = []

    def clone(text, ref_text, reference, result, *, options):
        seen.append((text, options))
        generate(TEXT, ref_text, reference, result)

    with client_for(tmp_path, backend=clone) as client:
        assert client.get("/health", headers=AUTH).json()["clone_options"]
        request_id = uuid4()
        accepted = submit(client, request_id, text="[laughter] " + TEXT,
                          generation_settings='{"speed":1.2,"duration":4,"language":"vi","denoise":false}')
        assert accepted.status_code == 202
        wait_status(client, accepted.json()["job_id"], "succeeded")
        assert seen == [("[laughter] " + TEXT, {"duration": 4.0, "language": "vi", "denoise": False})]
        assert_error(submit(client, request_id, text="[laughter] " + TEXT,
                            generation_settings='{"duration":5,"language":"vi","denoise":false}'),
                     409, "idempotency_conflict")
        assert_error(submit(client, generation_settings='{"speed":99}'), 422, "invalid_generation_settings")


def test_speech_controls_keep_exact_pauses_and_apply_relative_speed():
    from voice_api.speech_controls import Speech, parse_controls

    assert parse_controls("Xin chào [pause] [slow]đọc chậm[/slow] [pause 500ms] "
                          "[fast]đi nhanh[/fast] [pause 1s] [emphasis]lưu ý[/emphasis] [spell]ACT[/spell]") == [
        Speech("Xin chào"), 350, Speech("đọc chậm", 0.85), 500, Speech("đi nhanh", 1.15),
        1000, Speech("lưu ý", 0.92, True), Speech("A C T"),
    ]


def test_invalid_speech_controls_are_rejected_before_queueing(tmp_path):
    with client_for(tmp_path) as client:
        assert client.get("/health", headers=AUTH).json()["speech_tags"]
        assert_error(submit(client, text="[slow]Chào"), 422, "invalid_speech_tags")
        assert_error(submit(client, text="Chào [pause] bạn", generation_settings='{"duration":3}'),
                     422, "invalid_speech_tags")


def test_clone_instruction_rejects_free_text_and_conflicting_attributes(tmp_path):
    import json

    with client_for(tmp_path) as client:
        for instruction in ("Giọng ấm, đọc rõ từng câu", "low pitch, high pitch", "whisper, whisper"):
            assert_error(submit(client, generation_settings=json.dumps({"instruct": instruction})),
                         422, "invalid_generation_settings")


def test_replay_survives_restart_and_rejects_changed_payload(tmp_path):
    request_id = uuid4()
    with client_for(tmp_path) as client:
        job_id = submit(client, request_id).json()["job_id"]
        wait_status(client, job_id, "succeeded")

    with client_for(tmp_path) as client:
        replay = submit(client, request_id)
        assert replay.status_code == 202
        assert replay.json() == {"job_id": job_id, "status": "succeeded"}
        result = client.get(f"/v1/jobs/{job_id}/result", headers=AUTH)
        assert result.content == GENERATED
        assert_error(submit(client, request_id, text="Different"), 409, "idempotency_conflict")
        assert_error(submit(client, request_id, source=wav(sample=b"\x01\x00")), 409, "idempotency_conflict")


def test_concurrent_replays_return_one_job(tmp_path):
    request_id = uuid4()
    with client_for(tmp_path) as client, ThreadPoolExecutor(max_workers=4) as pool:
        responses = list(pool.map(lambda _: submit(client, request_id), range(4)))
        assert [response.status_code for response in responses] == [202] * 4
        assert len({response.json()["job_id"] for response in responses}) == 1


def test_queue_capacity_and_cancellation_are_atomic(tmp_path):
    started = Event()
    release = Event()

    def blocked(*args):
        started.set()
        assert release.wait(5)
        generate(*args)

    with client_for(tmp_path, blocked, queue_limit=1) as client:
        try:
            running = submit(client).json()["job_id"]
            assert started.wait(3)
            queued_request = uuid4()
            queued = submit(client, queued_request).json()["job_id"]
            assert_error(submit(client), 429, "queue_full", retryable=True)
            assert submit(client, queued_request).json() == {"job_id": queued, "status": "queued"}
            assert_error(client.get(f"/v1/jobs/{running}/result", headers=AUTH), 409, "result_not_ready", retryable=True)
            assert_error(client.post(f"/v1/jobs/{running}/cancel", headers=AUTH), 409, "job_not_queued")
            cancelled = client.post(f"/v1/jobs/{queued}/cancel", headers=AUTH)
            assert cancelled.status_code == 200
            assert cancelled.json()["status"] == "cancelled"
            assert submit(client).status_code == 202
        finally:
            release.set()
        wait_status(client, running, "succeeded")


@pytest.mark.parametrize(
    ("source", "fields", "status", "code"),
    [
        (SOURCE, {"text": " "}, 422, "invalid_text"),
        (SOURCE, {"text": "ấ" * 2_001}, 422, "invalid_text"),
        (SOURCE, {"ref_text": " "}, 422, "invalid_ref_text"),
        (SOURCE, {"ref_text": "ế" * 1_001}, 422, "invalid_ref_text"),
        (SOURCE, {"client_request_id": "not-a-uuid"}, 422, "invalid_client_request_id"),
        (b"not audio", {}, 422, "invalid_reference"),
        (SOURCE[:-1], {}, 422, "invalid_reference"),
        (wav(16), {}, 422, "invalid_reference"),
        (b"0" * (5 * 1024 * 1024 + 1), {}, 413, "reference_too_large"),
    ],
)
def test_invalid_generation_requests_return_structured_errors(tmp_path, source, fields, status, code):
    with client_for(tmp_path) as client:
        assert_error(submit(client, source=source, **fields), status, code)


def test_limit_applies_to_streams_without_content_length(tmp_path):
    with client_for(tmp_path) as client:
        response = client.post(
            "/v1/generations",
            headers={**AUTH, "Content-Type": "multipart/form-data; boundary=reference"},
            content=iter([
                b'--reference\r\nContent-Disposition: form-data; name="voice_reference"; filename="ref.wav"\r\n\r\n',
                b"0" * (6 * 1024 * 1024),
                b"\r\n--reference--\r\n",
            ]),
        )
        assert_error(response, 413, "request_too_large")


def test_invalid_utf8_is_rejected(tmp_path):
    with client_for(tmp_path) as client:
        response = client.post(
            "/v1/generations",
            headers=AUTH,
            files=[
                ("text", (None, b"\xff")),
                ("ref_text", (None, TRANSCRIPT)),
                ("client_request_id", (None, str(uuid4()))),
                ("voice_reference", ("ref.wav", SOURCE, "audio/wav")),
            ],
        )
        assert_error(response, 422, "invalid_text")


def test_expiry_removes_audio_but_preserves_idempotency_across_restart(tmp_path):
    request_id = uuid4()
    with client_for(tmp_path, retention_seconds=0.1) as client:
        job_id = submit(client, request_id).json()["job_id"]
        wait_status(client, job_id, "succeeded")
        time.sleep(0.2)
        assert_error(client.get(f"/v1/jobs/{job_id}/result", headers=AUTH), 404, "job_not_found")
        assert not any(tmp_path.rglob("*.wav"))
    with client_for(tmp_path, retention_seconds=0.1) as client:
        assert_error(submit(client, request_id), 410, "result_expired")
        assert submit(client).status_code == 202


def test_inference_failure_hides_internal_details_and_removes_reference(tmp_path):
    def fails(*_):
        raise RuntimeError("private backend detail")

    with client_for(tmp_path, fails) as client:
        job_id = submit(client).json()["job_id"]
        error = wait_status(client, job_id, "failed")["error"]
        assert error["code"] == "generation_failed"
        assert error["retryable"] is True
        assert "private backend detail" not in error["message"]
        assert not any(tmp_path.rglob("*.wav"))


def test_restart_marks_interrupted_job_failed(tmp_path):
    with client_for(tmp_path) as client:
        job_id = submit(client).json()["job_id"]
        wait_status(client, job_id, "succeeded")

    # Emulate a process loss between claiming a job and committing its final status.
    with sqlite3.connect(tmp_path / "jobs.sqlite3") as db:
        db.execute("UPDATE jobs SET status = 'running' WHERE id = ?", (job_id,))

    with client_for(tmp_path) as client:
        error = wait_status(client, job_id, "failed")["error"]
        assert error["code"] == "service_restarted"
        assert error["retryable"] is True
        assert not any(tmp_path.rglob("*.wav"))
