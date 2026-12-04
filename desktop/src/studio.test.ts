import { describe, expect, test } from "vitest";
import { currentVersion, isCurrent } from "./studio";
import type { Studio, StudioVersion } from "./studio";

const voice = { id: "A", name: "Nhân vật A", referenceId: "audio-a", referenceName: "a.wav", transcript: "Mẫu" };
const a = { id: "one", text: "Đoạn một", voiceId: "A", activeVersionId: "v1", pauseMs: 500 };
const b = { id: "two", text: "Đoạn hai", voiceId: "B", activeVersionId: "v2", pauseMs: 0 };
const c = { id: "three", text: "Đoạn ba", voiceId: null, activeVersionId: "v3", pauseMs: 0 };
const studio: Studio = { revision: 0, defaultVoiceId: "A", voices: [voice, { ...voice, id: "B", name: "Nhân vật B" }], blocks: [a, b, c], timeline: { tracks: [], clips: [] } };
const versions: StudioVersion[] = studio.blocks.map((block, index) => ({
  id: `v${index + 1}`, blockId: block.id, voiceId: block.voiceId ?? "A", voiceName: "Giọng đã lưu",
  referenceId: voice.referenceId, transcript: voice.transcript, text: block.text, durationMs: 1000, createdAt: "2026-12-04T03:00:00Z",
}));

describe("script and recordings", () => {
  test("a late recording from changed input does not replace the active recording", () => {
    const edited = { ...a, text: "Lời mới" };
    const late = { ...versions[0], id: "v4" };
    expect(isCurrent(studio, edited, late)).toBe(false);
    expect(currentVersion(studio, edited, [late, ...versions])?.id).toBe("v1");
    expect(currentVersion(studio, { ...edited, activeVersionId: null }, [late, ...versions])).toBeUndefined();
  });
});
