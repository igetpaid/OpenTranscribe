import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type {
  AccelerationPrompt as AccelerationPromptT,
  AppState as AppStateT,
  HistoryEntry,
  Settings,
  TranscriptionResult,
} from "./types";
import {
  getAccelerationPrompt,
  getLiveState,
  getState,
  neoDiarizeFiles,
  neoDiarizeFilesWhisper,
  setSettings,
  startRecording,
  stopRecording,
  transcribeFiles,
} from "./api";
import { detectLang, makeT, type Lang } from "./i18n";
import { Header } from "./components/Header";
import { RecordZone } from "./components/RecordZone";
import { HistoryView } from "./components/HistoryView";
import { SettingsView } from "./components/SettingsView";
import { TranscribeView } from "./components/TranscribeView";
import { DiarizeView } from "./components/DiarizeView";
import { LiveView } from "./components/LiveView";
import { Overlay } from "./components/Overlay";
import { AccelerationPrompt } from "./components/AccelerationPrompt";
import { runStore } from "./transcribeStore";
import { diarizeStore, isWhisperAsr } from "./diarizeStore";
import { claimNames, wantedName } from "./outputNames";
import { liveStore } from "./liveStore";
import "./App.css";

export type View = "history" | "settings" | "transcribe" | "diarize" | "live";

export interface UiState {
  settings: Settings;
  history: HistoryEntry[];
  gpu: string;
  gpuVendor: string;
  vramMb: number;
  cudaReady: boolean;
  device: string;
  model: string;
  recording: boolean;
  engineState: "idle" | "listening" | "transcribing" | "loading" | "error";
  interim: string;
  level: number;
  micLevel: number;
  micError: string | null;
  lastError: string | null;
  provision: {
    active: boolean;
    label: string;
    percent: number;
    error: string | null;
  };
  retryProgress: Record<string, string>;
  modelProgress: { active: boolean; percent: number; downloaded: number; total: number };
}

const initialUi: UiState = {
  settings: {
    model: "large-v3-turbo",
    model_storage: "default",
    model_storage_dir: "",
    device: "auto",
    compute_type: "auto",
    microphone: "",
    hotwords: [],
    exclusions: [],
    initial_prompt: "",
    language: "auto",
    ui_language: "system",
    input_method: "clipboard",
    hold_key: "F8",
    toggle_key: "F9",
    translate_hold_key: "",
    translate_toggle_key: "",
    translate_to: "en",
    theme: "system",
    auto_start: true,
    auto_start_tray: true,
    show_overlay: true,
    overlay_position: "follow_cursor",
    overlay_bg_color: "#18191C",
    overlay_bg_opacity: 82,
    condition_on_previous_text: false,
    repetition_penalty: 1.2,
    no_speech_threshold: 0.72,
    log_prob_threshold: -1.0,
    compression_ratio_threshold: 2.4,
    temperature: "0.0",
    suppress_silence_hallucinations: true,
    vad_enabled: true,
    vad_min_silence_ms: 500,
    hotword_limit: 100,
    hotword_weight: 1,
    groq_prompt_mode: "default",
    groq_use_hotwords: true,
    groq_temperature: 0.0,
    groq_language: "auto",
    github_link: "https://github.com/igetpaid",
    vk_link: "https://vk.ru/club239672881",
    auto_clear_on_start: false,
    auto_clear_days: 0,
    groq_api_key: "",
    enabled_models: [],
    export_include_groq_key: false,
    default_model: "large-v3-turbo",
    transcribe_model: "large-v3-turbo",
    transcribe_format: "txt",
    transcribe_language: "auto",
    transcribe_translate: false,
    transcribe_translate_to: "en",
    transcribe_keep_original: true,
    transcribe_keep_temp_wav: false,
    transcribe_output_dir: "",
    transcribe_output_locked: false,
    transcribe_additional_open: true,
    transcribe_translate_open: true,
    transcribe_name_prefix: "",
    transcribe_name_suffix: "",
    url_download_limit_gb: 2,
    realtime_model: "large-v3-turbo",
    transcribe_merge: false,
    transcribe_merge_filenames: false,
    transcribe_merge_keep_separate: false,
    last_view: "history",
    persist_resets: [],
    api_enabled: true,
    api_http_enabled: false,
    api_http_port: 8765,
    api_http_token: "",
    api_use_hotwords: false,
    api_use_initial_prompt: false,
    api_use_groq_key: false,
    api_model: "",
    live_mic: "",
    live_keep_dictation: false,
    live_pause_sec: 2,
    live_paragraph: false,
    live_engine: "whisper",
    neo_device: "cuda",
    neo_model: "nemotron-3.5-asr-streaming-0.6b.q8_0.gguf",
    neo_diarize: false,
    live_model: "nemotron-live",
    live_language: "ru",
    live_format: "txt",
    live_with_time: false,
    live_translate: false,
    live_translate_to: "en",
    live_save_dir: "",
    diarize_asr_model: "gigaam-v3-e2e-rnnt-Q8_0.gguf",
    diarize_model: "Nemotron-3-Diarization.q8_0.gguf",
    diarize_format: "txt",
    diarize_language: "auto",
    diarize_translate: false,
    diarize_translate_to: "en",
    diarize_keep_original: true,
    diarize_output_dir: "",
    diarize_output_locked: false,
    diarize_translate_open: true,
    diarize_additional_open: false,
    diarize_show_retry: false,
    diarize_name_prefix: "",
    diarize_name_suffix: "",
    diarize_speaker_names: [],
    prompt_flags: {},
  },
  history: [],
  gpu: "",
  gpuVendor: "",
  vramMb: 0,
  cudaReady: false,
  device: "not loaded",
  model: "—",
  recording: false,
    engineState: "idle",
    interim: "",
    level: 0,
    micLevel: 0,
    micError: null,
    lastError: null,
    provision: { active: false, label: "", percent: 0, error: null },
    retryProgress: {},
    modelProgress: { active: false, percent: 0, downloaded: 0, total: 0 },
};

const langOf = (s: string): Lang => (s === "ru" || s === "en" ? s : detectLang());

export default function App() {
  const forced = new URLSearchParams(window.location.search).get("window");
  let winLabel = "";
  try {
    winLabel = getCurrentWebviewWindow().label;
  } catch {
    /* label metadata is optional; the URL parameter is authoritative */
  }
  if (forced === "overlay" || (!forced && winLabel === "overlay")) {
    return <OverlayHost />;
  }
  return <MainApp />;
}

function OverlayHost() {
  const [ui, setUi] = useState<UiState>(initialUi);
  const lang = langOf(ui.settings.ui_language);
  const t = makeT(lang);

  useEffect(() => {
    document.documentElement.classList.add("overlay-mode");
  }, []);

  useEffect(() => {
    const unsubs: Array<() => void> = [];
    const on = (ev: string, fn: (p: unknown) => void) => {
      listen(ev, (e) => fn(e.payload)).then((u) => unsubs.push(u));
    };
    on("recording-state", (p) => {
      const r = p as { recording: boolean };
      setUi((u) => ({
        ...u,
        recording: r.recording,
        engineState: r.recording ? "listening" : "transcribing",
        interim: r.recording ? "" : u.interim,
        lastError: r.recording ? null : u.lastError,
      }));
    });
    on("interim", (p) => setUi((u) => ({ ...u, interim: (p as { text: string }).text })));
    on("waveform", (p) => setUi((u) => ({ ...u, level: (p as { level: number }).level })));
    on("engine-state", (p) => {
      const s = (p as { state: string }).state;
      setUi((u) => ({ ...u, engineState: s as UiState["engineState"] }));
    });
    // Live-apply overlay appearance (background color/opacity) as soon as the
    // user changes it in Settings — no restart needed.
    on("settings-changed", () => {
      getState().then((st) => {
        setUi((u) => ({ ...u, settings: st.settings }));
      });
    });
    getState().then((st) => {
      setUi((u) => ({ ...u, settings: st.settings, gpu: st.status.gpu, device: st.status.device }));
    });
    return () => unsubs.forEach((u) => u());
  }, []);

  return <Overlay ui={ui} t={t} />;
}

function MainApp() {
  const [ui, setUi] = useState<UiState>(initialUi);
  const [accelPrompt, setAccelPrompt] = useState<AccelerationPromptT | null>(null);
  const [view, setView] = useState<View>("history");
  const [lang, setLang] = useState<Lang>(detectLang());
  const t = makeT(lang);
  const uiRef = useRef(ui);
  uiRef.current = ui;

  // Switch the tab AND remember it, so the next launch opens the same page
  // (the view must never reset by itself — see "settings" regression).
  const applyView = (v: View) => {
    setView(v);
    setSettings({ ...uiRef.current.settings, last_view: v }).catch(() => {});
  };

  const isView = (v: string): v is View =>
    v === "history" || v === "settings" || v === "transcribe" || v === "diarize" || v === "live";

  useEffect(() => {
    setLang(langOf(ui.settings.ui_language));
    const root = document.documentElement;
    const theme = ui.settings.theme;
    const dark =
      theme === "dark" || (theme === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
    root.setAttribute("data-theme", dark ? "dark" : "light");
  }, [ui.settings.ui_language, ui.settings.theme]);

  useEffect(() => {
    const unsubs: Array<() => void> = [];
    const on = (ev: string, fn: (p: unknown) => void) => {
      listen(ev, (e) => fn(e.payload)).then((u) => unsubs.push(u));
    };

    getState().then((st: AppStateT) => {
      // Restore the last selected tab (persisted in settings.json). Older
      // versions could store "about" as a top-level view; it now lives inside
      // Settings, so send those users to Settings instead of a dead view.
      const last = st.settings.last_view === "about" ? "settings" : st.settings.last_view;
      if (isView(last)) setView(last);
      setUi((u) => ({
        ...u,
        settings: st.settings,
        history: st.history.entries,
        gpu: st.status.gpu,
        gpuVendor: st.status.gpu_vendor,
        vramMb: st.status.vram_mb,
        cudaReady: st.status.cuda_ready,
        device: st.status.device,
        model: st.status.model,
        recording: st.status.recording,
      }));
    });

    getAccelerationPrompt()
      .then((p) => {
        if (p.show) setAccelPrompt(p);
      })
      .catch(() => {});

    on("provision-progress", (p) => {
      const r = p as { phase: string; label: string; percent: number };
      setUi((u) => ({
        ...u,
        provision: { active: true, label: r.label || "", percent: r.percent || 0, error: null },
      }));
    });
    on("provision-done", (p) => {
      const r = p as { ok: boolean; error?: string };
      // `provision-done` is also emitted by the engine runtime unpack; only
      // engine_status knows whether CUDA DLLs are actually installed.
      getState()
        .then((st) =>
          setUi((u) => ({
            ...u,
            cudaReady: st.status.cuda_ready,
            device: st.status.device,
            provision: {
              active: false,
              label: "",
              percent: r.ok ? 100 : u.provision.percent,
              error: r.ok ? null : (r.error ?? "provision failed"),
            },
          })),
        )
        .catch(() => {});
    });

    on("open-view", (p) => {
      const v = (p as { view: string }).view;
      if (isView(v)) applyView(v);
    });
    on("recording-state", (p) => {
      const r = p as { recording: boolean; trigger?: string };
      setUi((u) => ({
        ...u,
        recording: r.recording,
        engineState: r.recording ? "listening" : "transcribing",
        interim: r.recording ? "" : u.interim,
        lastError: r.recording ? null : u.lastError,
      }));
    });
    on("engine-state", (p) => {
      const s = (p as { state: string }).state;
      setUi((u) => ({ ...u, engineState: s as UiState["engineState"] }));
    });
    on("waveform", (p) => setUi((u) => ({ ...u, level: (p as { level: number }).level })));
    on("mic-level", (p) => setUi((u) => ({ ...u, micLevel: (p as { level: number }).level })));
    on("mic-level-error", (p) =>
      setUi((u) => ({ ...u, micError: (p as { error: string }).error })),
    );
    on("interim", (p) => setUi((u) => ({ ...u, interim: (p as { text: string }).text })));
    // Live tab: events are handled here (App is always mounted) so the stream
    // survives tab switches and is mirrored into a popped-out window.
    on("live-state", (p) => {
      const r = p as {
        active?: boolean;
        phase?: string;
        error?: string;
        model?: string;
        text?: string;
      };
      liveStore.setState({
        active: r.active,
        phase: r.phase as never,
        error: r.error ?? (r.phase === "error" ? "" : null),
        model: r.model,
        text: r.text,
      });
    });
    on("live-text", (p) => liveStore.setText((p as { text: string }).text));
    getLiveState()
      .then((st) => liveStore.setState({ active: st.active, text: st.text }))
      .catch(() => {});
    on("transcription-result", (p) => {
      const r = p as TranscriptionResult;
      setUi((u) => {
        const history = r.entry
          ? u.history.filter((h) => h.id !== r.entry!.id).concat(r.entry!)
          : u.history;
        return {
          ...u,
          history,
          interim: "",
          lastError: r.error,
          engineState: r.error ? "error" : "idle",
        };
      });
    });
    on("history-changed", () => {
      getState().then((st) => setUi((u) => ({ ...u, history: st.history.entries })));
    });
    on("retry-progress", (p) => {
      const r = p as { entry_id: string; phase: string };
      setUi((u) => {
        const rp = { ...u.retryProgress };
        if (r.phase === "done") {
          delete rp[r.entry_id];
        } else {
          rp[r.entry_id] = r.phase;
        }
        return { ...u, retryProgress: rp };
      });
    });
    on("model_progress", (p) => {
      const r = p as { percent: number; downloaded: number; total: number };
      const pct = r.percent || 0;
      // Progress indicators show the CURRENT action only: once it reaches
      // 100% the bar hides instead of lingering as a permanent info panel.
      setUi((u) => ({
        ...u,
        modelProgress: {
          active: pct < 100,
          percent: pct,
          downloaded: r.downloaded || 0,
          total: r.total || 0,
        },
      }));
    });
    on("loaded", () => {
      setUi((u) => ({ ...u, modelProgress: { active: false, percent: 0, downloaded: 0, total: 0 } }));
    });
    on("model-download-done", () => {
      setUi((u) => ({ ...u, modelProgress: { active: false, percent: 0, downloaded: 0, total: 0 } }));
    });
    // File transcription lives at the App level so it survives navigating
    // between tabs (a running batch is never cancelled/reset by view changes).
    on("file-transcription-progress", (raw) => {
      const p = raw as {
        phase: string;
        file: string | null;
        error?: string;
        output?: string;
        chars?: number;
        language?: string;
        percent?: number;
        elapsed_s?: number;
        eta_s?: number;
        duration_s?: number;
        position_s?: number;
        model?: string;
        device?: string;
        compute?: string;
        msg?: string;
        asr_s?: number;
        translate_to?: string;
        translate_s?: number;
        name?: string;
      };
      if (p.phase === "all_done") {
        // Dynamic queue: files dropped while the batch was running are still
        // marked "queued" — continue processing them automatically with the
        // same batch params instead of stopping.
        const remaining = runStore.files.filter((f) => f.status === "queued");
        const bp = runStore.batchParams;
        if (remaining.length > 0 && bp) {
          const paths = remaining.map((f) => f.path);
          claimNames(
            bp.outputDir,
            remaining.map((f) => wantedName(f.outputName, f.name, bp.format)),
          )
            .then((claimed) => {
              claimed.forEach((n, i) =>
                runStore.patchFile(remaining[i].id || remaining[i].name, {
                  outputName: n,
                  outputClaimed: true,
                }),
              );
              remaining.forEach((f) =>
                runStore.patchFile(f.id || f.name, { model: bp.model }),
              );
              runStore.setBatch({ ...bp, outputNames: claimed });
              runStore.setRunning(true);
              return transcribeFiles(paths, bp.outputDir, bp.model, bp.format, {
                language: bp.language || undefined,
                translate: bp.translate,
                translateTo: bp.translateTo,
                keepOriginal: bp.keepOriginal,
                keepTempWav: bp.keepTempWav,
                merge: bp.merge,
                mergeFilenames: bp.mergeFilenames,
                mergeKeepSeparate: bp.mergeKeepSeparate,
                outputNames: claimed,
              });
            })
            .catch(() => runStore.setRunning(false));
        } else {
          runStore.setRunning(false);
        }
        return;
      }
      if (p.phase === "merged") {
        runStore.setMergedFile({ name: p.name ?? "", path: p.output ?? "" });
        return;
      }
      runStore.setRunning(true);
      if (!p.file) return;
      runStore.patchFile(p.file, {
        status: p.phase as never,
        error: p.error,
        output: p.output,
        chars: p.chars,
        language: p.language,
        duration: p.duration_s,
        asr_s: p.asr_s,
        translate_to: p.translate_to,
        translate_s: p.translate_s,
      });
      if (p.elapsed_s != null && ["loading_model", "converting", "translating", "transcribing", "fallback"].includes(p.phase)) {
        const prog = {
          ...runStore.progress,
          [p.file]: {
            percent: p.percent ?? 0,
            elapsed_s: p.elapsed_s ?? 0,
            eta_s: p.eta_s ?? 0,
            duration_s: p.duration_s ?? 0,
            position_s: p.position_s ?? 0,
            model: p.model,
            device: p.device,
            compute: p.compute,
            msg: p.msg,
          },
        };
        runStore.setProgress(prog);
      }
      if (p.phase === "done" || p.phase === "error") {
        const prog = { ...runStore.progress };
        delete prog[p.file];
        runStore.setProgress(prog);
      }
    });
    // «По голосам» uses the same app-level lifecycle as file transcription:
    // events belong here, so navigating tabs never interrupts a batch and
    // files dropped mid-run are continued with the same parameters.
    on("diarize-progress", (raw) => {
      const p = raw as {
        phase: string;
        file?: string | null;
        output?: string;
        error?: string;
        chars?: number;
        language?: string;
        duration_s?: number;
        asr_s?: number;
        translate_to?: string;
        translate_s?: number;
        model?: string;
        diar_model?: string;
        speakers?: number;
      };
      if (p.phase === "all_done") {
        const remaining = diarizeStore.files.filter((f) => f.status === "queued");
        const bp = diarizeStore.batchParams;
        if (remaining.length > 0 && bp) {
          const paths = remaining.map((f) => f.path);
          claimNames(
            bp.outputDir,
            remaining.map((f) => wantedName(f.outputName, f.name, bp.format)),
          )
            .then((claimed) => {
              claimed.forEach((n, i) =>
                diarizeStore.patchFile(remaining[i].id || remaining[i].name, {
                  outputName: n,
                  outputClaimed: true,
                }),
              );
              diarizeStore.setBatch({ ...bp, outputNames: claimed });
              diarizeStore.setRunning(true);
              return isWhisperAsr(bp.asrModel)
                ? neoDiarizeFilesWhisper(
                    paths, bp.outputDir, bp.format, bp.language, bp.translate,
                    bp.translateTo, bp.asrModel, bp.diarModel, claimed, bp.keepOriginal,
                    bp.speakerNames,
                  )
                : neoDiarizeFiles(
                    paths, bp.outputDir, bp.format, bp.language, bp.translate,
                    bp.translateTo, bp.asrModel, bp.diarModel, claimed, bp.keepOriginal,
                    bp.speakerNames,
                  );
            })
            .catch(() => diarizeStore.setRunning(false));
        } else {
          diarizeStore.setRunning(false);
        }
        return;
      }
      diarizeStore.setRunning(true);
      if (!p.file) return;
      diarizeStore.patchFile(p.file, {
        status: p.phase as never,
        error: p.error,
        output: p.output,
        chars: p.chars,
        language: p.language,
        duration: p.duration_s,
        asr_s: p.asr_s,
        translate_to: p.translate_to,
        translate_s: p.translate_s,
        model: p.model,
        diarModel: p.diar_model,
        speakers: p.speakers,
      });
    });
    on("settings-changed", () => {
      getState().then((st) => {
        setUi((u) => ({ ...u, settings: st.settings }));
        setLang(langOf(st.settings.ui_language));
      });
    });

    return () => unsubs.forEach((u) => u());
  }, []);

  const toggleRecording = () => {
    if (ui.recording) {
      stopRecording();
    } else {
      startRecording("toggle", "ui").catch((e) => setUi((u) => ({ ...u, lastError: String(e) })));
    }
  };

  return (
    <div className="app">
      <Header ui={ui} view={view} setView={applyView} t={t} />
      <div className="app-body">
        {/* All views stay mounted (hidden via CSS) so a running transcription,
            a model download, or a settings draft never resets on tab switch. */}
        <div className={view === "history" ? "" : "view-hidden"}>
          <RecordZone ui={ui} onToggle={toggleRecording} t={t} />
          <HistoryView ui={ui} setUi={setUi} t={t} lang={lang} />
        </div>
        <div className={view === "settings" ? "" : "view-hidden"}>
          <SettingsView ui={ui} setUi={setUi} t={t} setLang={setLang} />
        </div>
        <div className={view === "transcribe" ? "" : "view-hidden"}>
          <TranscribeView ui={ui} t={t} active={view === "transcribe"} />
        </div>
        <div className={view === "diarize" ? "" : "view-hidden"}>
          <DiarizeView ui={ui} t={t} active={view === "diarize"} />
        </div>
        <div className={view === "live" ? "" : "view-hidden"}>
          <LiveView ui={ui} t={t} />
        </div>
      </div>
      {accelPrompt?.show && (
        <AccelerationPrompt
          prompt={accelPrompt}
          t={t}
          onClose={() => setAccelPrompt(null)}
          onDownloaded={() => {
            getState()
              .then((st) =>
                setUi((u) => ({
                  ...u,
                  cudaReady: st.status.cuda_ready,
                  device: st.status.device,
                })),
              )
              .catch(() => {});
          }}
        />
      )}
    </div>
  );
}
