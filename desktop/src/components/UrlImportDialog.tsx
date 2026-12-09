import { useState } from "react";
import { downloadUrlMedia, type DownloadedMedia } from "../api";
import type { T } from "../i18n";

export interface UrlDownloadError {
  url: string;
  error: string;
}

export interface UrlDownloadResult {
  files: DownloadedMedia[];
  errors: UrlDownloadError[];
  autoStart: boolean;
}

interface Props {
  /** The component stays mounted while closed, so a running download and its
   * per-link status survive closing and reopening the dialog. */
  open: boolean;
  t: T;
  limitGb: number;
  onClose: () => void;
  onDone: (result: UrlDownloadResult) => void;
}

type LineStatus = "" | "downloading" | "done" | "error";

/** One URL per line. Downloads happen here and become ordinary local files. */
export function UrlImportDialog({ open, t, limitGb, onClose, onDone }: Props) {
  const [raw, setRaw] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [statuses, setStatuses] = useState<LineStatus[]>([]);

  const lines = raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  const invalid = lines.filter((line) => !/^https?:\/\/\S+$/i.test(line));

  const validate = (): boolean => {
    if (lines.length === 0) {
      setError(t("urlDialogEmpty"));
      return false;
    }
    if (invalid.length > 0) {
      setError(t("urlDialogInvalid", { n: invalid.length }));
      return false;
    }
    setError("");
    return true;
  };

  const download = async (autoStart: boolean) => {
    if (busy || !validate()) return;
    setBusy(true);
    setStatuses(lines.map(() => "downloading"));
    const files: DownloadedMedia[] = [];
    const errors: UrlDownloadError[] = [];
    for (let i = 0; i < lines.length; i += 1) {
      try {
        const media = await downloadUrlMedia(lines[i], limitGb);
        files.push(media);
        setStatuses((prev) => prev.map((s, idx) => (idx === i ? "done" : s)));
      } catch (e) {
        errors.push({ url: lines[i], error: String(e) });
        setStatuses((prev) => prev.map((s, idx) => (idx === i ? "error" : s)));
      }
    }
    setBusy(false);
    onDone({ files, errors, autoStart });
    setRaw("");
    setStatuses([]);
  };

  if (!open) return null;

  return (
    <div className="confirm-backdrop" onMouseDown={onClose}>
      <div
        className="confirm-box url-dialog-box"
        role="dialog"
        aria-modal="true"
        aria-label={t("urlDialogTitle")}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="url-dialog-title">{t("urlDialogTitle")}</div>
        <div className="url-dialog-hint">
          {busy ? t("urlDialogBackgroundHint") : t("urlDialogHint")}
        </div>
        <textarea
          className="url-dialog-textarea"
          autoFocus
          spellCheck={false}
          disabled={busy}
          value={raw}
          placeholder={t("urlDialogPlaceholder")}
          onChange={(e) => {
            setRaw(e.target.value);
            setError("");
            setStatuses([]);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") onClose();
          }}
        />
        {statuses.length > 0 && (
          <div className="url-dialog-status-list">
            {lines.map((line, i) => (
              <div key={`${line}_${i}`} className={`url-dialog-status ${statuses[i]}`}>
                <span className="url-dialog-status-mark">
                  {statuses[i] === "done"
                    ? "✓"
                    : statuses[i] === "error"
                      ? "!"
                      : "…"}
                </span>
                <span className="url-dialog-status-url">{line}</span>
              </div>
            ))}
          </div>
        )}
        {error && <div className="url-dialog-error">{error}</div>}
        <div className="confirm-actions">
          <button className="btn" onClick={onClose}>
            {t("close")}
          </button>
          <button className="btn" disabled={busy} onClick={() => void download(false)}>
            {busy ? t("urlDialogDownloading") : t("urlDialogDownload")}
          </button>
          <button
            className="btn primary"
            disabled={busy}
            onClick={() => void download(true)}
          >
            {busy ? t("urlDialogDownloading") : t("urlDialogDownloadAndStart")}
          </button>
        </div>
      </div>
    </div>
  );
}
