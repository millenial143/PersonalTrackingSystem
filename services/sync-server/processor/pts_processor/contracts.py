"""Strict transcript/task contracts; text is validated, never clipped."""
from typing import Literal
from uuid import UUID
from pydantic import BaseModel, ConfigDict, Field, field_validator, model_validator

TEXT_LIMIT = 65536
BODY_LIMIT = 524288


class StrictModel(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)


class ProcessInput(StrictModel):
    mode: str
    recording_id: str
    request_id: str
    text: str
    prompts: dict[str, str] | None = None
    diary_type: str | None = None
    known_themes: list[str] | None = None

    @model_validator(mode="after")
    def mode_fields(self):
        import re
        if self.mode == "task":
            if self.diary_type is not None or self.known_themes is not None:
                raise ValueError("task diary metadata forbidden")
            valid_prompt_sets = ({"task"},)
        elif self.mode == "diary":
            if self.diary_type is None or not re.fullmatch(r"[a-z][a-z0-9_-]{0,47}", self.diary_type):
                raise ValueError("explicit diary type required")
            valid_prompt_sets = ({"correct", "metadata"}, {"correct", "themes", "title"})
        else:
            return self
        if self.prompts is not None:
            if set(self.prompts) not in valid_prompt_sets or any(not v.strip() or len(v.encode("utf-8")) >= TEXT_LIMIT for v in self.prompts.values()):
                raise ValueError("invalid prompt overrides")
            if self.mode == "diary" and any("{text}" not in prompt for prompt in self.prompts.values()):
                raise ValueError("diary prompts require {text}")
        if self.known_themes is not None:
            validate_themes(self.known_themes)
        return self

    @field_validator("recording_id", "request_id")
    @classmethod
    def valid_uuid(cls, value):
        return str(UUID(value))

    @field_validator("text")
    @classmethod
    def nonempty(cls, value):
        if not value.strip():
            raise ValueError("empty text")
        value.encode("utf-8")
        return value


class TaskResult(StrictModel):
    title: str = Field(min_length=1, max_length=300)
    description: str = Field(min_length=1)

    @field_validator("title")
    @classmethod
    def title_valid(cls, value):
        if not value.strip() or any(c in value for c in "\r\n\u2028\u2029"):
            raise ValueError("invalid title")
        value.encode("utf-8")
        return value

    @field_validator("description")
    @classmethod
    def description_valid(cls, value):
        if not value.strip() or len(value.encode("utf-8")) > TEXT_LIMIT:
            raise ValueError("invalid description")
        return value


class ProcessOutput(TaskResult):
    mode: Literal["task"] = "task"
    model: str = Field(min_length=1, max_length=300)
    prompt_version: str
    mock: Literal[False] = False


class GatewayOutput(StrictModel):
    request_id: str
    content: str
    model: str = Field(min_length=1, max_length=300)
    done_reason: Literal["stop", "length"]
    mock: Literal[False]

    @field_validator("mock", mode="before")
    @classmethod
    def real_result(cls, value):
        if value is not False:
            raise ValueError("mock must be JSON false")
        return value


class ServiceError(Exception):
    def __init__(self, code, status=503, retryable=True):
        self.code, self.status, self.retryable = code, status, retryable
        super().__init__(code)


def validate_themes(themes):
    if len(themes) > 100 or any(not item.strip() or len(item) > 120 or any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in item) for item in themes):
        raise ValueError("invalid themes")
    for item in themes:
        item.encode("utf-8")
    if len(set(themes)) != len(themes):
        raise ValueError("duplicate themes")
    return themes


class CorrectedText(StrictModel):
    text: str

    @field_validator("text")
    @classmethod
    def valid_text(cls, value):
        if not value.strip() or len(value.encode("utf-8")) > TEXT_LIMIT:
            raise ValueError("invalid corrected text")
        return value


class DiaryMetadata(StrictModel):
    title: str = Field(min_length=1, max_length=300)
    themes: list[str]

    @field_validator("title")
    @classmethod
    def valid_title(cls, value):
        if not value.strip() or any(ord(c) < 32 or 127 <= ord(c) <= 159 or c in "\u2028\u2029" for c in value):
            raise ValueError("invalid title")
        value.encode("utf-8")
        return value

    @field_validator("themes")
    @classmethod
    def valid_themes(cls, value):
        if not value:
            raise ValueError("at least one theme required")
        return validate_themes(value)


class DiaryOutput(DiaryMetadata, CorrectedText):
    mode: Literal["diary"] = "diary"
    model: str = Field(min_length=1, max_length=300)
    prompt_version: str
    mock: Literal[False] = False
