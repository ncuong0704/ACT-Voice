from pydantic import BaseModel, ConfigDict, Field, field_validator


# Voice design vocabulary of the pinned OmniVoice 0.2.1 runtime, kept here so
# requests can be checked without importing CUDA or initializing the model.
INSTRUCTION_GROUPS = (
    {"male", "female", "男", "女"},
    {"child", "teenager", "young adult", "middle-aged", "elderly", "儿童", "少年", "青年", "中年", "老年"},
    {"very low pitch", "low pitch", "moderate pitch", "high pitch", "very high pitch",
     "极低音调", "低音调", "中音调", "高音调", "极高音调"},
    {"whisper", "耳语"},
    {f"{country} accent" for country in ("american", "british", "australian", "chinese", "canadian",
                                        "indian", "korean", "portuguese", "russian", "japanese")},
    {"河南话", "陕西话", "四川话", "贵州话", "云南话", "桂林话", "济南话", "石家庄话", "甘肃话", "宁夏话", "青岛话", "东北话"},
)
INSTRUCTION_GROUP = {item: index for index, group in enumerate(INSTRUCTION_GROUPS) for item in group}


class CloneSettings(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True, allow_inf_nan=False)

    language: str | None = Field(default=None, pattern=r"^[a-z]{2,3}(-[A-Za-z0-9]{2,8})?$")
    instruct: str | None = Field(default=None, max_length=1000)
    speed: float | None = Field(default=None, ge=0.5, le=1.5)
    # The app accepts up to 64 MiB of 24 kHz mono PCM16.
    duration: float | None = Field(default=None, gt=0, le=1398)
    num_step: int | None = Field(default=None, ge=4, le=64)
    guidance_scale: float | None = Field(default=None, ge=0, le=4)
    denoise: bool | None = None
    preprocess_prompt: bool | None = None
    postprocess_output: bool | None = None

    @field_validator("instruct")
    @classmethod
    def validate_instruction(cls, value):
        if value is None:
            return None
        items = [item.strip().lower() for item in value.replace("，", ",").split(",") if item.strip()]
        groups = {INSTRUCTION_GROUP.get(item) for item in items}
        if None in groups or len(groups) != len(items) or {4, 5} <= groups:
            raise ValueError("Choose compatible OmniVoice voice attributes.")
        return value.strip() if items else None
