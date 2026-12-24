import io
import struct
import wave
from uuid import UUID

from python_multipart import FormParser
from python_multipart.exceptions import FormParserError
from python_multipart.multipart import parse_options_header
from starlette.requests import Request
from pydantic import ValidationError

from .clone_settings import CloneSettings
from .errors import ApiError
from .speech_controls import parse_controls


MAX_REFERENCE_BYTES = 5 * 1024 * 1024
MAX_REQUEST_BYTES = MAX_REFERENCE_BYTES + 32 * 1024
TEXT_FIELDS = {b"text": 2_000, b"ref_text": 1_000, b"client_request_id": 36}
REFERENCE_FIELD = b"voice_reference"
SETTINGS_FIELD = b"generation_settings"
VOICE_FIELD = b"voice"


def invalid_form():
    return ApiError(422, "invalid_form", "Send text, ref_text, client_request_id and one reference WAV.")


def invalid_reference():
    return ApiError(422, "invalid_reference", "Use a nonempty integer PCM WAV up to 15 seconds long.")


def read_text(field, raw):
    name = field.decode("ascii")
    limit = TEXT_FIELDS[field]
    message = f"Provide {name} with a maximum of {limit} characters."
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise ApiError(422, f"invalid_{name}", message) from None
    if not text.strip() or len(text) > limit or '\x00' in text:
        raise ApiError(422, f"invalid_{name}", message)
    return text


def validate_reference(reference):
    try:
        with wave.open(io.BytesIO(reference), "rb") as wav:
            frames = wav.getnframes()
            if not 0 < frames <= 15 * wav.getframerate() or not 1 <= wav.getsampwidth() <= 4:
                raise invalid_reference()
            expected_bytes = frames * wav.getnchannels() * wav.getsampwidth()
            if len(wav.readframes(frames + 1)) != expected_bytes:
                raise invalid_reference()
    except (wave.Error, EOFError, struct.error):
        raise invalid_reference() from None


async def generation_input(request: Request):
    media_type, options = parse_options_header(request.headers.get("content-type"))
    boundary = options.get(b"boundary")
    if media_type.lower() != b"multipart/form-data" or not boundary or len(boundary) > 70:
        raise invalid_form()

    fields = {}
    reference = None
    complete = False

    def add_field(field):
        name = field.field_name
        if name == SETTINGS_FIELD and name not in fields:
            try:
                if len(field.value) > 8192:
                    raise ValueError
                options = CloneSettings.model_validate_json(field.value).model_dump(exclude_none=True)
            except (ValidationError, ValueError):
                raise ApiError(422, "invalid_generation_settings", "Provide valid OmniVoice generation settings.") from None
            if "duration" in options:
                options.pop("speed", None)
            fields[name] = options
            return
        if name == VOICE_FIELD and name not in fields and field.value in (b"clone", b"design"):
            fields[name] = field.value
            return
        if name not in TEXT_FIELDS or name in fields:
            raise invalid_form()
        fields[name] = read_text(name, field.value)

    def add_file(upload):
        nonlocal reference
        if upload.field_name != REFERENCE_FIELD or reference is not None:
            raise invalid_form()
        if upload.size > MAX_REFERENCE_BYTES:
            raise ApiError(413, "reference_too_large", "The reference WAV exceeds 5 MiB.")
        reference = upload.file_object.getvalue()

    def mark_complete():
        nonlocal complete
        complete = True

    # Keep rejected uploads off disk and enforce the limit for chunked requests too.
    parser = FormParser(
        "multipart/form-data", add_field, add_file, mark_complete, boundary=boundary,
        config={"MAX_MEMORY_FILE_SIZE": MAX_REQUEST_BYTES, "UPLOAD_ERROR_ON_BAD_CTE": True},
    )
    total = 0
    try:
        async for chunk in request.stream():
            total += len(chunk)
            if total > MAX_REQUEST_BYTES:
                raise ApiError(413, "request_too_large", "The multipart upload exceeds the allowed size.")
            parser.write(chunk)
        parser.finalize()
    except FormParserError:
        raise invalid_form() from None

    design = fields.get(VOICE_FIELD) == b"design"
    required = TEXT_FIELDS.keys() - {b"ref_text"} if design else TEXT_FIELDS.keys()
    if not complete or fields.keys() - {SETTINGS_FIELD, VOICE_FIELD} != required or (reference is None) != design:
        if design:
            raise ApiError(422, "invalid_form", "Voice Design requires text and client_request_id without a reference WAV or transcript.")
        raise invalid_form()
    try:
        request_id = str(UUID(fields[b"client_request_id"]))
    except ValueError:
        raise ApiError(422, "invalid_client_request_id", "Provide a UUID as client_request_id.") from None
    options = fields.get(SETTINGS_FIELD)
    segments = parse_controls(fields[b"text"], fixed_duration=bool(options and options.get("duration")))
    if design:
        if not options or not options.get("instruct"):
            raise ApiError(422, "invalid_generation_settings", "Provide supported voice attributes in generation_settings.instruct.")
        if segments and (len(segments) != 1 or isinstance(segments[0], int) or segments[0].pace != 1):
            raise ApiError(422, "invalid_speech_tags", "Voice Design does not support pause, speed or emphasis tags. Set speed in generation_settings.")
    else:
        validate_reference(reference)
    return request_id, fields[b"text"], fields.get(b"ref_text"), reference, options
