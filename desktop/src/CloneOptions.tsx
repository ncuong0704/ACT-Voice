export type CloneSettings = {
  language?: string;
  instruct?: string;
  speed?: number;
  duration?: number;
  num_step?: number;
  guidance_scale?: number;
  denoise?: boolean;
  preprocess_prompt?: boolean;
  postprocess_output?: boolean;
};

const languages = [
  ["vi", "Tiếng Việt"], ["en", "Tiếng Anh"], ["zh", "Tiếng Trung"], ["ja", "Tiếng Nhật"],
  ["ko", "Tiếng Hàn"], ["fr", "Tiếng Pháp"], ["de", "Tiếng Đức"], ["es", "Tiếng Tây Ban Nha"],
  ["th", "Tiếng Thái"], ["id", "Tiếng Indonesia"], ["ru", "Tiếng Nga"],
];

export function generationSettings(settings: CloneSettings): CloneSettings | null {
  const chosen = { ...settings };
  if (chosen.duration !== undefined) delete chosen.speed;
  if (!chosen.language) delete chosen.language;
  if (!chosen.instruct?.trim()) delete chosen.instruct;
  return Object.values(chosen).some((value) => value !== undefined) ? chosen : null;
}

export function CloneOptions({ value, update, supported, busy }: {
  value: CloneSettings;
  update: (options: CloneSettings) => void;
  supported: boolean | null;
  busy: boolean;
}) {
  const checkboxes = [
    ["denoise", "Khử nhiễu"],
    ["preprocess_prompt", "Tiền xử lý giọng mẫu"],
    ["postprocess_output", "Hậu xử lý bản thu"],
  ] as const;
  return (
    <details className="panel clone-options">
      <summary>Cấu hình Voice Clone</summary>
      <div className="studio-panel-body">
        {supported !== true && <p className="quiet">{supported === null ? "Đang xác định tùy chọn của API…" :
          "Bạn có thể chỉnh các tùy chọn ở đây. Để áp dụng chúng khi tạo giọng, API cần hỗ trợ cấu hình Voice Clone."}</p>}
        <fieldset disabled={busy}>
          <div className="clone-options-grid">
            <label className="studio-field">Ngôn ngữ
              <select value={value.language ?? ""} onChange={(event) => update({ ...value, language: event.target.value })}>
                <option value="">Tự nhận diện</option>
                {languages.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
              </select>
            </label>
            <label className="studio-field">Tốc độ · {value.speed ?? 1}×
              <input type="range" min={0.5} max={1.5} step={0.05} disabled={value.duration !== undefined}
                value={value.speed ?? 1} onChange={(event) => update({ ...value, speed: event.target.valueAsNumber })} />
            </label>
            <label className="studio-field">Thời lượng (giây)
              <input type="number" step="any" min={0.01} max={1398} placeholder="Tự động" value={value.duration ?? ""}
                onChange={(event) => update({ ...value, duration: event.target.value &&
                  Number.isFinite(event.target.valueAsNumber) ? Math.min(1398, Math.max(0.01, event.target.valueAsNumber)) : undefined })} />
            </label>
            <label className="studio-field">Số bước suy luận · {value.num_step ?? 32}
              <input type="range" min={4} max={64} step={1} value={value.num_step ?? 32}
                onChange={(event) => update({ ...value, num_step: event.target.valueAsNumber })} />
            </label>
            <label className="studio-field">Guidance Scale (CFG) · {value.guidance_scale ?? 2}
              <input type="range" min={0} max={4} step={0.1} value={value.guidance_scale ?? 2}
                onChange={(event) => update({ ...value, guidance_scale: event.target.valueAsNumber })} />
            </label>
            <label className="studio-field clone-instruction">Hướng dẫn cách đọc
              <select value={value.instruct ?? ""} onChange={(event) => update({ ...value, instruct: event.target.value })}>
                <option value="">Theo giọng mẫu</option>
                <option value="whisper">Thì thầm</option>
                <option value="very low pitch">Cao độ rất thấp</option>
                <option value="low pitch">Cao độ thấp</option>
                <option value="moderate pitch">Cao độ trung bình</option>
                <option value="high pitch">Cao độ cao</option>
                <option value="very high pitch">Cao độ rất cao</option>
              </select>
            </label>
          </div>
          <div className="studio-actions">
            {checkboxes.map(([key, label]) => <label className="check-row" key={key}>
              <input type="checkbox" checked={value[key] ?? true} onChange={(event) => update({ ...value, [key]: event.target.checked })} />{label}
            </label>)}
            <button type="button" className="button" onClick={() => update({})}>Dùng mặc định</button>
          </div>
        </fieldset>
      </div>
    </details>
  );
}
