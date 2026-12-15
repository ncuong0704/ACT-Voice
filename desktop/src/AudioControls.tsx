import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import type { AudioEdit, StudioVersion } from "./studio";

const original: AudioEdit = { startMs: 0, endMs: null, speed: 1, semitones: 0 };

export function AudioControls({ version, value = original, change, play, busy }: {
  version: StudioVersion;
  value?: AudioEdit;
  change: (value?: AudioEdit) => void;
  play: () => void;
  busy: boolean;
}) {
  const [waveform, setWaveform] = useState<number[]>();
  const [waveError, setWaveError] = useState(false);
  const duration = version.durationMs;
  const start = value.startMs;
  const end = value.endMs ?? duration;

  useEffect(() => {
    let current = true;
    void invoke<number[]>("recording_waveform", { versionId: version.id }).then((samples) => {
      if (current) setWaveform(samples);
    }, () => {
      if (current) setWaveError(true);
    });
    return () => { current = false; };
  }, [version.id]);

  function apply(next: AudioEdit) {
    change(next.startMs || next.endMs !== null || next.speed !== 1 || next.semitones !== 0 ? next : undefined);
  }

  function setMark(mark: "start" | "end", position: number) {
    if (!Number.isFinite(position)) return;
    if (mark === "start") {
      apply({ ...value, startMs: Math.max(0, Math.min(end - 1, Math.round(position))) });
    } else {
      const last = Math.min(duration, Math.max(start + 1, Math.round(position)));
      apply({ ...value, endMs: last === duration ? null : last });
    }
  }

  return <div className="audio-controls">
    <h3>Cắt đầu và cuối</h3>
    <div className="trim-track">
      <div className="waveform" aria-hidden="true">
        {waveform?.map((peak, index) => <i key={index} style={{ height: `${Math.max(2, peak * 100)}%` }} />)}
        <span className="trim-region" style={{ left: `${start / duration * 100}%`, right: `${(duration - end) / duration * 100}%` }} />
      </div>
      <input type="range" aria-label="Kéo điểm bắt đầu" min={0} max={duration} value={start} disabled={busy}
        onChange={(event) => setMark("start", event.target.valueAsNumber)} />
      <input type="range" aria-label="Kéo điểm kết thúc" min={0} max={duration} value={end} disabled={busy}
        onChange={(event) => setMark("end", event.target.valueAsNumber)} />
    </div>
    {waveError && <p className="quiet" role="status">Không đọc được dạng sóng. Bạn vẫn có thể nhập mốc cắt.</p>}
    <div className="trim-fields">
      {([["start", "Đầu (ms)", start], ["end", "Cuối (ms)", end]] as const).map(([mark, label, position]) =>
        <label className="studio-field" key={mark}>{label}
          <input key={position} type="number" min={0} max={duration} defaultValue={position} disabled={busy}
            onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }}
            onBlur={(event) => {
              setMark(mark, event.target.valueAsNumber);
              event.target.value = String(mark === "start" ? start : end);
            }} />
        </label>)}
    </div>
    <label className="studio-field">Tốc độ · {value.speed.toFixed(2)}×
      <input aria-label="Tốc độ audio" type="range" min={0.5} max={2} step={0.05} value={value.speed} disabled={busy}
        onChange={(event) => apply({ ...value, speed: event.target.valueAsNumber })} />
    </label>
    <label className="studio-field">Cao độ · {value.semitones > 0 ? "+" : ""}{value.semitones} bán âm
      <input aria-label="Cao độ audio" type="range" min={-12} max={12} value={value.semitones} disabled={busy}
        onChange={(event) => apply({ ...value, semitones: event.target.valueAsNumber })} />
    </label>
    <div className="studio-actions">
      <button type="button" className="button" onClick={play} disabled={busy}>Nghe thử</button>
      <button type="button" className="button" onClick={() => change()} disabled={busy || value === original}>Đặt lại</button>
    </div>
  </div>;
}
