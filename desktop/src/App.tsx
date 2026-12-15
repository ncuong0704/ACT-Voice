import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { AudioLines, CircleAlert, FileAudio, FileText, Folder, FolderOpen, FolderPlus, Mic, Save, Settings2, Upload, WandSparkles } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Modal, SettingsDialog } from "./Dialogs";
import type { ConnectionNotice } from "./Dialogs";
import { History, isActive } from "./History";
import type { Playback } from "./History";
import type { Project, Settings } from "./native";
import { StudioEditor } from "./StudioEditor";
import type { AudioEdit, Studio } from "./studio";

const scriptLimit = 2000;
const transcriptLimit = 1000;
const defaultApiUrl = "https://ai.vienthongact.vn/api/v1";
type Panel = "create" | "settings" | "exit";
type PlaybackRequest = { kind: "reference"; id: string }
  | { kind: "version"; id: string; edit?: AudioEdit }
  | { kind: "sequence"; ids: string[]; index: number; edits?: Studio["audioEdits"] };

function message(error: unknown) {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "Có lỗi xảy ra. Vui lòng thử lại.";
}

async function readAudio(command: string, args: Record<string, unknown>) {
  const bytes = await invoke<ArrayBuffer | number[]>(command, args);
  return new Blob([Array.isArray(bytes) ? Uint8Array.from(bytes) : bytes], { type: "audio/wav" });
}

export default function App() {
  const [project, setProject] = useState<Project | null>(null);
  const [text, setText] = useState("");
  const [transcript, setTranscript] = useState("");
  const [studio, setStudioState] = useState<Studio>();
  const draftStudio = useRef<Studio | undefined>(undefined);
  const savedStudio = useRef<Studio | undefined>(undefined);
  const saveFlight = useRef<Promise<number> | null>(null);
  const closeAfterSave = useRef<() => Promise<unknown>>(async () => {});
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [projectSession, setProjectSession] = useState(0);
  const [settings, setSettings] = useState<Settings>({ baseUrl: defaultApiUrl, hasToken: false });
  const [checkedConnection, setCheckedConnection] = useState(false);
  const [cloneOptionsSupported, setCloneOptionsSupported] = useState<boolean | null>(false);
  const [speechTagsSupported, setSpeechTagsSupported] = useState(false);
  const [panel, setPanel] = useState<Panel | null>(null);
  const [projectName, setProjectName] = useState("");
  const [busy, setBusy] = useState(true);
  const locked = useRef(true);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState<ConnectionNotice | null>(null);
  const [pollError, setPollError] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const refreshFlight = useRef<Promise<void> | null>(null);
  const operation = useRef(0);
  const [playbackRequest, setPlaybackRequest] = useState<PlaybackRequest | null>(null);
  const [loadedAudio, setLoadedAudio] = useState<{ request: PlaybackRequest; playback: Playback } | null>(null);
  const playback = loadedAudio?.request === playbackRequest ? loadedAudio.playback : null;
  const playingAll = playbackRequest?.kind === "sequence";

  function loadProject(next: Project) {
    setProject(next);
    setText(next.text);
    setTranscript(next.transcript);
    setStudio(next.studio);
    savedStudio.current = next.studio;
    setSaveError("");
    setProjectSession((session) => session + 1);
    setPlaybackRequest(null);
    setPollError("");
  }

  function setStudio(next: Studio | undefined) {
    draftStudio.current = next;
    setStudioState(next);
  }

  useEffect(() => {
    const project = invoke<Project | null>("get_project").then((current) => {
      if (current) loadProject(current);
    });
    const settings = invoke<Settings>("get_settings").then(setSettings);
    void Promise.allSettled([project, settings]).then((results) => {
      const failures = results.filter((result) => result.status === "rejected");
      if (failures.length) setError(failures.map((result) => message(result.reason)).join(" "));
      locked.current = false;
      setBusy(false);
    });
  }, []);

  useEffect(() => {
    if (!playbackRequest) return;
    const id = playbackRequest.kind === "sequence" ? playbackRequest.ids[playbackRequest.index] : playbackRequest.id;
    const edit = playbackRequest.kind === "sequence" ? playbackRequest.edits?.[id]
      : playbackRequest.kind === "version" ? playbackRequest.edit : undefined;
    const audio = playbackRequest.kind === "reference"
      ? readAudio("play_reference", { referenceId: id })
      : readAudio("play_version", { versionId: id, ...(edit ? { edit } : {}) });
    let cancelled = false;
    let url: string | undefined;
    void audio.then((wav) => {
      if (cancelled) return;
      url = URL.createObjectURL(wav);
      setLoadedAudio({ request: playbackRequest, playback: { id, url } });
    }).catch((cause: unknown) => {
      if (cancelled) return;
      setError(message(cause));
      setPlaybackRequest(null);
    });
    return () => {
      cancelled = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [playbackRequest]);

  useEffect(() => {
    setCloneOptionsSupported(settings.hasToken ? null : false);
    setSpeechTagsSupported(false);
    if (!settings.hasToken) return;
    let current = true;
    void invoke<{ cloneOptions: boolean; speechTags: boolean }>("speech_capabilities").then(
      (capabilities) => {
        if (!current) return;
        setCloneOptionsSupported(capabilities.cloneOptions);
        setSpeechTagsSupported(capabilities.speechTags);
      },
      () => { if (current) setCloneOptionsSupported(false); },
    );
    return () => { current = false; };
  }, [settings, checkedConnection]);

  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    const listener = getCurrentWindow().onCloseRequested(async (event) => {
      event.preventDefault();
      if (locked.current) return;
      await closeAfterSave.current();
    });
    void listener.catch((cause: unknown) => setError(message(cause)));
    return () => { void listener.then((unlisten) => unlisten()).catch(() => {}); };
  }, []);

  const poll = useCallback(async () => {
    if (locked.current || refreshFlight.current) return;
    setRefreshing(true);
    const previousOperation = operation.current;
    const flight = invoke<Project>("refresh_jobs")
      .then((next) => {
        if (previousOperation === operation.current) { setProject(next); setPollError(""); }
      })
      .catch((cause: unknown) => {
        if (previousOperation === operation.current) setPollError(message(cause));
      })
      .finally(() => { refreshFlight.current = null; setRefreshing(false); });
    refreshFlight.current = flight;
    await flight;
  }, []);

  const active = project?.jobs.some(isActive) ?? false;
  useEffect(() => {
    if (!active) return;
    const timer = window.setInterval(poll, 2500);
    window.addEventListener("online", poll);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("online", poll);
    };
  }, [active, poll]);

  async function run<T>(action: () => Promise<T>, fail: (error: string) => void = setError) {
    if (locked.current) return;
    locked.current = true;
    operation.current += 1;
    setBusy(true);
    setError("");
    try {
      await saveFlight.current?.catch(() => {});
      return await action();
    } catch (cause) {
      fail(message(cause));
    } finally {
      locked.current = false;
      setBusy(false);
    }
  }

  function updateProgress(command: string, args?: Record<string, string>) {
    void run(async () => {
      const next = await invoke<Project>(command, args);
      setProject(next);
      if (!next.jobs.some(isActive)) setPollError("");
    });
  }

  const scriptLength = Array.from(text).length;
  const transcriptLength = Array.from(transcript).length;
  const dirtyScript = Boolean(project && project.text !== text);
  const dirtyTranscript = Boolean(project && project.transcript !== transcript);
  const dirtyStudio = studio !== undefined && studio !== savedStudio.current;
  const dirty = dirtyScript || dirtyTranscript;
  const hasConnection = Boolean(settings.baseUrl && settings.hasToken);
  const generationHint = !project ? "Tạo hoặc mở dự án để bắt đầu." :
    active ? "Dự án đang xử lý một yêu cầu." :
    !hasConnection ? "Thiết lập kết nối API để tạo giọng nói." :
    !project.referenceName ? "Chọn tệp giọng mẫu để tiếp tục." :
    !transcript.trim() ? "Nhập lời thoại có trong giọng mẫu." :
    !text.trim() ? "Nhập nội dung cần đọc." :
    scriptLength > scriptLimit || transcriptLength > transcriptLimit ? "Rút gọn phần văn bản vượt giới hạn." : "";

  function showPanel(next: Panel | null) {
    setError("");
    setNotice(null);
    if (next === "create") setProjectName("");
    setPanel(next);
  }

  function openProject() {
    void run(async () => {
      await saveStudio();
      const next = await invoke<Project | null>("open_project");
      if (next) loadProject(next);
      setPanel(null);
    });
  }

  function saveScript() {
    return invoke<Project>("save_script", { text }).then(setProject);
  }

  function saveTranscript() {
    return invoke<Project>("save_transcript", { transcript }).then(setProject);
  }

  async function saveStudio() {
    const draft = draftStudio.current;
    if (!draft) return undefined;
    if (draft === savedStudio.current) return draft.revision;
    return persistStudio(draft);
  }

  async function persistStudio(draft: Studio) {
    const before = draftStudio.current;
    const previous = savedStudio.current;
    const orderChanged = previous && (previous.blocks.length !== draft.blocks.length ||
      previous.blocks.some((block, index) => block.id !== draft.blocks[index]?.id));
    const ticket = operation.current;
    const revision = await invoke<number>("save_studio", { studio: { ...draft, revision: previous?.revision ?? draft.revision } });
    const saved = { ...draft, revision };
    savedStudio.current = saved;
    const latest = draftStudio.current;
    setStudio(latest === before ? saved : latest && { ...latest, revision });
    setSaveError("");
    if (orderChanged) {
      const project = await invoke<Project | null>("get_project").catch(() => null);
      if (project?.studio?.revision === revision && operation.current === ticket) setProject(project);
    }
    return saved.revision;
  }

  useEffect(() => {
    if (busy || !studio || studio === savedStudio.current) return;
    const timer = window.setTimeout(() => {
      if (locked.current || saveFlight.current || draftStudio.current !== studio) return;
      setSaving(true);
      const pending = persistStudio(studio);
      saveFlight.current = pending;
      void pending.catch((cause: unknown) => setSaveError(message(cause))).finally(() => {
        saveFlight.current = null;
        setSaving(false);
      });
    }, 400);
    return () => window.clearTimeout(timer);
  }, [studio, busy]);

  useEffect(() => {
    closeAfterSave.current = () => run(async () => {
      await saveStudio();
      await invoke("close_editor");
    }, (error) => { setError(error); setPanel("exit"); });
  });

  async function deleteFromProject(command: string, args: Record<string, string> = {}) {
    return Boolean(await run(async () => {
      const next = await invoke<Project>(command, { studio: draftStudio.current, ...args });
      if (!next.studio) throw new Error("Không đọc được dự án sau khi xoá.");
      setProject(next);
      savedStudio.current = next.studio;
      setStudio(next.studio);
      setSaveError("");
      setPlaybackRequest(null);
      return true;
    }));
  }

  function generate() {
    void run(async () => {
      if (dirtyScript) await saveScript();
      if (dirtyTranscript) await saveTranscript();
      setPollError("");
      try {
        setProject(await invoke<Project>("submit_generation"));
      } catch (cause) {
        const current = await invoke<Project | null>("get_project").catch(() => null);
        if (current) setProject(current);
        throw cause;
      }
    });
  }

  function startPlayback(request: PlaybackRequest) {
    setError("");
    setPlaybackRequest(request);
  }

  function play(versionId: string) {
    startPlayback({ kind: "version", id: versionId, edit: draftStudio.current?.audioEdits?.[versionId] });
  }

  function advancePlayback() {
    setPlaybackRequest((current) => {
      if (current !== playbackRequest || current?.kind !== "sequence") return current;
      const index = current.index + 1;
      return index < current.ids.length ? { ...current, index } : null;
    });
  }

  return (
    <>
      <header className="app-bar">
        <div className="app-bar-inner">
          <div className="brand"><span className="brand-icon"><AudioLines /></span><span>ACT Voice</span></div>
          <nav aria-label="Thao tác dự án" className="app-actions">
            {project && <>
              <button type="button" className="button" disabled={busy} onClick={() => showPanel("create")}><FolderPlus size={17} />Tạo dự án</button>
              <button type="button" className="button" disabled={busy} onClick={openProject}><FolderOpen size={17} />Mở dự án</button>
            </>}
            <button type="button" className="button settings-button" disabled={busy} onClick={() => showPanel("settings")}><Settings2 size={17} />Kết nối API</button>
          </nav>
        </div>
      </header>

      <main>
        {project && <header className="workspace-heading">
          <div className="workspace-name">
            <h1>{project.name}</h1>
            <p title={project.path}><Folder size={15} /><span>{project.path}</span></p>
          </div>
          <button type="button" className="connection-status" disabled={busy} onClick={() => showPanel("settings")}><span className={`status-dot ${checkedConnection ? "ready" : ""}`} />{checkedConnection ? "Đã kiểm tra API" : hasConnection ? "Đã lưu cấu hình API" : "Chưa thiết lập API"}</button>
        </header>}
        {error && !panel && <p className="feedback error global-error" role="alert"><CircleAlert size={17} />{error}</p>}
        {!project ? <section className="panel welcome-studio" aria-labelledby="welcome-title">
          <div className="welcome-copy">
            <h1 id="welcome-title">Chào mừng đến với<br />ACT Voice</h1>
            <p>Tạo lời đọc từ kịch bản và lưu từng đoạn WAV trong dự án.</p>
            <div className="studio-actions">
              <button type="button" className="button primary" disabled={busy} onClick={() => showPanel("create")}><FolderPlus size={17} />Tạo dự án</button>
              <button type="button" className="button" disabled={busy} onClick={openProject}><FolderOpen size={17} />Mở dự án</button>
            </div>
          </div>
          <div className="welcome-wave" aria-hidden="true">
            {[8, 15, 26, 47, 29, 58, 79, 43, 91, 70, 97, 64, 38, 72, 55, 29, 43, 24, 12, 6].map((height, index) =>
              <i key={index} style={{ height: `${height}%` }} />)}
          </div>
        </section> : studio ? <StudioEditor key={projectSession} studio={studio} project={project}
          saveStatus={saveError ? `Chưa lưu được · ${saveError}` : saving ? "Đang tự lưu…" : dirtyStudio ? "Đang chờ lưu…" : "Đã tự lưu"}
          busy={busy} refreshing={refreshing} pollError={pollError}
          error={error}
          connected={hasConnection} playback={playingAll ? null : playback} update={setStudio}
          playAll={(ids) => startPlayback({ kind: "sequence", ids, index: 0, edits: studio.audioEdits })}
          sequence={playingAll ? {
            playback,
            next: advancePlayback,
            stop: () => setPlaybackRequest(null),
            fail: () => {
              setError("Không phát được bản thu WAV.");
              setPlaybackRequest(null);
            },
          } : null}
          chooseWord={() => run(() => invoke<string[] | null>("choose_word_document"))}
          cloneOptionsSupported={cloneOptionsSupported}
          speechTagsSupported={speechTagsSupported}
          saveCharacter={async (draft) => (await run(() => persistStudio(draft))) !== undefined}
          deleteBlock={(blockId) => deleteFromProject("delete_block", { blockId })}
          deleteAllBlocks={() => deleteFromProject("delete_all_blocks")}
          deleteRecording={(versionId) => deleteFromProject("delete_recording", { versionId })}
          deleteRecordingHistory={() => deleteFromProject("delete_recording_history")}
          exportAudio={(versionIds) => run(async () => {
            await saveStudio();
            return invoke<string | null>("export_audio", { versionIds });
          })}
          refresh={() => void poll()}
          generate={(blockIds, cloneSettings) => void run(async () => {
            const revision = await saveStudio();
            if (revision !== undefined) setProject(await invoke<Project>("generate_blocks", { blockIds, revision, cloneSettings }));
          })}
          retry={(id) => void run(async () => { setProject(await invoke<Project>("retry_generation", { id })); })}
          abandon={(id) => id ? updateProgress("abandon_generation", { id }) : updateProgress("abandon_all_generations")}
          clearFinished={() => updateProgress("clear_finished_generations")}
          chooseReference={() => run(() => invoke<[string, string] | null>("choose_studio_reference"))}
          discardReference={() => void run(() => invoke("discard_studio_reference"))}
          previewReference={(referenceId) => startPlayback({ kind: "reference", id: referenceId })}
          play={play}
        /> : <>
        <div className="workspace-grid">
          <section className="panel script" aria-labelledby="script-title">
            <header className="panel-heading">
              <div className="panel-title"><span className="panel-icon"><FileText /></span><h2 id="script-title"><label htmlFor="script-field">Nội dung đọc</label></h2></div>
              <span className={`character-count ${scriptLength > scriptLimit ? "over-limit" : ""}`} id="script-count">{scriptLength} / {scriptLimit}</span>
            </header>
            <div className="script-body">
              <textarea id="script-field" aria-describedby="script-count" aria-invalid={scriptLength > scriptLimit} value={text} onChange={(event) => setText(event.target.value)} placeholder={project ? "Nhập hoặc dán nội dung cần chuyển thành giọng nói…" : "Tạo hoặc mở dự án để nhập nội dung đọc."} disabled={!project || busy} spellCheck={false} />
            </div>
            <footer className="script-footer">
              <div className="script-hint" id="generation-hint">{generationHint || (dirty ? "Có thay đổi chưa lưu" : "Sẵn sàng tạo giọng nói")}</div>
              <div className="editor-actions">
                <button type="button" className="button" disabled={!dirtyScript || scriptLength > scriptLimit || busy} onClick={() => void run(saveScript)}><Save size={16} />Lưu nội dung</button>
                <button type="button" className="button primary" disabled={Boolean(generationHint) || busy} aria-describedby="generation-hint" onClick={generate}><WandSparkles size={17} />Tạo giọng nói</button>
              </div>
            </footer>
          </section>

          <section className="panel reference" aria-labelledby="reference-title">
            <header className="panel-heading">
              <div className="panel-title"><span className="panel-icon"><Mic /></span><h2 id="reference-title">Giọng mẫu</h2></div>
            </header>
            <div className="reference-body">
              <div className="reference-file">
                <span className="file-icon"><FileAudio size={21} /></span>
                <div><p title={project?.referenceName ?? undefined}>{project?.referenceName ?? "Chưa chọn tệp mẫu"}</p><span>WAV, MP3, M4A, FLAC · tối đa 5 MiB / 15 giây</span></div>
              </div>
              <button type="button" className="button upload" disabled={!project || busy || transcriptLength > transcriptLimit} onClick={() => void run(async () => {
                const next = await invoke<Project | null>("choose_reference", { transcript });
                if (next) setProject(next);
              })}><Upload size={16} />{project?.referenceName ? "Đổi tệp audio" : "Chọn tệp audio"}</button>
              <div className="transcript-label">
                <label htmlFor="transcript-field" className="field-label">Lời thoại mẫu</label>
                <span className={`character-count ${transcriptLength > transcriptLimit ? "over-limit" : ""}`} id="transcript-count">{transcriptLength} / {transcriptLimit}</span>
              </div>
              <textarea id="transcript-field" aria-describedby="transcript-count" aria-invalid={transcriptLength > transcriptLimit} disabled={!project || busy} placeholder="Nhập lời thoại đúng theo đoạn ghi âm mẫu…" spellCheck={false} value={transcript} onChange={(event) => setTranscript(event.target.value)} />
              <button type="button" className="button save-transcript" disabled={!dirtyTranscript || transcriptLength > transcriptLimit || busy} onClick={() => void run(saveTranscript)}><Save size={16} />Lưu lời thoại</button>
            </div>
          </section>
        </div>

        <History jobs={project?.jobs ?? []} versions={project?.versions ?? []} playback={playback} busy={busy} refreshing={refreshing} pollError={pollError} refresh={() => void poll()} play={play} />
        </>}
      </main>

      {panel === "create" && <Modal title="Tạo dự án" busy={busy} close={() => showPanel(null)}>
        <form onSubmit={(event) => {
          event.preventDefault();
          if (!projectName.trim()) return;
          void run(async () => {
            await saveStudio();
            const next = await invoke<Project | null>("create_project", { name: projectName.trim() });
            if (next) { loadProject(next); setPanel(null); }
          });
        }}>
          <label htmlFor="project-name" className="field-label">Tên dự án</label>
          <input id="project-name" required placeholder="Ví dụ: Lời dẫn tập 1" value={projectName} disabled={busy} onChange={(event) => setProjectName(event.target.value)} />
          {error && <p className="feedback error" role="alert">{error}</p>}
          <div className="modal-actions">
            <button type="button" className="button" disabled={busy} onClick={() => showPanel(null)}>Hủy</button>
            <button type="submit" className="button primary" disabled={busy || !projectName.trim()}><FolderPlus size={16} />Chọn thư mục</button>
          </div>
        </form>
      </Modal>}

      {panel === "exit" && <Modal title="Đóng ACT Voice" busy={busy} close={() => showPanel(null)}>
        <p className="modal-copy">Dự án có thay đổi chưa lưu.</p>
        {error && <p className="feedback error" role="alert">{error}</p>}
        <div className="modal-actions">
          <button type="button" className="button" disabled={busy} onClick={() => showPanel(null)}>Quay lại</button>
          <button type="button" className="button" disabled={busy} onClick={() => void run(() => invoke("close_editor"))}>Bỏ thay đổi</button>
          <button type="button" className="button primary" disabled={busy} onClick={() => void run(async () => {
            await saveStudio();
            await invoke("close_editor");
          })}>Lưu và đóng</button>
        </div>
      </Modal>}

      {panel === "settings" && <SettingsDialog settings={settings} busy={busy} notice={notice} close={() => showPanel(null)} clearNotice={() => setNotice(null)}
        save={(baseUrl, token) => run(async () => {
          const saved = await invoke<Settings>("save_settings", { baseUrl, token });
          setSettings(saved);
          setCheckedConnection(false);
          setNotice({ text: "Đã lưu cài đặt kết nối." });
          return saved;
        }, (error) => setNotice({ text: error, error: true }))}
        test={(baseUrl, token, changed) => run(async () => {
          setNotice(null);
          if (!changed) setCheckedConnection(false);
          const projectId = await invoke<string | null>("test_connection", { baseUrl, token });
          if (!changed) setCheckedConnection(true);
          setNotice({ text: projectId ? `Đã kết nối OmniVoice với dự án API ${projectId}.` : "Kết nối thành công." });
        }, (error) => setNotice({ text: error, error: true }))}
      />}
    </>
  );
}
