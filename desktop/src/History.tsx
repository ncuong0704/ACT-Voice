import { AudioLines, CircleAlert, Headphones, Play, RefreshCw } from "lucide-react";
import type { Job, Version } from "./native";

export const statuses: Record<string, string> = {
  pending: "Đang gửi yêu cầu",
  queued: "Đang chờ xử lý",
  running: "Đang tạo giọng nói",
  succeeded: "Hoàn thành",
  failed: "Tạo giọng nói thất bại",
  cancelled: "Đã hủy",
};

const date = new Intl.DateTimeFormat("vi-VN", { dateStyle: "short", timeStyle: "short" });

export function isActive(job: Job) {
  return ["pending", "queued", "running"].includes(job.status);
}

export type Playback = { id: string; url: string };

export function History({ jobs, versions, playback, busy, refreshing, pollError, refresh, play }: {
  jobs: Job[];
  versions: Version[];
  playback: Playback | null;
  busy: boolean;
  refreshing: boolean;
  pollError: string;
  refresh: () => void;
  play: (id: string) => void;
}) {
  const ordered = [...versions].sort((left, right) => Date.parse(right.createdAt) - Date.parse(left.createdAt));
  const recentJobs = jobs.filter((job) => job.status !== "succeeded");
  return (
    <section className="panel history" aria-labelledby="history-title">
      <header className="panel-heading">
        <div className="panel-title"><span className="panel-icon"><Headphones /></span><h2 id="history-title">Bản thu đã tạo</h2></div>
        {jobs.some(isActive) && <button type="button" className="button" disabled={busy || refreshing} onClick={refresh}><RefreshCw size={15} className={refreshing ? "spin" : ""} />Cập nhật tiến độ</button>}
      </header>
      {(recentJobs.length > 0 || pollError) && <div className="jobs" aria-live="polite">
        {pollError && <p className="feedback error">{pollError}</p>}
        {recentJobs.map((job) => (
          <div className="job-row" key={job.id}>
            {isActive(job) ? <span className="status-dot active" /> : <CircleAlert size={16} />}
            <div><strong>{statuses[job.status] ?? job.status}</strong>{job.error && <p>{job.error}</p>}</div>
            <time dateTime={job.createdAt}>{date.format(new Date(job.createdAt))}</time>
          </div>
        ))}
      </div>}
      {ordered.length === 0 ? (
        <div className="empty-history"><AudioLines size={24} /><p>Chưa có bản thu</p></div>
      ) : (
        <ol className="versions">
          {ordered.map((version) => (
            <li key={version.id}>
              <div className="version-row">
                <span className="version-icon"><AudioLines size={19} /></span>
                <div className="version-description">
                  <p>{version.text}</p>
                  <div><span>WAV</span><time dateTime={version.createdAt}>{date.format(new Date(version.createdAt))}</time></div>
                </div>
                <div className="version-actions">
                  <button type="button" className="button" disabled={busy} onClick={() => play(version.id)}><Play size={16} />Phát WAV</button>
                </div>
              </div>
              {playback?.id === version.id && <audio key={playback.url} controls autoPlay src={playback.url} aria-label="Trình phát WAV" />}
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}
