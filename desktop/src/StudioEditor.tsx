import { AudioLines, CircleAlert, Download, FileText, Headphones, Mic, MoreHorizontal, Plus, Redo2, RefreshCw, SlidersHorizontal, Undo2, Upload, WandSparkles } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Modal } from "./Dialogs";
import { AudioControls } from "./AudioControls";
import { isActive, statuses } from "./History";
import type { Playback } from "./History";
import type { Job, Project, Version } from "./native";
import { currentVersion, isCurrent, newBlock, pinChangedRecordings, speaker } from "./studio";
import type { AudioEdit, Block, Studio, StudioVersion, Voice } from "./studio";
import { CloneOptions, generationSettings } from "./CloneOptions";
import type { CloneSettings } from "./CloneOptions";

const expressiveTags = [
  ["laughter", "tiếng cười"], ["sigh", "tiếng thở dài"], ["confirmation-en", "xác nhận (EN)"],
  ["question-en", "hỏi (EN)"], ["question-ah", "hỏi ah"], ["question-oh", "hỏi oh"],
  ["question-ei", "hỏi ei"], ["question-yi", "hỏi yi"], ["surprise-ah", "ngạc nhiên ah"],
  ["surprise-oh", "ngạc nhiên oh"], ["surprise-wa", "ngạc nhiên wa"], ["surprise-yo", "ngạc nhiên yo"],
  ["dissatisfaction-hnn", "không hài lòng hnn"],
] as const;

const speechControls = [
  ["pause", "Nghỉ 350 ms", ""], ["pause 500ms", "Nghỉ 500 ms", ""], ["pause 1s", "Nghỉ 1 giây", ""],
  ["slow", "Đọc chậm · 0,85×", "slow"], ["fast", "Đọc nhanh · 1,15×", "fast"],
  ["emphasis", "Nhấn mạnh và đọc chậm nhẹ", "emphasis"], ["spell", "Đọc từng chữ cái", "spell"],
] as const;

type Script = Pick<Studio, "blocks" | "voices" | "defaultVoiceId">;
type Confirmation = { title: string; body: string; action: string; apply: () => void };
const timestamp = new Intl.DateTimeFormat("vi-VN", { dateStyle: "short", timeStyle: "short" });
const jobsPerPage = 10;

type Props = {
  studio: Studio;
  project: Project;
  saveStatus: string;
  busy: boolean;
  refreshing: boolean;
  pollError: string;
  error: string;
  connected: boolean;
  cloneOptionsSupported: boolean | null;
  speechTagsSupported: boolean;
  playback: Playback | null;
  playAll: (versionIds: string[]) => void;
  sequence: { playback: Playback | null; next: () => void; stop: () => void; fail: () => void } | null;
  update: (studio: Studio) => void;
  chooseWord: () => Promise<string[] | null | undefined>;
  saveCharacter: (studio: Studio) => Promise<boolean>;
  deleteBlock: (id: string) => Promise<boolean>;
  deleteAllBlocks: () => Promise<boolean>;
  deleteRecording: (id: string) => Promise<boolean>;
  deleteRecordingHistory: () => Promise<boolean>;
  exportAudio: (versionIds: string[]) => Promise<string | null | undefined>;
  refresh: () => void;
  generate: (ids: string[], settings: CloneSettings | null) => void;
  retry: (id: string) => void;
  abandon: (id?: string) => void;
  clearFinished: () => void;
  chooseReference: () => Promise<[string, string] | null | undefined>;
  discardReference: () => void;
  previewReference: (id: string) => void;
  play: (id: string) => void;
};

function isStudioVersion(version: Version): version is StudioVersion {
  return typeof version.blockId === "string" && typeof version.durationMs === "number";
}

function scriptOf({ blocks, voices, defaultVoiceId }: Studio): Script {
  return { blocks, voices, defaultVoiceId };
}

function ineligible(studio: Studio, block: Block, jobs: Job[], supported: boolean, fixedDuration: boolean) {
  if (jobs.some((job) => job.blockId === block.id && isActive(job))) return "Đang xử lý";
  if (!block.text.trim()) return "Chưa có nội dung";
  if (Array.from(block.text).length > 2_000) return "Vượt quá 2.000 ký tự";
  const voice = speaker(studio, block);
  if (!voice) return "Chưa gán nhân vật";
  if (!voice.transcript.trim()) return "Thiếu lời thoại mẫu";
  const hasPace = /\[(?:pause(?:\s+[^\]]*)?|\/?(?:slow|fast|emphasis))\]/i.test(block.text);
  if (!supported && (hasPace || /\[\/?spell\]/i.test(block.text))) return "API chưa hỗ trợ thẻ nhịp đọc";
  if (fixedDuration && hasPace) return "Bỏ thời lượng cố định để dùng thẻ nhịp đọc";
  return "";
}

export function StudioEditor(props: Props) {
  const { studio, project, busy, connected, update, sequence } = props;
  const versions = project.versions.filter(isStudioVersion);
  const [tag, setTag] = useState<string>(expressiveTags[0][0]);
  const [control, setControl] = useState<string>("pause");
  const [cloneSettings, setCloneSettings] = useState<CloneSettings>({});
  const [selectedId, select] = useState(studio.blocks[0]?.id ?? "");
  const [showVoices, setShowVoices] = useState(false);
  const [tab, setTab] = useState<"script" | "audio" | "history">("script");
  const [menu, setMenu] = useState<string>();
  const [showProgress, setShowProgress] = useState(true);
  const [showInspector, setShowInspector] = useState(true);
  const [voiceDraft, setVoiceDraft] = useState<Voice | null>(null);
  const [validateVoice, setValidateVoice] = useState(false);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const [batch, setBatch] = useState(false);
  const [jobPage, setJobPage] = useState(1);
  const [exportedAudio, setExportedAudio] = useState<string>();
  const undo = useRef<Script[]>([]);
  const redo = useRef<Script[]>([]);
  const textInput = useRef(new Map<string, HTMLTextAreaElement>());

  useEffect(() => {
    if (!menu) return;
    function closeOutside(event: PointerEvent) {
      if (event.target instanceof Element && !event.target.closest(".studio-menu")) setMenu(undefined);
    }
    function closeOnEscape(event: KeyboardEvent) {
      if (event.key === "Escape") setMenu(undefined);
    }
    document.addEventListener("pointerdown", closeOutside);
    document.addEventListener("keydown", closeOnEscape);
    return () => {
      document.removeEventListener("pointerdown", closeOutside);
      document.removeEventListener("keydown", closeOnEscape);
    };
  }, [menu]);

  const selected = studio.blocks.find((block) => block.id === selectedId) ?? studio.blocks[0];
  const placement = selected ? studio.blocks.indexOf(selected) : -1;
  const blockIds = new Set(studio.blocks.map(({ id }) => id));
  const jobs = project.jobs.filter((job) => job.blockId && blockIds.has(job.blockId));
  const blockRecordings = studio.blocks.map((block) => currentVersion(studio, block, versions));
  const selectedRecording = blockRecordings[placement];
  const inspectorPlayback = showInspector && tab === "audio" && props.playback?.id === selectedRecording?.id
    ? props.playback : null;
  const playableIds = blockRecordings.flatMap((version) => version && version.durationMs > 0 ? [version.id] : []);
  const options = generationSettings(cloneSettings);
  const problems = studio.blocks.map((block) => ineligible(studio, block, jobs, props.speechTagsSupported,
    props.cloneOptionsSupported !== false && options?.duration !== undefined));
  const ready = studio.blocks.filter((_, index) => !problems[index]);
  const activeJobCount = jobs.filter(isActive).length;
  const failedJobCount = jobs.filter(({ status }) => status === "failed").length;
  const finishedJobCount = failedJobCount + jobs.filter(({ status }) => status === "cancelled").length;
  const progressJobs = jobs.filter((job) => job.status !== "succeeded");
  const jobPageCount = Math.max(1, Math.ceil(progressJobs.length / jobsPerPage));
  const currentJobPage = Math.min(jobPage, jobPageCount);
  if (jobPage !== currentJobPage) setJobPage(currentJobPage);
  const visibleJobs = progressJobs.slice((currentJobPage - 1) * jobsPerPage, currentJobPage * jobsPerPage);
  const missingVoiceField = voiceDraft && (
    !voiceDraft.name.trim() ? "Nhập tên nhân vật." :
    !voiceDraft.referenceId ? "Chọn tệp giọng mẫu cho nhân vật." :
    !voiceDraft.transcript.trim() ? "Nhập lời thoại khớp với giọng mẫu." : ""
  );

  function generate(ids: string[]) {
    if (options && props.cloneOptionsSupported === false) {
      setConfirmation({
        title: "Cấu hình chưa được API hỗ trợ",
        body: "API này tạo giọng bằng cấu hình mặc định. Các tùy chọn bạn đã nhập vẫn nằm trong biểu mẫu.",
        action: "Tạo với cấu hình mặc định",
        apply: () => props.generate(ids, null),
      });
      return;
    }
    props.generate(ids, options);
  }

  function edit(next: Partial<Script>) {
    undo.current = [...undo.current.slice(-49), scriptOf(studio)];
    redo.current = [];
    update(pinChangedRecordings(studio, { ...studio, ...next }, versions));
  }

  function undoScript(from: Script[], to: Script[]) {
    const previous = from.pop();
    if (!previous) return;
    to.push(scriptOf(studio));
    update({ ...studio, ...previous });
  }

  function clearScriptHistory() {
    undo.current = [];
    redo.current = [];
  }

  async function exportAudio() {
    setExportedAudio(undefined);
    const path = await props.exportAudio(playableIds);
    if (path) setExportedAudio(path);
  }

  async function importWord() {
    const paragraphs = await props.chooseWord();
    if (!paragraphs?.length) return;

    const imported = paragraphs.map((text) => newBlock(text));
    const [first] = studio.blocks;
    const usePlaceholder = studio.blocks.length === 1 && first.text === "" && first.voiceId === null
      && jobs.length === 0 && versions.length === 0;
    if (usePlaceholder) imported[0] = { ...first, text: paragraphs[0] };
    edit({ blocks: usePlaceholder ? imported : [...studio.blocks, ...imported] });
    select(imported[0].id);
    requestAnimationFrame(() => textInput.current.get(imported[0].id)?.focus());
  }

  function changeBlock(id: string, change: Partial<Block>) {
    edit({ blocks: studio.blocks.map((block) => block.id === id ? { ...block, ...change } : block) });
  }

  function insertBlock(index: number) {
    const block = newBlock();
    const blocks = [...studio.blocks];
    blocks.splice(index, 0, block);
    edit({ blocks });
    select(block.id);
    setMenu(undefined);
    requestAnimationFrame(() => textInput.current.get(block.id)?.focus());
  }

  function updateAudio(id: string, value?: AudioEdit) {
    const audioEdits = { ...studio.audioEdits };
    if (value) audioEdits[id] = value;
    else delete audioEdits[id];
    update({ ...studio, audioEdits });
  }

  function moveBlock(index: number, delta: number) {
    setMenu(undefined);
    const blocks = [...studio.blocks];
    const [block] = blocks.splice(index, 1);
    blocks.splice(index + delta, 0, block);
    edit({ blocks });
  }

  function insertTag(block: Block, opening: string, closing = "") {
    const input = textInput.current.get(block.id);
    if (!input) return;
    const before = block.text.slice(0, input.selectionStart);
    const after = block.text.slice(closing ? input.selectionEnd : input.selectionStart);
    const selectedText = closing ? block.text.slice(input.selectionStart, input.selectionEnd) : "";
    const start = (before && !/\s$/.test(before) ? " " : "") + "[" + opening + "]";
    const end = closing ? "[/" + closing + "]" : "";
    const addition = start + selectedText + end + (!/^\s/.test(after) ? " " : "");
    const cursor = before.length + (closing && !selectedText ? start.length : addition.length);
    changeBlock(block.id, { text: before + addition + after });
    requestAnimationFrame(() => { input.focus(); input.setSelectionRange(cursor, cursor); });
  }

  function confirmDeleteBlocks(entry?: { block: Block; index: number }) {
    setMenu(undefined);
    const block = entry?.block;
    setConfirmation({
      title: entry ? `Xoá đoạn ${entry.index + 1}` : "Xoá tất cả đoạn thoại",
      body: block ? "Văn bản và các bản WAV của đoạn sẽ bị xoá vĩnh viễn khỏi dự án." :
        `Toàn bộ ${studio.blocks.length} đoạn thoại và các bản WAV đi kèm sẽ bị xoá vĩnh viễn khỏi dự án.`,
      action: block ? "Xoá" : "Xoá tất cả",
      apply: () => {
        const removal = block ? props.deleteBlock(block.id) : props.deleteAllBlocks();
        void removal.then((deleted) => {
          if (!deleted) return;
          clearScriptHistory();
          if (!block || selectedId === block.id) select("");
        });
      },
    });
  }

  function confirmDeleteRecordingHistory() {
    setMenu(undefined);
    setConfirmation({
      title: "Xoá lịch sử bản thu",
      body: "Khi bạn xác nhận, toàn bộ bản thu WAV đã hoàn thành trong dự án sẽ bị xoá vĩnh viễn. Yêu cầu đang xử lý vẫn có thể tạo bản thu mới.",
      action: "Xoá lịch sử bản thu",
      apply: () => void props.deleteRecordingHistory().then((deleted) => {
        if (deleted) clearScriptHistory();
      }),
    });
  }

  function startVoice(voice?: Voice) {
    setValidateVoice(false);
    setVoiceDraft(voice ?? { id: crypto.randomUUID(), name: "", transcript: "", referenceId: "", referenceName: "" });
  }

  function closeVoice() {
    props.discardReference();
    setVoiceDraft(null);
  }

  function confirmRemoveVoice(voice: Voice) {
    closeVoice();
    setConfirmation({
      title: "Xóa nhân vật", body: `Xóa “${voice.name}” khỏi dự án? Các bản thu nằm trong thư mục dự án.`,
      action: "Xóa nhân vật", apply: () => edit({
        voices: studio.voices.filter(({ id }) => id !== voice.id),
        defaultVoiceId: studio.defaultVoiceId === voice.id ? null : studio.defaultVoiceId,
        blocks: studio.blocks.map((block) => block.voiceId === voice.id ? { ...block, voiceId: null } : block),
      }),
    });
  }

  return <div className="studio">
    <div className="studio-toolbar">
      <div className="panel-title"><FileText size={17} />Tạo giọng từ kịch bản</div>
      <div className="studio-actions">
        <span className="quiet" role="status">{props.saveStatus}</span>
      </div>
    </div>

    <section aria-label="Kịch bản">
      <div className="script-tools">
        <div className="studio-actions">
          <button type="button" className="button" aria-pressed={showVoices} onClick={() => setShowVoices(!showVoices)}><Mic size={15} />Nhân vật</button>
          <button type="button" className="button" aria-pressed={showInspector} onClick={() => setShowInspector(!showInspector)}><SlidersHorizontal size={15} />Chi tiết đoạn</button>
          <button type="button" className="button icon-control" aria-label="Hoàn tác kịch bản" title="Hoàn tác kịch bản" disabled={!undo.current.length || busy} onClick={() => undoScript(undo.current, redo.current)}><Undo2 size={17} /></button>
          <button type="button" className="button icon-control" aria-label="Làm lại kịch bản" title="Làm lại kịch bản" disabled={!redo.current.length || busy} onClick={() => undoScript(redo.current, undo.current)}><Redo2 size={17} /></button>
          <button type="button" className="button" disabled={busy} onClick={importWord}><Upload size={15} />Nạp Word</button>
        </div>
        <div className="studio-actions">
          <button type="button" className="button" disabled={!sequence && (busy || !playableIds.length)}
            onClick={sequence ? sequence.stop : () => props.playAll(playableIds)}><Headphones size={16} />{sequence ? "Dừng nghe" : "Nghe tất cả"}</button>
          <button type="button" className="button" disabled={busy || !playableIds.length}
            title="Gộp các bản thu đang dùng theo thứ tự đoạn thoại" onClick={exportAudio}><Download size={16} />Xuất audio</button>
          <div className="studio-menu">
            <button type="button" className="button icon-control" aria-label="Thao tác kịch bản"
              aria-expanded={menu === "script"} onClick={() => setMenu(menu === "script" ? undefined : "script")}><MoreHorizontal size={17} /></button>
            {menu === "script" && <div className="studio-menu-items">
              <button type="button" className="button delete-block" disabled={busy || !studio.blocks.length}
                onClick={() => confirmDeleteBlocks()}>Xoá tất cả</button>
              <button type="button" className="button delete-block" disabled={busy || !versions.length}
                onClick={confirmDeleteRecordingHistory}>Xoá lịch sử bản thu</button>
            </div>}
          </div>
          <button type="button" className="button primary" disabled={busy || !connected || !ready.length} onClick={() => setBatch(true)}><WandSparkles size={16} />Tạo giọng hàng loạt</button>
        </div>
        {sequence && <audio key={sequence.playback?.url} controls autoPlay src={sequence.playback?.url}
          aria-label="Trình phát kịch bản" onEnded={sequence.next} onError={sequence.fail} />}
      </div>
      {exportedAudio && <p className="feedback success studio-notice" role="status">Đã xuất audio · {exportedAudio}</p>}
      {!connected && <p className="feedback studio-notice">Thiết lập kết nối API để tạo giọng từ kịch bản.</p>}
      <CloneOptions value={cloneSettings} update={setCloneSettings} supported={props.cloneOptionsSupported} busy={busy} />
      <div className={`studio-columns ${showVoices ? "with-voices" : ""} ${showInspector ? "with-inspector" : ""}`}>
        {showVoices && <aside className="panel studio-voices" aria-label="Nhân vật dự án">
          <div className="panel-heading"><h2>Nhân vật</h2><button className="button icon-control" type="button" title="Thêm nhân vật" aria-label="Thêm nhân vật" disabled={busy} onClick={() => startVoice()}><Plus size={17} /></button></div>
          <div className="studio-panel-body">
            {studio.voices.length === 0 && <p className="quiet">Thêm một nhân vật từ WAV và lời thoại mẫu.</p>}
            <ul className="voice-list">
              {studio.voices.map((voice) => <li key={voice.id}>
                <button type="button" className="voice-edit" disabled={busy} onClick={() => startVoice(voice)}><span className="panel-icon"><Mic /></span><span><strong>{voice.name}</strong><small title={voice.referenceName}>{voice.referenceName}</small></span></button>
                <button type="button" className="button icon-control" disabled={busy} aria-label={`Nghe mẫu ${voice.name}`} title="Nghe mẫu" onClick={() => props.previewReference(voice.referenceId)}><Headphones size={15} /></button>
                {props.playback?.id === voice.referenceId && <audio controls autoPlay src={props.playback.url} aria-label={`Giọng mẫu ${voice.name}`} />}
              </li>)}
            </ul>
            {studio.voices.length > 0 && <label className="studio-field">Giọng mặc định
              <select value={studio.defaultVoiceId ?? ""} disabled={busy} onChange={(event) => edit({ defaultVoiceId: event.target.value || null })}>
                <option value="">Chưa chọn</option>
                {studio.voices.map((voice) => <option key={voice.id} value={voice.id}>{voice.name}</option>)}
              </select>
            </label>}
          </div>
        </aside>}

        <div className="panel studio-script">
          <header className="panel-heading">
            <div className="panel-title"><span className="panel-icon"><FileText /></span><h2>Các đoạn thoại</h2></div>
          </header>
          <div className="studio-panel-body blocks">
            {studio.blocks.map((block, index) => {
              const job = jobs.find((item) => item.blockId === block.id);
              const version = blockRecordings[index];
              const problem = problems[index];
              return <article className={`script-block ${selected?.id === block.id ? "selected" : ""}`} key={block.id}>
                <header>
                  <label htmlFor={`block-${block.id}`}>Đoạn {index + 1}</label>
                  <span className="quiet block-voice">{speaker(studio, block)?.name ?? "Chưa gán nhân vật"}</span>
                  <div className="studio-menu">
                    <button type="button" className="button icon-control" aria-label={`Thao tác đoạn ${index + 1}`}
                      aria-expanded={menu === block.id} onClick={() => setMenu(menu === block.id ? undefined : block.id)}><MoreHorizontal size={17} /></button>
                    {menu === block.id && <div className="studio-menu-items">
                      <button type="button" className="button" onClick={() => { select(block.id); setShowInspector(true); setMenu(undefined); }}>Chi tiết đoạn</button>
                      <button type="button" className="button" disabled={busy} onClick={() => insertBlock(index)}>Chèn đoạn trước</button>
                      <button type="button" className="button" disabled={busy} onClick={() => insertBlock(index + 1)}>Chèn đoạn sau</button>
                      <button type="button" className="button" disabled={busy || index === 0} onClick={() => moveBlock(index, -1)}>Đưa lên</button>
                      <button type="button" className="button" disabled={busy || index === studio.blocks.length - 1} onClick={() => moveBlock(index, 1)}>Đưa xuống</button>
                      <button type="button" className="button delete-block" disabled={busy} onClick={() => confirmDeleteBlocks({ block, index })}>Xoá đoạn</button>
                    </div>}
                  </div>
                </header>
                <textarea id={`block-${block.id}`} ref={(node) => {
                  if (node) textInput.current.set(block.id, node);
                  else textInput.current.delete(block.id);
                }} value={block.text} onFocus={() => select(block.id)} disabled={busy} rows={3} spellCheck={false}
                  placeholder="Nhập lời thoại…" onChange={(event) => changeBlock(block.id, { text: event.target.value })} />
                <footer>
                  <div className="block-state">
                    <span className="quiet">{Array.from(block.text).length} / 2.000</span>
                    {job && isActive(job) ? <span className="quiet">{statuses[job.status]}</span> :
                      version ? <span className={isCurrent(studio, block, version) ? "recording-ready" : "recording-stale"}>
                        {isCurrent(studio, block, version) ? "Có bản thu" : "Kịch bản hoặc giọng đã đổi"}
                      </span> : job?.status === "failed" ? <span className="recording-stale">Tạo giọng thất bại</span> : null}
                  </div>
                  <div className="studio-actions">
                    {version && <button type="button" className="button" disabled={busy || !version.durationMs} onClick={() => props.play(version.id)}>Nghe</button>}
                    <button type="button" className="button" disabled={busy || !connected || Boolean(problem)} title={problem || undefined}
                      onClick={() => generate([block.id])}><WandSparkles size={15} />Tạo giọng</button>
                  </div>
                </footer>
                {props.playback && !inspectorPlayback && version?.id === props.playback.id && <audio controls autoPlay src={props.playback.url} aria-label={`Bản thu đoạn ${index + 1}`} />}
              </article>;
            })}
            <button type="button" className="button add-block" disabled={busy} onClick={() => insertBlock(studio.blocks.length)}><Plus size={16} />Thêm đoạn</button>
          </div>
        </div>

        {showInspector && <aside className="panel studio-inspector" aria-label="Chi tiết đoạn thoại">
          <div className="panel-heading"><h2>{selected ? `Đoạn ${placement + 1}` : "Chi tiết đoạn"}</h2>
          </div>
          {selected && <div className="studio-panel-body">
            <div className="studio-tabs" aria-label="Chi tiết đoạn">
              {([["script", "Lời thoại"], ["audio", "Âm thanh"], ["history", "Lịch sử"]] as const).map(([id, label]) =>
                <button key={id} type="button" className="button" aria-pressed={tab === id} onClick={() => setTab(id)}>{label}</button>)}
            </div>
            {tab === "script" && <>
            <label className="studio-field">Nhân vật đoạn
              <select value={selected.voiceId ?? ""} disabled={busy} onChange={(event) => changeBlock(selected.id, { voiceId: event.target.value || null })}>
                <option value="">{studio.defaultVoiceId ? "Dùng giọng mặc định" : "Chưa gán"}</option>
                {studio.voices.map((voice) => <option key={voice.id} value={voice.id}>{voice.name}</option>)}
              </select>
            </label>
            <label className="studio-field">Thẻ biểu cảm
              <select value={tag} disabled={busy} onChange={(event) => setTag(event.target.value)}>
                {expressiveTags.map(([id, name]) => <option key={id} value={id}>{name} · [{id}]</option>)}
              </select>
            </label>
            <button type="button" className="button" disabled={busy} onClick={() => insertTag(selected, tag)}
              aria-label={`Chèn ${expressiveTags.find(([id]) => id === tag)?.[1]}`}>Chèn thẻ vào văn bản</button>
            <div className="inspector-actions">
              <label className="studio-field">Điều khiển nhịp đọc
                <select value={control} disabled={busy} onChange={(event) => setControl(event.target.value)}>
                  {speechControls.map(([id, label, close]) => <option key={id} value={id}>{label} · [{id}]{close ? "[/" + close + "]" : ""}</option>)}
                </select>
              </label>
              <button type="button" className="button" disabled={busy} onClick={() => {
                const entry = speechControls.find(([id]) => id === control);
                if (entry) insertTag(selected, entry[0], entry[2]);
              }}>Chèn thẻ nhịp đọc</button>
              {!props.speechTagsSupported && <p className="quiet">Để tạo WAV từ các thẻ này, API cần hỗ trợ điều khiển nhịp đọc.</p>}
            </div>
            </>}
            {tab === "audio" && (selectedRecording?.durationMs ? <AudioControls key={selectedRecording.id}
              version={selectedRecording} value={studio.audioEdits?.[selectedRecording.id]}
              change={(value) => updateAudio(selectedRecording.id, value)}
              play={() => props.play(selectedRecording.id)} busy={busy} />
              : <p className="quiet">Tạo giọng hoặc chọn bản thu để chỉnh âm thanh.</p>)}
            {inspectorPlayback && <audio key={inspectorPlayback.url} controls autoPlay src={inspectorPlayback.url}
              aria-label="Nghe thử âm thanh đã chỉnh" />}
            {tab === "history" && <>
            <h3>Lịch sử bản thu</h3>
            {versions.some((version) => version.blockId === selected.id && version.durationMs > 0
              && isCurrent(studio, selected, version) && version.id !== currentVersion(studio, selected, versions)?.id)
              && <p className="recording-ready recording-available">Có bản thu khác khớp với nội dung và giọng hiện tại.</p>}
            <div className="recordings">
              {versions.filter((version) => version.blockId === selected.id).map((version) => {
                const active = currentVersion(studio, selected, versions)?.id === version.id;
                return <Recording key={version.id} version={version} active={active} stale={!isCurrent(studio, selected, version)}
                  inlineAudio={!active} props={props} remove={() => setConfirmation({
                    title: "Xoá bản thu", body: "Tệp WAV của bản thu này sẽ bị xoá vĩnh viễn khỏi dự án.", action: "Xoá",
                    apply: () => void props.deleteRecording(version.id).then((deleted) => {
                      if (deleted) clearScriptHistory();
                    }),
                  })} activate={active ? undefined : () => setConfirmation({
                    title: "Dùng bản thu này", body: "App sẽ phát bản thu này khi bạn bấm Nghe ở đoạn thoại.", action: "Dùng bản thu",
                    apply: () => changeBlock(selected.id, { activeVersionId: version.id }),
                  })} />;
              })}
              {!versions.some((version) => version.blockId === selected.id) && <p className="quiet">Chưa có bản thu cho đoạn này.</p>}
            </div>
            </>}
          </div>}
        </aside>}
      </div>

      {(progressJobs.length > 0 || props.pollError) && <section className="panel studio-queue" aria-label="Tiến độ tạo giọng">
        <header className="panel-heading"><h2>Tiến độ tạo giọng</h2>
          <div className="studio-actions">
            <button type="button" className="button" aria-expanded={showProgress} onClick={() => setShowProgress(!showProgress)}>
              {showProgress ? "Thu gọn" : `${activeJobCount} đang theo dõi · ${finishedJobCount} đã kết thúc`}
            </button>
            {activeJobCount > 0 && <button type="button" className="button" disabled={busy || props.refreshing} onClick={props.refresh}><RefreshCw size={15} className={props.refreshing ? "spin" : ""} />Cập nhật tiến độ</button>}
          </div>
        </header>
        {showProgress && <div className="studio-panel-body">
          {progressJobs.length > 0 && <div className="studio-actions queue-actions">
            <button type="button" className="button" disabled={busy || activeJobCount === 0} onClick={() => setConfirmation({
              title: "Dừng theo dõi tất cả",
              body: `Ứng dụng sẽ dừng theo dõi ${activeJobCount} yêu cầu trên máy này. Dịch vụ có thể tiếp tục xử lý các yêu cầu đã nhận.`,
              action: "Dừng theo dõi tất cả",
              apply: () => props.abandon(),
            })}>Dừng theo dõi tất cả</button>
            <button type="button" className="button delete-block" disabled={busy || finishedJobCount === 0} onClick={() => setConfirmation({
              title: "Xoá tất cả đã kết thúc",
              body: `Xoá ${finishedJobCount} yêu cầu lỗi hoặc đã dừng khỏi danh sách tiến độ. Các yêu cầu đang theo dõi, đoạn thoại và bản WAV được giữ lại.`,
              action: "Xoá tất cả đã kết thúc",
              apply: props.clearFinished,
            })}>Xoá tất cả đã kết thúc</button>
          </div>}
          <div aria-live="polite">
            {props.pollError && <p className="feedback error"><CircleAlert size={15} /> {props.pollError}</p>}
            {visibleJobs.map((job) => {
              const index = studio.blocks.findIndex(({ id }) => id === job.blockId);
              const blocked = jobs.some((other) => other.blockId === job.blockId && isActive(other));
              return <div className="studio-job" key={job.id}>
                <div><strong>{index >= 0 ? `Đoạn ${index + 1}` : "Đoạn đã xóa"}{job.voiceName ? ` · ${job.voiceName}` : ""}</strong><p className="quiet">{statuses[job.status] ?? job.status}</p>{job.error && <p className="recording-stale">{job.error}</p>}</div>
                {isActive(job) && <button type="button" className="button" disabled={busy} onClick={() => setConfirmation({
                  title: "Dừng theo dõi yêu cầu", body: "Bạn có thể tạo lại đoạn này ngay. Dịch vụ có thể tiếp tục xử lý yêu cầu đã nhận.",
                  action: "Dừng theo dõi", apply: () => props.abandon(job.id),
                })}>Dừng theo dõi</button>}
                {(job.status === "failed" || job.status === "cancelled") && <button type="button" className="button" disabled={busy || !connected || blocked} title="Thử lại bằng nội dung và giọng của lần tạo trước" onClick={() => props.retry(job.id)}>Thử lại</button>}
              </div>;
            })}
          </div>
          {jobPageCount > 1 && <nav className="studio-actions studio-pagination" aria-label="Phân trang tiến độ tạo giọng">
            <button type="button" className="button" disabled={currentJobPage === 1} onClick={() => setJobPage(currentJobPage - 1)}>Trang trước</button>
            <span className="quiet" role="status">Trang {currentJobPage} / {jobPageCount}</span>
            <button type="button" className="button" disabled={currentJobPage === jobPageCount} onClick={() => setJobPage(currentJobPage + 1)}>Trang sau</button>
          </nav>}
        </div>}
      </section>}
    </section>

    {voiceDraft && <Modal title={studio.voices.some(({ id }) => id === voiceDraft.id) ? "Chỉnh sửa nhân vật" : "Thêm nhân vật"} busy={busy} close={closeVoice}>
      <form noValidate onSubmit={async (event) => {
        event.preventDefault();
        setValidateVoice(true);
        if (busy || missingVoiceField) return;
        const voice = { ...voiceDraft, name: voiceDraft.name.trim() };
        const voices = studio.voices.some(({ id }) => id === voice.id) ? studio.voices.map((item) => item.id === voice.id ? voice : item) : [...studio.voices, voice];
        const draft = pinChangedRecordings(studio, {
          ...studio, voices, defaultVoiceId: studio.voices.length === 0 ? voice.id : studio.defaultVoiceId,
        }, versions);
        if (!await props.saveCharacter(draft)) return;
        undo.current = [...undo.current.slice(-49), scriptOf(studio)];
        redo.current = [];
        setVoiceDraft(null);
      }}>
        <label className="studio-field">Tên nhân vật<input required maxLength={80} disabled={busy} value={voiceDraft.name} onChange={(event) => setVoiceDraft({ ...voiceDraft, name: event.target.value })} /></label>
        <div className="studio-field"><span>Giọng mẫu</span>
          <span className="quiet">{voiceDraft.referenceName || "WAV, MP3, M4A, FLAC · tối đa 5 MiB / 15 giây"}</span>
          <button type="button" className="button" disabled={busy} onClick={async () => {
            const file = await props.chooseReference();
            if (file) setVoiceDraft({ ...voiceDraft, referenceId: file[0], referenceName: file[1] });
          }}>{voiceDraft.referenceName ? "Đổi tệp audio" : "Chọn tệp audio"}</button>
        </div>
        <label className="studio-field">Lời thoại mẫu<textarea rows={3} maxLength={1000} required disabled={busy} value={voiceDraft.transcript} onChange={(event) => setVoiceDraft({ ...voiceDraft, transcript: event.target.value })} /></label>
        {validateVoice && missingVoiceField ? <p className="feedback error" role="alert">{missingVoiceField}</p> :
          props.error && <p className="feedback error" role="alert">{props.error}</p>}
        <div className="modal-actions studio-actions">
          {studio.voices.some(({ id }) => id === voiceDraft.id) && <button type="button" className="button" disabled={busy} onClick={() => confirmRemoveVoice(voiceDraft)}>Xóa nhân vật</button>}
          <button type="submit" className="button primary" disabled={busy}>Lưu nhân vật</button>
        </div>
      </form>
    </Modal>}

    {batch && <Modal title="Tạo giọng hàng loạt" busy={busy} close={() => setBatch(false)}>
      <p>{ready.length} đoạn sẽ được đưa vào hàng đợi.</p>
      {ready.length < studio.blocks.length && <ul className="batch-skipped">
        {studio.blocks.map((block, index) => {
          const reason = problems[index];
          return reason ? <li key={block.id}>Đoạn {index + 1} · {reason}</li> : null;
        })}
      </ul>}
      <div className="modal-actions">
        <button className="button" type="button" onClick={() => setBatch(false)}>Hủy</button>
        <button className="button primary" type="button" disabled={!ready.length || busy} onClick={() => { setBatch(false); generate(ready.map(({ id }) => id)); }}>Tạo {ready.length} đoạn</button>
      </div>
    </Modal>}

    {confirmation && <Modal title={confirmation.title} busy={busy} close={() => setConfirmation(null)}>
      <p>{confirmation.body}</p>
      <div className="modal-actions">
        <button type="button" className="button" onClick={() => setConfirmation(null)}>Hủy</button>
        <button type="button" className="button primary" disabled={busy} onClick={() => { confirmation.apply(); setConfirmation(null); }}>{confirmation.action}</button>
      </div>
    </Modal>}
  </div>;
}

function Recording({ version, active, stale, inlineAudio, props, activate, remove }: {
  version: StudioVersion; active: boolean; stale: boolean; inlineAudio: boolean; props: Props; activate?: () => void; remove: () => void;
}) {
  return <article className="recording">
    <div><AudioLines size={15} /><strong>{active ? "Đang dùng" : "WAV"}</strong>
      <time className="quiet" dateTime={version.createdAt}>{timestamp.format(new Date(version.createdAt))}</time></div>
    <p>{version.text}</p>
    {version.fileName && <p className="quiet" title={version.fileName}>{version.fileName}</p>}
    <p className={stale ? "recording-stale" : "quiet"}>
      {version.voiceName ?? "Giọng mẫu"} · {version.durationMs ? `${(version.durationMs / 1000).toFixed(2)} s` : "Thiếu tệp WAV"}
      {stale ? " · Đầu vào đã đổi" : ""}
    </p>
    <div className="studio-actions">
      <button type="button" className="button" disabled={props.busy || !version.durationMs} onClick={() => props.play(version.id)}>Nghe</button>
      <button type="button" className="button delete-block" disabled={props.busy} onClick={remove}>Xoá</button>
      {activate && <button type="button" className="button" disabled={props.busy || !version.durationMs} onClick={activate}>Dùng bản thu</button>}
    </div>
    {inlineAudio && props.playback?.id === version.id && <audio controls autoPlay src={props.playback.url} aria-label="Trình phát bản thu" />}
  </article>;
}
