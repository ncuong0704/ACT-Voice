import { invoke } from "@tauri-apps/api/core";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import App from "./App";
import type { Studio, StudioVersion } from "./studio";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const native = vi.mocked(invoke);
const project = {
  name: "Kịch bản mẫu",
  path: "C:\\Audio\\Kịch bản mẫu",
  text: "Xin chào Việt Nam",
  referenceName: "mau.wav",
  transcript: "Xin chào",
  jobs: [],
  versions: [],
};
const settings = { baseUrl: "https://voice.example.test/api/v1", hasToken: true };
const pending = { id: "job-id", status: "pending", error: null, createdAt: "2026-12-04T03:00:00Z" };

function start(current: object | null, handlers: Record<string, (...args: never[]) => unknown> = {}) {
  native.mockImplementation(async (command, args) => {
    if (command === "get_project") return current as never;
    if (command === "get_settings") return settings as never;
    const handler = handlers[command];
    if (!handler) throw new Error(`Unexpected command: ${command}`);
    return handler(args as never) as never;
  });
  render(<App />);
}

afterEach(() => {
  cleanup();
  native.mockReset();
  vi.restoreAllMocks();
});

test("appends Word paragraphs in order and saves them as separate dialogue blocks", async () => {
  let studio: Studio = {
    revision: 0, voices: [], defaultVoiceId: null,
    blocks: [{ id: "existing", text: "Đoạn đã có", voiceId: null, activeVersionId: null, pauseMs: 0 }],
  };
  start({ ...project, studio }, {
    choose_word_document: () => ["Một dòng tiếng Việt.", "Dòng thứ hai."],
    save_studio: ({ studio: changed }: { studio: Studio }) => {
      studio = { ...changed, revision: changed.revision + 1 };
      return studio.revision;
    },
  });

  fireEvent.click(await screen.findByRole("button", { name: "Nạp Word" }));
  expect(await screen.findByRole("textbox", { name: "Đoạn 2" })).toHaveProperty("value", "Một dòng tiếng Việt.");
  expect(screen.getByRole("textbox", { name: "Đoạn 3" })).toHaveProperty("value", "Dòng thứ hai.");
  await waitFor(() => expect(studio.blocks.map(({ text }) => text)).toEqual([
    "Đoạn đã có", "Một dòng tiếng Việt.", "Dòng thứ hai.",
  ]));
  expect(studio.blocks[0].id).toBe("existing");
});

test("reuses the initial empty dialogue when importing a Word document", async () => {
  const studio: Studio = {
    revision: 0, voices: [], defaultVoiceId: null,
    blocks: [{ id: "placeholder", text: "", voiceId: null, activeVersionId: null, pauseMs: 0 }],
  };
  start({ ...project, studio }, {
    choose_word_document: () => ["Nội dung nhập"],
    save_studio: () => 1,
  });

  fireEvent.click(await screen.findByRole("button", { name: "Nạp Word" }));
  await waitFor(() => expect(screen.getByRole("textbox", { name: "Đoạn 1" })).toHaveProperty("value", "Nội dung nhập"));
  expect(screen.queryByRole("textbox", { name: "Đoạn 2" })).toBeNull();
});

function scriptWithRecordings() {
  const studio: Studio = {
    revision: 0, voices: [], defaultVoiceId: null,
    blocks: ["a", "b", "c", "d"].map((id) => ({
      id, text: id, voiceId: null, activeVersionId: id === "b" ? null : `rec-${id}`, pauseMs: 0,
    })),
  };
  const versions: StudioVersion[] = ["d", "c", "a"].map((id) => ({
    id: `rec-${id}`, blockId: id, voiceId: null, voiceName: null, referenceId: "ref",
    transcript: "Mẫu", text: id, durationMs: id === "c" ? 0 : 1000, createdAt: pending.createdAt,
  }));
  versions.unshift({ ...versions[2], id: "alternate-a" });
  return { ...project, studio, versions };
}

test("inserts new dialogue directly before and after a middle block", async () => {
  start(scriptWithRecordings(), { save_studio: () => 1 });
  fireEvent.click(await screen.findByRole("button", { name: "Thao tác đoạn 2" }));
  fireEvent.click(screen.getByRole("button", { name: "Chèn đoạn trước" }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Đoạn 2" })));
  expect(screen.getByRole("textbox", { name: "Đoạn 3" })).toHaveProperty("value", "b");
  fireEvent.click(screen.getByRole("button", { name: "Thao tác đoạn 3" }));
  fireEvent.click(screen.getByRole("button", { name: "Chèn đoạn sau" }));
  expect(screen.getAllByRole<HTMLInputElement>("textbox", { name: /^Đoạn \d+$/ }).map(({ value }) => value))
    .toEqual(["a", "", "b", "", "c", "d"]);
});

test("previews one recording's audio edits and saves them before WAV export", async () => {
  let saved: Studio | undefined;
  const edit = { startMs: 100, endMs: 800, speed: 1.25, semitones: 3 };
  start(scriptWithRecordings(), {
    recording_waveform: () => [0.25, 0.5, 0.25],
    play_version: () => [82, 73, 70, 70],
    save_studio: ({ studio }: { studio: Studio }) => { saved = studio; return 1; },
    export_audio: () => {
      expect(saved?.audioEdits).toEqual({ "rec-a": edit });
      return "Kich-ban.wav";
    },
  });
  fireEvent.click(await screen.findByRole("button", { name: "Âm thanh" }));
  fireEvent.change(screen.getByLabelText("Kéo điểm bắt đầu"), { target: { value: "100" } });
  fireEvent.change(screen.getByLabelText("Kéo điểm kết thúc"), { target: { value: "800" } });
  fireEvent.change(screen.getByLabelText("Tốc độ audio"), { target: { value: "1.25" } });
  fireEvent.change(screen.getByLabelText("Cao độ audio"), { target: { value: "3" } });
  fireEvent.click(screen.getByRole("button", { name: "Nghe thử" }));
  await screen.findByLabelText("Nghe thử âm thanh đã chỉnh");
  expect(native).toHaveBeenCalledWith("play_version", { versionId: "rec-a", edit });
  fireEvent.click(screen.getByRole("button", { name: "Nghe tất cả" }));
  await waitFor(() => expect(native.mock.calls.filter(([command]) => command === "play_version")).toHaveLength(2));
  expect(native).toHaveBeenLastCalledWith("play_version", { versionId: "rec-a", edit });
  fireEvent.click(screen.getByRole("button", { name: "Xuất audio" }));
  expect(await screen.findByText(/Đã xuất audio/)).toBeTruthy();
});

test("plays the chosen recordings in script order, advancing only when each one ends", async () => {
  const loaded: string[] = [];
  start(scriptWithRecordings(), {
    play_version: ({ versionId }: { versionId: string }) => {
      loaded.push(versionId);
      return [82, 73, 70, 70];
    },
  });

  fireEvent.click(await screen.findByRole("button", { name: "Nghe tất cả" }));
  const player = () => screen.getByLabelText("Trình phát kịch bản") as HTMLAudioElement;
  await waitFor(() => expect(player().getAttribute("src")).toMatch(/^blob:/));
  const first = player();
  expect(loaded).toEqual(["rec-a"]);
  fireEvent.ended(first);
  await waitFor(() => expect(player().getAttribute("src")).toMatch(/^blob:/));
  expect(player().src).not.toBe(first.src);
  expect(loaded).toEqual(["rec-a", "rec-d"]);
  fireEvent.ended(player());
  expect(screen.getByRole("button", { name: "Nghe tất cả" })).toHaveProperty("disabled", false);
  expect(screen.queryByLabelText("Trình phát kịch bản")).toBeNull();
});

test("stopping playback while loading prevents audio from starting later", async () => {
  let finishRead: (data: number[]) => void = () => { throw new Error("Recording was never requested"); };
  start(scriptWithRecordings(), {
    play_version: () => new Promise<number[]>((resolve) => { finishRead = resolve; }),
  });

  fireEvent.click(await screen.findByRole("button", { name: "Nghe tất cả" }));
  await waitFor(() => expect(native).toHaveBeenCalledWith("play_version", { versionId: "rec-a" }));
  fireEvent.click(screen.getByRole("button", { name: "Dừng nghe" }));
  finishRead([82, 73, 70, 70]);
  fireEvent.click(within(screen.getByRole("textbox", { name: "Đoạn 4" }).closest("article")!).getByRole("button", { name: "Nghe" }));
  await waitFor(() => expect(native).toHaveBeenCalledWith("play_version", { versionId: "rec-d" }));
  finishRead([82, 73, 70, 70]);
  expect(await screen.findByLabelText("Bản thu đoạn 4")).toBeTruthy();
  expect(screen.queryByLabelText("Bản thu đoạn 1")).toBeNull();
  expect(screen.queryByLabelText("Trình phát kịch bản")).toBeNull();
});

test("exports the recordings in use in dialogue order", async () => {
  start(scriptWithRecordings(), {
    export_audio: () => "C:\\Audio\\Kịch bản.wav",
  });
  fireEvent.click(await screen.findByRole("button", { name: "Xuất audio" }));
  expect(await screen.findByText(/Đã xuất audio.*Kịch bản\.wav/)).toBeTruthy();
  expect(native).toHaveBeenCalledWith("export_audio", { versionIds: ["rec-a", "rec-d"] });
});

test("clears recording history across the project only after confirmation", async () => {
  const initial = { ...scriptWithRecordings(), jobs: [{ ...pending, blockId: "a" }] };
  start(initial, {
    delete_recording_history: () => ({ ...initial, versions: [], studio: {
      ...initial.studio, revision: 1,
      blocks: initial.studio.blocks.map((block) => ({ ...block, activeVersionId: null })),
    } }),
  });
  const details = await screen.findByRole("button", { name: /^Chi tiết đoạn$/ });
  fireEvent.click(details);
  expect(screen.queryByRole("complementary", { name: "Chi tiết đoạn thoại" })).toBeNull();
  const actions = screen.getByRole("button", { name: "Thao tác kịch bản" });
  fireEvent.click(actions);
  fireEvent.click(screen.getByRole("button", { name: "Xoá lịch sử bản thu" }));
  let dialog = screen.getByRole("dialog", { name: "Xoá lịch sử bản thu" });
  expect(within(dialog).getByText(/Yêu cầu đang xử lý vẫn có thể tạo bản thu mới/)).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Hủy" }));
  expect(native.mock.calls.some(([command]) => command === "delete_recording_history")).toBe(false);
  fireEvent.click(actions);
  fireEvent.click(screen.getByRole("button", { name: "Xoá lịch sử bản thu" }));
  dialog = screen.getByRole("dialog", { name: "Xoá lịch sử bản thu" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Xoá lịch sử bản thu" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Xuất audio" })).toHaveProperty("disabled", true));
  fireEvent.click(details);
  fireEvent.click(screen.getByRole("button", { name: "Lịch sử" }));
  expect(await screen.findByText("Chưa có bản thu cho đoạn này.")).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "Đoạn 4" })).toHaveProperty("value", "d");
});

test("saves a new character directly and keeps the form available if saving fails", async () => {
  const studio: Studio = {
    revision: 0, voices: [], defaultVoiceId: null, blocks: [],
    timeline: { tracks: [], clips: [] },
  };
  let attempts = 0;
  let saved: Studio | undefined;
  start({ ...project, studio }, {
    choose_studio_reference: () => ["reference-id", "nhan-vat.mp3"],
    save_studio: ({ studio }: { studio: Studio }) => {
      if (++attempts === 1) throw new Error("Không thể ghi dự án.");
      saved = { ...studio, revision: 1 };
      return saved.revision;
    },
    open_project: () => ({ ...project, studio: saved }),
  });
  fireEvent.click(await screen.findByRole("button", { name: "Nhân vật" }));
  fireEvent.click(screen.getByRole("button", { name: "Thêm nhân vật" }));
  const dialog = screen.getByRole("dialog", { name: "Thêm nhân vật" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Lưu nhân vật" }));
  expect(within(dialog).getByRole("alert")).toHaveProperty("textContent", "Nhập tên nhân vật.");
  fireEvent.change(within(dialog).getByLabelText("Tên nhân vật"), { target: { value: "Người kể mới" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Chọn tệp audio" }));
  await within(dialog).findByText("nhan-vat.mp3");
  expect(within(dialog).getByRole("alert")).toHaveProperty("textContent", "Nhập lời thoại khớp với giọng mẫu.");
  fireEvent.change(within(dialog).getByLabelText("Lời thoại mẫu"), { target: { value: "Xin chào" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Lưu nhân vật" }));
  expect(await within(dialog).findByRole("alert")).toHaveProperty("textContent", "Không thể ghi dự án.");
  expect(within(dialog).getByLabelText("Tên nhân vật")).toHaveProperty("value", "Người kể mới");
  fireEvent.click(within(dialog).getByRole("button", { name: "Lưu nhân vật" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Thêm nhân vật" })).toBeNull());
  expect(saved?.voices[0]).toMatchObject({ name: "Người kể mới", referenceId: "reference-id", transcript: "Xin chào" });
  expect(saved?.defaultVoiceId).toBe(saved?.voices[0].id);
  fireEvent.click(screen.getByRole("button", { name: "Mở dự án" }));
  await waitFor(() => expect(native.mock.calls.some(([command]) => command === "open_project")).toBe(true));
  fireEvent.click(await screen.findByRole("button", { name: "Nhân vật" }));
  expect(await screen.findByRole("button", { name: /Người kể mới nhan-vat.mp3/ })).toBeTruthy();
});

test("keeps the selected recording and automatically saves an expressive tag", async () => {
  const voice = { id: "Voice", name: "Người kể", referenceName: "mau.wav", referenceId: "ref", transcript: "Lời thoại mẫu" };
  let studio: Studio = {
    revision: 0, voices: [voice], defaultVoiceId: voice.id,
    blocks: [{ id: "block", text: "Kịch bản gốc", voiceId: null, activeVersionId: "old", pauseMs: 350 }],
    timeline: { tracks: [], clips: [] },
  };
  const old: StudioVersion = {
    id: "old", blockId: "block", voiceId: "Voice", voiceName: "Người kể", referenceId: voice.referenceId,
    transcript: voice.transcript, text: studio.blocks[0].text, durationMs: 2000, createdAt: pending.createdAt,
  };
  const late = { ...old, id: "late", durationMs: 1000 };
  const state = () => ({ ...project, studio, versions: [late, old] });
  start({ ...project, studio, versions: [old], jobs: [{ ...pending, blockId: "block" }] }, {
    refresh_jobs: state,
    save_studio: ({ studio: changed }: { studio: Studio }) => {
      studio = { ...changed, revision: changed.revision + 1 };
      return studio.revision;
    },
    play_version: (args) => {
      expect(args).toEqual({ versionId: "old" });
      return new Uint8Array([82, 73, 70, 70]).buffer;
    },
  });
  fireEvent.change(await screen.findByRole("textbox", { name: "Đoạn 1" }), { target: { value: "Kịch bản mới" } });
  fireEvent.click(screen.getByRole("button", { name: "Cập nhật tiến độ" }));
  fireEvent.click(screen.getByRole("button", { name: "Lịch sử" }));
  expect(await screen.findByRole("button", { name: "Dùng bản thu" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Lời thoại" }));
  expect(screen.getByRole("textbox", { name: "Đoạn 1" })).toHaveProperty("value", "Kịch bản mới");
  const script = screen.getByRole("textbox", { name: "Đoạn 1" }) as HTMLTextAreaElement;
  script.setSelectionRange(0, 0);
  fireEvent.click(screen.getByRole("button", { name: "Chèn tiếng cười" }));
  expect(script.value).toBe("[laughter] Kịch bản mới");
  expect(screen.queryByRole("button", { name: /^Timeline$/ })).toBeNull();
  expect(screen.queryByRole("button", { name: "Tải WAV" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Lưu dự án" })).toBeNull();
  await waitFor(() => expect(studio.blocks[0].text).toBe("[laughter] Kịch bản mới"));
});

test("paginates generation progress and keeps the page valid after a refresh", async () => {
  const initial = scriptWithRecordings();
  const jobs = Array.from({ length: 21 }, (_, index) => ({
    ...pending, id: `job-${index}`, blockId: "a",
    status: index === 0 ? "pending" : "failed", error: `Chi tiết lỗi ${index + 1}`,
  }));
  const succeeded = { ...pending, id: "finished", blockId: "b", status: "succeeded", error: null };
  start({ ...initial, jobs: [succeeded, ...jobs] }, {
    refresh_jobs: () => ({ ...initial, jobs: jobs.slice(0, 11) }),
  });

  const progress = within(await screen.findByRole("region", { name: "Tiến độ tạo giọng" }));
  const pagination = within(progress.getByRole("navigation", { name: "Phân trang tiến độ tạo giọng" }));
  const previous = pagination.getByRole("button", { name: "Trang trước" });
  const next = pagination.getByRole("button", { name: "Trang sau" });
  expect(pagination.getByText("Trang 1 / 3")).toBeTruthy();
  expect(previous).toHaveProperty("disabled", true);
  expect(progress.getAllByText(/^Chi tiết lỗi /)).toHaveLength(10);
  expect(progress.getByText("Chi tiết lỗi 10")).toBeTruthy();
  expect(progress.queryByText("Chi tiết lỗi 11")).toBeNull();

  fireEvent.click(next);
  expect(pagination.getByText("Trang 2 / 3")).toBeTruthy();
  expect(progress.getByText("Chi tiết lỗi 11")).toBeTruthy();
  expect(progress.queryByText("Chi tiết lỗi 10")).toBeNull();
  fireEvent.click(next);
  expect(pagination.getByText("Trang 3 / 3")).toBeTruthy();
  expect(progress.getByText("Chi tiết lỗi 21")).toBeTruthy();
  expect(next).toHaveProperty("disabled", true);

  fireEvent.click(progress.getByRole("button", { name: "Cập nhật tiến độ" }));
  expect(await pagination.findByText("Trang 2 / 2")).toBeTruthy();
  expect(progress.getByText("Chi tiết lỗi 11")).toBeTruthy();
  fireEvent.click(previous);
  expect(pagination.getByText("Trang 1 / 2")).toBeTruthy();
  expect(progress.getByRole("button", { name: "Dừng theo dõi" })).toBeTruthy();
});

test("stops and clears progress across all pages while keeping recordings", async () => {
  const initial = scriptWithRecordings();
  const jobs = Array.from({ length: 11 }, (_, index) => ({
    ...pending, id: `job-${index}`, blockId: "a", status: index === 0 || index === 10 ? "running" : "failed",
  }));
  start({ ...initial, jobs }, {
    abandon_all_generations: () => ({
      ...initial, jobs: jobs.map((job) => job.status === "running" ? { ...job, status: "cancelled" } : job),
    }),
    clear_finished_generations: () => initial,
  });
  const progress = within(await screen.findByRole("region", { name: "Tiến độ tạo giọng" }));
  fireEvent.click(progress.getByRole("button", { name: "Dừng theo dõi tất cả" }));
  const stop = within(screen.getByRole("dialog", { name: "Dừng theo dõi tất cả" }));
  expect(stop.getByText(/dừng theo dõi 2 yêu cầu/)).toBeTruthy();
  fireEvent.click(stop.getByRole("button", { name: "Dừng theo dõi tất cả" }));
  await waitFor(() => expect(progress.getByRole("button", { name: "Dừng theo dõi tất cả" })).toHaveProperty("disabled", true));
  fireEvent.click(progress.getByRole("button", { name: "Xoá tất cả đã kết thúc" }));
  const clear = within(screen.getByRole("dialog", { name: "Xoá tất cả đã kết thúc" }));
  expect(clear.getByText(/Xoá 11 yêu cầu/)).toBeTruthy();
  fireEvent.click(clear.getByRole("button", { name: "Xoá tất cả đã kết thúc" }));
  await waitFor(() => expect(screen.queryByRole("region", { name: "Tiến độ tạo giọng" })).toBeNull());
  expect(screen.getByRole("button", { name: "Xuất audio" })).toHaveProperty("disabled", false);
});

test("submits clone settings from the workspace when the endpoint advertises support", async () => {
  const voice = { id: "v", name: "Người kể", referenceName: "mau.wav", referenceId: "wav", transcript: "Mẫu" };
  const studio: Studio = {
    revision: 2, voices: [voice], defaultVoiceId: voice.id,
    blocks: [{ id: "b", text: "Xin chào", voiceId: null, activeVersionId: null, pauseMs: 0 }],
    timeline: { clips: [], tracks: [] },
  };
  const state = { ...project, studio };
  start(state, { speech_capabilities: () => ({ cloneOptions: true, speechTags: true }), generate_blocks: () => state });
  fireEvent.click(await screen.findByText("Cấu hình Voice Clone"));
  const language = screen.getByLabelText("Ngôn ngữ") as HTMLSelectElement;
  await waitFor(() => expect(language.closest("fieldset")?.disabled).toBe(false));
  fireEvent.change(language, { target: { value: "vi" } });
  fireEvent.change(screen.getByLabelText(/Tốc độ/), { target: { value: "1.2" } });
  fireEvent.change(screen.getByLabelText("Thời lượng (giây)"), { target: { value: "4" } });
  expect(screen.getByLabelText(/Tốc độ/)).toHaveProperty("disabled", true);
  fireEvent.click(screen.getByRole("button", { name: /^Tạo giọng$/ }));
  await waitFor(() => expect(native).toHaveBeenCalledWith("generate_blocks", {
    blockIds: ["b"], revision: 2, cloneSettings: { language: "vi", duration: 4 },
  }));
});

test("offers supported clone instructions and confirms fallback on a legacy gateway", async () => {
  const voice = { id: "v", name: "Người kể", referenceName: "mau.wav", referenceId: "wav", transcript: "Mẫu" };
  const studio: Studio = { revision: 2, voices: [voice], defaultVoiceId: "v",
    blocks: [{ id: "b", text: "Nội dung", voiceId: null, activeVersionId: null, pauseMs: 0 }] };
  start({ ...project, studio }, { speech_capabilities: () => ({ cloneOptions: false, speechTags: false }) });
  fireEvent.click(await screen.findByText("Cấu hình Voice Clone"));
  const instruction = screen.getByRole("combobox", { name: "Hướng dẫn cách đọc" }) as HTMLSelectElement;
  expect(instruction.closest("fieldset")?.disabled).toBe(false);
  fireEvent.change(instruction, { target: { value: "whisper" } });
  fireEvent.click(screen.getByRole("button", { name: /^Tạo giọng$/ }));
  expect(await screen.findByRole("dialog", { name: "Cấu hình chưa được API hỗ trợ" })).toBeTruthy();
  expect(native.mock.calls.some(([command]) => command === "generate_blocks")).toBe(false);
});

test("only queues eligible scripts when the gateway does not support speech tags", async () => {
  const voice = { id: "v", name: "Người kể", referenceName: "mau.wav", referenceId: "wav", transcript: "Mẫu" };
  const studio: Studio = { revision: 2, voices: [voice], defaultVoiceId: "v",
    blocks: [
      { id: "tagged", text: "Xin [pause 500ms] chào", voiceId: null, activeVersionId: null, pauseMs: 0 },
      { id: "plain", text: "Xin chào", voiceId: null, activeVersionId: null, pauseMs: 0 },
    ] };
  const state = { ...project, studio };
  start(state, { speech_capabilities: () => ({ cloneOptions: false, speechTags: false }), generate_blocks: () => state });
  fireEvent.click(await screen.findByRole("button", { name: "Tạo giọng hàng loạt" }));
  const dialog = screen.getByRole("dialog", { name: "Tạo giọng hàng loạt" });
  expect(within(dialog).getByText(/Đoạn 1 .*API/)).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Tạo 1 đoạn" }));
  await waitFor(() => expect(native).toHaveBeenCalledWith("generate_blocks", {
    blockIds: ["plain"], revision: 2, cloneSettings: null,
  }));
});

test("shows welcome and project actions before opening a project", async () => {
  start(null);
  expect(await screen.findByRole("heading", { name: /Chào mừng/ })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Tạo dự án" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Mở dự án" })).toBeTruthy();
  expect(screen.queryByRole("textbox", { name: "Nội dung đọc" })).toBeNull();
});

test("saves the newest edit before opening a different project while an autosave is in flight", async () => {
  const studio: Studio = { revision: 0, voices: [], defaultVoiceId: null,
    blocks: [{ id: "one", text: "Ban đầu", voiceId: null, activeVersionId: null, pauseMs: 0 }] };
  let releaseFirst!: (revision: number) => void;
  const first = new Promise<number>((resolve) => { releaseFirst = resolve; });
  const saves: Studio[] = [];
  start({ ...project, studio }, {
    save_studio: ({ studio }: { studio: Studio }) => {
      saves.push(studio);
      return saves.length === 1 ? first : 2;
    },
    open_project: () => ({ ...project, name: "Dự án khác", studio }),
  });
  const text = await screen.findByRole("textbox", { name: "Đoạn 1" });
  fireEvent.change(text, { target: { value: "Lần đầu" } });
  await waitFor(() => expect(saves).toHaveLength(1));
  fireEvent.change(text, { target: { value: "Lần cuối" } });
  fireEvent.click(screen.getByRole("button", { name: "Mở dự án" }));
  expect(native.mock.calls.some(([command]) => command === "open_project")).toBe(false);
  releaseFirst(1);
  expect(await screen.findByRole("heading", { name: "Dự án khác" })).toBeTruthy();
  expect(saves.map((snapshot) => [snapshot.revision, snapshot.blocks[0].text])).toEqual([[0, "Lần đầu"], [1, "Lần cuối"]]);
});

test("wraps selected text and permanently deletes a block after confirmation", async () => {
  const block = { id: "b", text: "Đi ngay", voiceId: null, activeVersionId: "rec", pauseMs: 0 };
  const studio: Studio = { revision: 2, voices: [], defaultVoiceId: null, blocks: [block] };
  const version: StudioVersion = { id: "rec", blockId: "b", voiceId: null, voiceName: "Mẫu",
    referenceId: "ref", transcript: "Mẫu", text: block.text, durationMs: 1000, createdAt: pending.createdAt };
  start({ ...project, studio, versions: [version] }, {
    delete_block: ({ studio, blockId }: { studio: Studio; blockId: string }) => {
      expect(blockId).toBe("b");
      expect(studio.blocks[0].text.trimEnd()).toBe("[fast]Đi ngay[/fast]");
      return { ...project, studio: { ...studio, revision: 3, blocks: [] }, versions: [] };
    },
  });
  const text = await screen.findByRole("textbox", { name: "Đoạn 1" }) as HTMLTextAreaElement;
  text.setSelectionRange(0, text.value.length);
  fireEvent.change(screen.getByLabelText("Điều khiển nhịp đọc"), { target: { value: "fast" } });
  fireEvent.click(screen.getByRole("button", { name: "Chèn thẻ nhịp đọc" }));
  expect(text.value.trimEnd()).toBe("[fast]Đi ngay[/fast]");
  fireEvent.click(screen.getByRole("button", { name: "Thao tác đoạn 1" }));
  const remove = within(text.closest("article")!).getByRole("button", { name: "Xoá đoạn" });
  expect(remove).toBeTruthy();
  fireEvent.click(remove);
  expect(text).toBeTruthy();
  fireEvent.click(within(screen.getByRole("dialog", { name: "Xoá đoạn 1" })).getByRole("button", { name: "Xoá" }));
  await waitFor(() => expect(screen.queryByRole("textbox", { name: "Đoạn 1" })).toBeNull());
  expect(screen.queryByText(/Bản thu của các đoạn đã xóa/)).toBeNull();
  expect(screen.getByRole("button", { name: "Hoàn tác kịch bản" })).toHaveProperty("disabled", true);
});

test("clears all dialogue only after confirmation and keeps the project's characters", async () => {
  const voice = { id: "v", name: "Người kể", referenceId: "ref", referenceName: "mau.wav", transcript: "Mẫu" };
  const initial = scriptWithRecordings();
  const studio = { ...initial.studio, voices: [voice], defaultVoiceId: voice.id };
  start({ ...initial, studio }, {
    delete_all_blocks: (args) => {
      expect(args).toEqual({ studio });
      return { ...initial, studio: { ...studio, revision: 1, blocks: [] }, versions: [] };
    },
  });

  const actions = await screen.findByRole("button", { name: "Thao tác kịch bản" });
  fireEvent.click(actions);
  fireEvent.click(screen.getByRole("button", { name: "Xoá tất cả" }));
  let dialog = screen.getByRole("dialog", { name: "Xoá tất cả đoạn thoại" });
  expect(native.mock.calls.some(([command]) => command === "delete_all_blocks")).toBe(false);
  fireEvent.click(within(dialog).getByRole("button", { name: "Hủy" }));
  expect(screen.getByRole("textbox", { name: "Đoạn 4" })).toHaveProperty("value", "d");
  expect(native.mock.calls.some(([command]) => command === "delete_all_blocks")).toBe(false);

  fireEvent.click(actions);
  fireEvent.click(screen.getByRole("button", { name: "Xoá tất cả" }));
  dialog = screen.getByRole("dialog", { name: "Xoá tất cả đoạn thoại" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Xoá tất cả" }));
  await waitFor(() => expect(screen.queryAllByRole("textbox", { name: /^Đoạn \d+$/ })).toHaveLength(0));
  fireEvent.click(actions);
  expect(screen.getByRole("button", { name: "Xoá tất cả" })).toHaveProperty("disabled", true);
  fireEvent.click(screen.getByRole("button", { name: "Nhân vật" }));
  expect(screen.getByLabelText("Giọng mặc định")).toHaveProperty("value", voice.id);
});

test("opens a named project through the native folder dialog and edits the reference transcript", async () => {
  start(null, {
    create_project: (args) => {
      expect(args).toEqual({ name: "Kịch bản mẫu" });
      return { ...project, referenceName: null, transcript: "" };
    },
    choose_reference: (args) => {
      expect(args).toEqual({ transcript: "Nội dung mẫu mới" });
      return { ...project, transcript: "Nội dung mẫu mới" };
    },
  });
  fireEvent.click(await screen.findByRole("button", { name: "Tạo dự án" }));
  const dialog = await screen.findByRole("dialog", { name: "Tạo dự án" });
  fireEvent.change(within(dialog).getByLabelText("Tên dự án"), { target: { value: "Kịch bản mẫu" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Chọn thư mục" }));
  expect(await screen.findByRole("heading", { name: "Kịch bản mẫu" })).toBeTruthy();
  fireEvent.change(screen.getByLabelText("Lời thoại mẫu"), { target: { value: "Nội dung mẫu mới" } });
  fireEvent.click(screen.getByRole("button", { name: "Chọn tệp audio" }));
  expect(await screen.findByText("mau.wav")).toBeTruthy();
});

test("connection testing uses the saved secure credential and reports a native failure", async () => {
  start(null, {
    save_settings: (args) => {
      expect(args).toEqual({ baseUrl: "https://voice.example.test/api/v1/", token: null });
      return settings;
    },
    test_connection: () => { throw "Máy chủ không phản hồi"; },
  });
  fireEvent.click(await screen.findByRole("button", { name: "Kết nối API" }));
  const dialog = await screen.findByRole("dialog", { name: "Kết nối API" });
  expect(within(dialog).getByText(/trang API Key.*audio:speech/)).toBeTruthy();
  const token = within(dialog).getByLabelText("Khóa API") as HTMLInputElement;
  expect(token.type).toBe("password");
  expect(token.value).toBe("");
  const address = within(dialog).getByLabelText("Địa chỉ API") as HTMLInputElement;
  fireEvent.change(address, { target: { value: "https://voice.example.test/api/v1/" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Lưu cài đặt" }));
  const check = within(dialog).getByRole("button", { name: "Kiểm tra kết nối" }) as HTMLButtonElement;
  await waitFor(() => expect(check.disabled).toBe(false));
  expect(address.value).toBe("https://voice.example.test/api/v1");
  fireEvent.click(check);
  expect((await within(dialog).findByRole("alert")).textContent).toContain("Máy chủ không phản hồi");
});

test("the OmniVoice key check identifies its project and validates a replacement separately", async () => {
  const checks: unknown[] = [];
  start(project, { test_connection: (args) => {
    checks.push(args);
    return checks.length === 1 ? "voice-project" : "replacement-project";
  } });
  fireEvent.click(await screen.findByRole("button", { name: "Kết nối API" }));
  const dialog = screen.getByRole("dialog", { name: "Kết nối API" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Kiểm tra kết nối" }));
  expect(await within(dialog).findByText(/voice-project/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "Đã kiểm tra API" })).toBeTruthy();
  fireEvent.change(within(dialog).getByLabelText("Khóa API"), { target: { value: "replacement-test-key" } });
  expect(within(dialog).queryByText(/voice-project/)).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Kiểm tra kết nối" }));
  expect(await within(dialog).findByText(/replacement-project/)).toBeTruthy();
  expect(checks).toEqual([
    { baseUrl: settings.baseUrl, token: null },
    { baseUrl: settings.baseUrl, token: "replacement-test-key" },
  ]);
  expect(native.mock.calls.some(([command]) => command === "save_settings")).toBe(false);
});

test("submits the current script and transcript before starting exactly one generation", async () => {
  const order: string[] = [];
  start(project, {
    save_script: (args) => {
      expect(args).toEqual({ text: "Lời thoại mới" });
      order.push("script");
      return { ...project, text: "Lời thoại mới" };
    },
    save_transcript: (args) => {
      expect(args).toEqual({ transcript: "Lời mẫu mới" });
      order.push("transcript");
      return { ...project, text: "Lời thoại mới", transcript: "Lời mẫu mới" };
    },
    submit_generation: () => {
      order.push("generate");
      return { ...project, text: "Lời thoại mới", transcript: "Lời mẫu mới", jobs: [pending] };
    },
    refresh_jobs: () => ({ ...project, text: "Lời thoại mới", transcript: "Lời mẫu mới", jobs: [pending] }),
  });
  fireEvent.change(await screen.findByRole("textbox", { name: "Nội dung đọc" }), { target: { value: "Lời thoại mới" } });
  fireEvent.change(screen.getByLabelText("Lời thoại mẫu"), { target: { value: "Lời mẫu mới" } });
  const generate = screen.getByRole("button", { name: "Tạo giọng nói" });
  fireEvent.click(generate);
  fireEvent.click(generate);
  expect(await screen.findByText("Đang gửi yêu cầu")).toBeTruthy();
  expect(order).toEqual(["script", "transcript", "generate"]);
});

test("retries a saved pending job after connection loss, preserving unsaved edits and showing its WAV", async () => {
  let disconnected = true;
  start({ ...project, jobs: [pending] }, {
    refresh_jobs: () => {
      if (disconnected) throw "Mất kết nối với máy chủ";
      return {
        ...project,
        jobs: [{ ...pending, status: "succeeded" }],
        versions: [{ id: "version-id", text: "Đoạn lời đã tạo", createdAt: pending.createdAt }],
      };
    },
    play_version: (args) => {
      expect(args).toEqual({ versionId: "version-id" });
      return new Uint8Array([82, 73, 70, 70]).buffer;
    },
  });
  const text = await screen.findByRole("textbox", { name: "Nội dung đọc" }) as HTMLTextAreaElement;
  fireEvent.change(text, { target: { value: "Bản nháp chưa lưu" } });
  const refresh = await screen.findByRole("button", { name: "Cập nhật tiến độ" });
  fireEvent.click(refresh);
  expect(await screen.findByText("Mất kết nối với máy chủ")).toBeTruthy();
  expect(screen.getByText("Đang gửi yêu cầu")).toBeTruthy();
  disconnected = false;
  fireEvent.click(refresh);
  expect(await screen.findByText("Đoạn lời đã tạo")).toBeTruthy();
  expect(text.value).toBe("Bản nháp chưa lưu");
  fireEvent.click(screen.getByRole("button", { name: "Phát WAV" }));
  expect(await screen.findByLabelText("Trình phát WAV")).toBeTruthy();
});
