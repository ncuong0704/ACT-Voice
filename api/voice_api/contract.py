from typing import Literal
from uuid import UUID

from pydantic import BaseModel

from .uploads import TEXT_FIELDS


class Health(BaseModel):
    status: Literal["ok"]
    clone_options: bool
    speech_tags: bool
    voice_design: bool


class ErrorDetails(BaseModel):
    code: str
    message: str
    retryable: bool


class ErrorResponse(BaseModel):
    error: ErrorDetails


class JobAccepted(BaseModel):
    job_id: UUID
    status: Literal["queued", "running", "succeeded", "failed", "cancelled"]


class JobStatus(JobAccepted):
    error: ErrorDetails | None


GENERATION_REQUEST = {
    "requestBody": {
        "required": True,
        "content": {
            "multipart/form-data": {
                "schema": {
                    "type": "object",
                    "required": ["text", "client_request_id"],
                    "oneOf": [
                        {"properties": {"voice": {"const": "clone"}}, "required": ["ref_text", "voice_reference"]},
                        {"properties": {"voice": {"const": "design"}}, "required": ["voice", "generation_settings"],
                         "not": {"anyOf": [{"required": ["ref_text"]}, {"required": ["voice_reference"]}]}},
                    ],
                    "properties": {
                        "text": {"type": "string", "minLength": 1, "maxLength": TEXT_FIELDS[b"text"]},
                        "ref_text": {"type": "string", "minLength": 1, "maxLength": TEXT_FIELDS[b"ref_text"]},
                        "client_request_id": {"type": "string", "format": "uuid"},
                        "voice": {"type": "string", "enum": ["clone", "design"], "default": "clone"},
                        "generation_settings": {
                            "type": "string",
                            "description": "JSON options. Voice Design requires instruct with compatible voice attributes.",
                        },
                        "voice_reference": {
                            "type": "string", "format": "binary",
                            "description": "Integer PCM WAV up to 5 MiB and 15 seconds.",
                        },
                    },
                },
                "encoding": {"voice_reference": {"contentType": "audio/wav"}},
            },
        },
    },
}
