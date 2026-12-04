import re
from dataclasses import dataclass

from .errors import ApiError


CONTROL = re.compile(r"\[(pause(?:\s+[^\]]*)?|/?slow|/?fast|/?emphasis|/?spell)\]", re.IGNORECASE)
PAUSES = {"pause": 350, "pause 500ms": 500, "pause 1s": 1000}
PACE = {"slow": 0.85, "fast": 1.15, "emphasis": 0.92}


@dataclass(frozen=True)
class Speech:
    text: str
    pace: float = 1.0
    emphasize: bool = False


def invalid(message):
    return ApiError(422, "invalid_speech_tags", message)


def parse_controls(text, *, fixed_duration=False):
    if not CONTROL.search(text):
        return None
    segments = []
    active = None
    index = 0

    def append_text(value):
        value = value.strip()
        if not value:
            return
        if active == "spell":
            value = re.sub(r"[^\W_]+", lambda word: " ".join(word[0]), value)
        speech = Speech(value, PACE.get(active, 1.0), active == "emphasis")
        if segments and isinstance(segments[-1], Speech):
            previous = segments[-1]
            if (previous.pace, previous.emphasize) == (speech.pace, speech.emphasize):
                segments[-1] = Speech(f"{previous.text} {speech.text}", speech.pace, speech.emphasize)
                return
        segments.append(speech)

    for match in CONTROL.finditer(text):
        append_text(text[index:match.start()])
        index = match.end()
        tag = " ".join(match[1].lower().split())
        if tag.startswith("pause"):
            if tag not in PAUSES:
                raise invalid("Dùng [pause], [pause 500ms] hoặc [pause 1s].")
            segments.append(PAUSES[tag])
        elif tag.startswith("/"):
            if tag[1:] != active:
                raise invalid("Kiểm tra thẻ mở và thẻ đóng trong văn bản.")
            active = None
        else:
            if active is not None:
                raise invalid("Đóng thẻ điều khiển trước khi mở thẻ khác.")
            active = tag

    if active is not None:
        raise invalid(f"Thiếu thẻ đóng [/{active}].")
    append_text(text[index:])
    if not any(isinstance(segment, Speech) for segment in segments):
        raise invalid("Nhập lời thoại cùng các thẻ điều khiển.")
    if fixed_duration and any(isinstance(segment, int) or segment.pace != 1 for segment in segments):
        raise invalid("Bỏ thời lượng cố định để dùng thẻ nghỉ, nhanh, chậm hoặc nhấn mạnh.")
    return segments
