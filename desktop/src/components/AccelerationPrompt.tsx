import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ensureCuda, setPromptFlag } from "../api";
import type { AccelerationPrompt as PromptT } from "../types";
import type { T } from "../i18n";

interface Props {
  prompt: PromptT;
  t: T;
  onClose: () => void;
  onDownloaded: () => void;
}

export function AccelerationPrompt({ prompt, t, onClose, onDownloaded }: Props) {
  const [busy, setBusy] = useState(false);
  const [percent, setPercent] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);

  useEffect(() => {
    let active = true;
    let unsub: (() => void) | undefined;
    listen("provision-progress", (e) => {
      if (!active) return;
      const p = e.payload as { percent?: number };
      setPercent(p.percent || 0);
    }).then((u) => {
      if (active) unsub = u;
      else u();
    });
    return () => {
      active = false;
      unsub?.();
    };
  }, []);

  const key = prompt.kind || "cuda_addon";
  const size = prompt.size_mb || 630;

  const download = () => {
    setBusy(true);
    setError(null);
    setPercent(0);
    ensureCuda()
      .then(() => {
        setBusy(false);
        setDone(true);
        onDownloaded();
      })
      .catch((e) => {
        setBusy(false);
        setError(String(e));
      });
  };

  const never = () => {
    setPromptFlag(key, "never").then(onClose).catch(onClose);
  };

  return (
    <div className="confirm-backdrop">
      <div className="confirm-box prompt-box">
        <div className="url-dialog-title">{t("accelPromptTitle")}</div>
        <div className="confirm-message">
          {t("accelPromptBody", { gpu: prompt.gpu || "—", size })}
        </div>
        {busy && (
          <>
            <div className="component-progress">
              <div
                className="component-progress-fill"
                style={{ width: `${Math.min(100, Math.max(0, percent))}%` }}
              />
            </div>
            <div className="storage-hint">{t("cudaDownloading", { p: Math.round(percent) })}</div>
          </>
        )}
        {error && (
          <div className="storage-hint error-text">{t("accelPromptError", { error })}</div>
        )}
        {done && <div className="storage-hint">{t("accelPromptDone")}</div>}
        <div className="storage-hint">{t("accelPromptHint")}</div>
        <div className="confirm-actions">
          {done ? (
            <button className="btn primary" onClick={onClose}>
              {t("close")}
            </button>
          ) : (
            <>
              <button className="btn" onClick={onClose} disabled={busy}>
                {t("accelPromptCancel")}
              </button>
              <button className="btn" onClick={never} disabled={busy}>
                {t("accelPromptNever")}
              </button>
              <button className="btn primary" onClick={download} disabled={busy}>
                {t(error ? "accelPromptRetry" : "accelPromptDownload")}
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
