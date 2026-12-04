import { KeyRound, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { Settings } from "./native";

export function Modal({ title, busy, close, children }: {
  title: string;
  busy: boolean;
  close: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => { dialog.close(); };
  }, []);

  return (
    <dialog ref={ref} aria-labelledby={titleId} onCancel={(event) => {
      event.preventDefault();
      if (!busy) close();
    }}>
      <header className="modal-heading">
        <h2 id={titleId}>{title}</h2>
        <button type="button" className="icon-button" aria-label="Đóng hộp thoại" disabled={busy} onClick={close}><X /></button>
      </header>
      {children}
    </dialog>
  );
}

export type ConnectionNotice = { text: string; error?: boolean };

export function SettingsDialog({ settings, busy, notice, close, save, test, clearNotice }: {
  settings: Settings;
  busy: boolean;
  notice: ConnectionNotice | null;
  close: () => void;
  save: (baseUrl: string, token: string | null) => Promise<Settings | undefined>;
  test: (baseUrl: string, token: string | null, changed: boolean) => Promise<void>;
  clearNotice: () => void;
}) {
  const [baseUrl, setBaseUrl] = useState(settings.baseUrl);
  const [token, setToken] = useState("");
  const [removeToken, setRemoveToken] = useState(false);
  const [checking, setChecking] = useState(false);
  const changed = baseUrl.trim() !== settings.baseUrl || Boolean(token.trim()) || removeToken;

  return (
    <Modal title="Kết nối API" busy={busy} close={close}>
      <p className="modal-copy api-setup-help" id="api-setup-help">Trên trang API Key của RAG Chatbot, bật quyền Tổng hợp giọng nói OmniVoice (audio:speech) cho cả dự án và khóa. Nhập Base URL kết thúc bằng /api/v1 và kiểm tra kết nối trước khi lưu.</p>
      <form onSubmit={async (event) => {
        event.preventDefault();
        const saved = await save(baseUrl.trim(), removeToken ? "" : token.trim() || null);
        if (saved) {
          setBaseUrl(saved.baseUrl);
          setToken("");
          setRemoveToken(false);
        }
      }}>
        <label className="field-label" htmlFor="api-url">Địa chỉ API</label>
        <input id="api-url" type="url" required disabled={busy} value={baseUrl} placeholder="https://ai.vienthongact.vn/api/v1" aria-describedby="api-setup-help" onChange={(event) => { setBaseUrl(event.target.value); clearNotice(); }} />
        <label className="field-label" htmlFor="api-token">Khóa API</label>
        <input id="api-token" type="password" autoComplete="new-password" disabled={busy || removeToken} value={token} placeholder={settings.hasToken ? "••••••••••••" : "Nhập khóa API"} onChange={(event) => { setToken(event.target.value); clearNotice(); }} />
        <p className="credential-note"><KeyRound size={15} />{settings.hasToken ? "Đã lưu khóa trong kho bảo mật của hệ điều hành." : "Khóa được lưu trong kho bảo mật của hệ điều hành."}</p>
        {settings.hasToken && (
          <label className="check-row"><input type="checkbox" checked={removeToken} disabled={busy} onChange={(event) => { setRemoveToken(event.target.checked); clearNotice(); }} /> Xóa khóa đã lưu</label>
        )}
        {notice && <p className={notice.error ? "feedback error" : "feedback success"} role={notice.error ? "alert" : "status"}>{notice.text}</p>}
        <div className="modal-actions">
          <button type="button" className="button" disabled={busy || checking || removeToken || !baseUrl.trim() || (!token.trim() && !settings.hasToken)} onClick={async () => {
            setChecking(true);
            try {
              await test(baseUrl.trim(), token.trim() || null, changed);
            } finally {
              setChecking(false);
            }
          }}>{checking ? "Đang kiểm tra…" : "Kiểm tra kết nối"}</button>
          <button type="submit" className="button primary" disabled={busy || !changed || !baseUrl.trim()}>Lưu cài đặt</button>
        </div>
      </form>
    </Modal>
  );
}
