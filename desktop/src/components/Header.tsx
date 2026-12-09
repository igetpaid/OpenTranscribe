import { useEffect, useRef, useState } from "react";
import { clearVram } from "../api";
import type { T } from "../i18n";
import type { UiState, View } from "../App";

interface Props {
  ui: UiState;
  view: View;
  setView: (v: View) => void;
  t: T;
}

export function Header({ ui, view, setView, t }: Props) {
  // Show the device used (or implied) for transcription: GPU (CUDA) or CPU.
  const deviceLabel =
    ui.device === "cuda" ? "GPU" : ui.device === "cpu" ? "CPU" : t("empty");

  // "Clear VRAM" unloads the dictation model. The label briefly confirms the
  // result so the click never looks like it did nothing.
  const [vram, setVram] = useState<"idle" | "busy" | "done" | "fail">("idle");
  const timer = useRef<number | null>(null);

  useEffect(() => () => {
    if (timer.current) window.clearTimeout(timer.current);
  }, []);

  const onClearVram = async () => {
    if (vram === "busy") return;
    setVram("busy");
    try {
      await clearVram();
      setVram("done");
    } catch {
      setVram("fail");
    }
    if (timer.current) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setVram("idle"), 2500);
  };

  const vramLabel =
    vram === "done" ? t("vramCleared") : vram === "fail" ? t("vramFailed") : t("clearVram");

  return (
    <header className="app-header">
      <div className="logo">
        <span className={`dot${ui.recording ? " recording" : ""}`} />
        {t("appName")}
      </div>
      <nav>
        <button className={view === "history" ? "active" : ""} onClick={() => setView("history")}>
          {t("navHistory")}
        </button>
        <button className={view === "settings" ? "active" : ""} onClick={() => setView("settings")}>
          {t("navSettings")}
        </button>
        <button className={view === "transcribe" ? "active" : ""} onClick={() => setView("transcribe")}>
          {t("navTranscribe")}
        </button>
        <button className={view === "diarize" ? "active" : ""} onClick={() => setView("diarize")}>
          {t("navDiarize")}
        </button>
        <button className={view === "live" ? "active" : ""} onClick={() => setView("live")}>
          {t("navLive")}
        </button>
      </nav>
      <div className="header-status">
        <button
          className={`vram-btn${vram === "done" ? " ok" : ""}${vram === "fail" ? " err" : ""}`}
          onClick={onClearVram}
          disabled={ui.recording || vram === "busy"}
        >
          <span>{vramLabel}</span>
          <span className="help-dot" title={t("clearVramHint")}>
            ?
          </span>
        </button>
        <div className="chip" title={t("deviceTitle")}>
          <span>{deviceLabel}</span>
        </div>
      </div>
    </header>
  );
}
