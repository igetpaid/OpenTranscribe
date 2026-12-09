import { useEffect, useState } from "react";
import type { T } from "../i18n";
import type { Lang } from "../i18n";
import type { UiState } from "../App";
import { ConfirmDialog } from "./ConfirmDialog";
import {
  clearHistory,
  clearHistoryExceptSession,
  copyText,
  deleteHistoryEntry,
  formatDuration,
  formatLang,
  formatMs,
  formatTime,
  GROQ_TURBO_MODEL,
  modelPretty,
  retryTranscription,
  listModels,
  setSettings,
} from "../api";

interface Props {
  ui: UiState;
  setUi: (fn: (u: UiState) => UiState) => void;
  t: T;
  lang: Lang;
}

export function HistoryView({ ui, setUi, t }: Props) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [models, setModels] = useState<string[]>([]);
  const [modelSels, setModelSels] = useState<Map<string, string>>(new Map());
  const [showClearMenu, setShowClearMenu] = useState(false);
  const [pendingConfirm, setPendingConfirm] = useState<{
    message: string;
    action: () => void;
  } | null>(null);

  useEffect(() => {
    listModels()
      .then(setModels)
      .catch(() => {});
  }, []);

  const getSel = (e: { id: string; model: string }) =>
    modelSels.get(e.id) ?? e.model;

  // "large-v3-turbo (fallback)" must map back to the real model id so the
  // select highlights the model that actually transcribed (not the fallback label).
  // Legacy "groq(online)" entries map to the current turbo model id.
  const normSel = (s: string) =>
    s.replace(/ \(fallback\)$/, "").replace("groq(online)", GROQ_TURBO_MODEL);

  const setSel = (id: string, model: string) => {
    setModelSels((prev) => {
      const next = new Map(prev);
      next.set(id, model);
      return next;
    });
  };

  const entries = [...ui.history].sort((a, b) => b.created_at - a.created_at);

  const totalChars = entries.reduce((s, e) => s + e.chars, 0);
  const totalAudio = entries.reduce((s, e) => s + e.audio_duration, 0);
  const totalAsr = entries.reduce((s, e) => s + e.asr_ms, 0);

  const onCopy = async (key: string, text: string) => {
    await copyText(text);
    setCopiedKey(key);
    setTimeout(() => setCopiedKey(null), 1500);
  };

  const onDelete = (id: string) => {
    setPendingConfirm({
      message: t("confirmDelete"),
      action: () => deleteHistoryEntry(id),
    });
  };

  const onRetry = (id: string) => {
    if (models.length === 0) {
      listModels().then(setModels);
    }
    const sel = getSel(ui.history.find((e) => e.id === id) ?? { id, model: ui.settings.model });
    retryTranscription(id, sel)
      .catch(() => {});
  };

  const onGlobalModelChange = (newModel: string) => {
    const newSettings = { ...ui.settings, model: newModel };
    setSettings(newSettings)
      .then(() => setUi((u) => ({ ...u, settings: newSettings, model: newModel })))
      .catch(() => {});
  };

  const onClearAll = () => {
    setShowClearMenu(false);
    setPendingConfirm({
      message: t("confirmClear"),
      action: () => clearHistory(),
    });
  };

  const onClearExceptSession = () => {
    setShowClearMenu(false);
    setPendingConfirm({
      message: t("confirmClearExcept"),
      action: () => clearHistoryExceptSession(),
    });
  };

  return (
    <div>
        <div className="history-toolbar">
        <div className="history-stats">
          <div className="stat-card stat-entries">
            <div className="stat-val">{entries.length}</div>
            <div className="stat-label">{t("totalEntries")}</div>
          </div>
          <div className="stat-card stat-chars">
            <div className="stat-val">{totalChars.toLocaleString("ru-RU")}</div>
            <div className="stat-label">{t("totalChars")}</div>
          </div>
          <div className="stat-card stat-audio">
            <div className="stat-val">{formatDuration(totalAudio)}</div>
            <div className="stat-label">{t("totalAudio")}</div>
          </div>
          <div className="stat-card stat-asr">
            <div className="stat-val">{formatMs(totalAsr)}</div>
            <div className="stat-label">{t("asrTime")}</div>
          </div>
          <div className="stat-card model-card">
            <select
              value={ui.settings.model}
              onChange={(e) => onGlobalModelChange(e.target.value)}
              title={t("modelLabel")}
            >
              {(models.length ? models : [ui.settings.model]).map((m) => (
                <option key={m} value={m}>{modelPretty(m)}</option>
              ))}
            </select>
          </div>
        </div>
        <div className="history-clear-wrap">
          <button className="btn danger" onClick={() => setShowClearMenu(!showClearMenu)}>
            {t("clearHistory")}
          </button>
          {showClearMenu && (
            <div className="history-clear-menu">
              <button className="btn small danger" onClick={onClearAll}>{t("clearAll")}</button>
              <button className="btn small" onClick={onClearExceptSession}>{t("clearExceptSession")}</button>
            </div>
          )}
        </div>
      </div>

      {entries.length === 0 && <div className="empty">{t("noHistory")}</div>}

      {entries.map((e) => {
        const phase = ui.retryProgress[e.id];
        const isLoading = phase === "loading_model";
        const isTranscribing = phase === "transcribing";
        const isRetrying = !!phase;

        return (
          <div className={`entry${e.error ? " error" : ""}`} key={e.id}>
            <div className="entry-top">
              <span className="time">{formatTime(e.created_at)}</span>
              <div className="entry-top-actions">
                <button
                  className="icon-btn"
                  title={t("copy")}
                  onClick={() => onCopy(`${e.id}:main`, e.source_text || e.text)}
                >
                  {copiedKey === `${e.id}:main` ? (
                    <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="2"><path d="M3 8.5l3 3 7-7"/></svg>
                  ) : (
                    <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5"><rect x="5" y="5" width="9" height="9" rx="1.5"/><path d="M3 11V3.5A1.5 1.5 0 014.5 2H11"/></svg>
                  )}
                </button>
                {e.source_text && (
                  <button
                    className="icon-btn"
                    title={t("copyTranslated")}
                    onClick={() => onCopy(`${e.id}:trans`, e.text)}
                  >
                    {copiedKey === `${e.id}:trans` ? (
                      <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="2"><path d="M3 8.5l3 3 7-7"/></svg>
                    ) : (
                      <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5"><path d="M2 4h7M5.5 2v2M4 12h10M8.5 10v2M10 6l3 6M10 6l-3 6M3 6h5"/></svg>
                    )}
                  </button>
                )}
                <button
                  className="icon-btn"
                  title={t("retry")}
                  disabled={isRetrying || !e.has_audio}
                  onClick={() => onRetry(e.id)}
                >
                  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5"><path d="M2.5 8a5.5 5.5 0 019.4-3.8M13.5 8a5.5 5.5 0 01-9.4 3.8"/><path d="M12 1v3.5h-3.5M4 15v-3.5h3.5"/></svg>
                </button>
                <select
                  className="model-select"
                  value={normSel(getSel(e))}
                  disabled={isRetrying}
                  onChange={(ev) => setSel(e.id, ev.target.value)}
                  title={t("modelLabel")}
                >
                  {(models.length ? models : [ui.settings.model]).map((m) => (
                    <option key={m} value={m}>{modelPretty(m)}</option>
                  ))}
                </select>
                <button
                  className="icon-btn danger"
                  title={t("delete")}
                  onClick={() => onDelete(e.id)}
                >
                  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5"><path d="M3 3l10 10M13 3L3 13"/></svg>
                </button>
              </div>
            </div>
            {isRetrying && (
              <div className="entry-retry-status">
                {isLoading && <span className="retry-loading">{t("retryLoading")}</span>}
                {isTranscribing && <span className="retry-transcribing">{t("retryTranscribing")}</span>}
                <div className="retry-progress-bar">
                  <div className={`retry-progress-fill${isLoading ? " loading" : ""}`} />
                </div>
              </div>
            )}
            {e.error ? (
              <div className="entry-text" style={{ color: "var(--danger)" }}>
                {t("statusError")}: {e.error}
              </div>
            ) : (
              <>
                {e.source_text && (
                  <div className="entry-source">{e.source_text}</div>
                )}
                <div className="entry-text">{e.text || "…"}</div>
              </>
            )}
            <div className="entry-meta">
              {e.language && <span className="badge">{formatLang(e.language)}</span>}
              <span className="badge">{t("chars")}: {e.chars}</span>
              <span className="badge">{t("charsPerSec")}: {e.chars_per_sec || "—"}</span>
              <span className="badge">{t("asrTime")}: {formatMs(e.asr_ms)}</span>
              <span className="badge">{t("audioDur")}: {formatDuration(e.audio_duration)}</span>
              <span className="badge">{modelPretty(e.model)}</span>
            </div>
          </div>
        );
      })}

      {pendingConfirm && (
        <ConfirmDialog
          t={t}
          message={pendingConfirm.message}
          onCancel={() => setPendingConfirm(null)}
          onConfirm={() => {
            pendingConfirm.action();
            setPendingConfirm(null);
          }}
        />
      )}
    </div>
  );
}
