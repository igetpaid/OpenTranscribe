import type { T } from "../i18n";
import type { UiState } from "../App";

interface Props {
  ui: UiState;
  onToggle: () => void;
  t: T;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(0)} MB`;
}

export function RecordZone({ ui, onToggle, t }: Props) {
  const { hold_key: hold, toggle_key: toggle } = ui.settings;
  // While recording the button is a "Отмена" (cancel) — it immediately stops
  // the session without the "start speaking" lag.
  const label = ui.recording ? t("cancel") : t("record");
  const mp = ui.modelProgress;

  return (
    <div className="record-zone">
      {mp.active && (
        <div className="model-download">
          <div className="model-download-text">
            {t("modelDownloading")} {mp.percent}%{mp.total > 0 ? ` (${formatBytes(mp.downloaded)} / ${formatBytes(mp.total)})` : ""}
          </div>
          <div className="model-download-bar">
            <div className="model-download-fill" style={{ width: `${mp.percent}%` }} />
          </div>
        </div>
      )}
      <button
        className={`record-btn${ui.recording ? " recording" : ""}`}
        onClick={onToggle}
        disabled={mp.active}
        title={ui.recording ? t("stop") : t("record")}
      >
        {label}
      </button>
      <div className="record-hint">
        {t("holdHint")} — <b>{hold}</b>
        <br />
        {t("toggleHint")} — <b>{toggle}</b>
      </div>
    </div>
  );
}
