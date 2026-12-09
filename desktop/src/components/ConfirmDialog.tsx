import type { T } from "../i18n";

interface Props {
  t: T;
  message: string;
  confirmLabel?: string;
  onConfirm: () => void;
  onCancel: () => void;
}

/** Small in-app confirmation. Native window.confirm is unreliable in a
 * Tauri webview (it can be auto-dismissed), so destructive actions use this. */
export function ConfirmDialog({ t, message, confirmLabel, onConfirm, onCancel }: Props) {
  return (
    <div className="confirm-backdrop" onMouseDown={onCancel}>
      <div
        className="confirm-box"
        role="dialog"
        aria-modal="true"
        aria-label={message}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="confirm-message">{message}</div>
        <div className="confirm-actions">
          <button className="btn" onClick={onCancel}>
            {t("cancel")}
          </button>
          <button className="btn danger" onClick={onConfirm} autoFocus>
            {confirmLabel ?? t("delete")}
          </button>
        </div>
      </div>
    </div>
  );
}
