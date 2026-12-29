import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { T } from "../i18n";
import type { Lang } from "../i18n";
import type { UiState } from "../App";
import type { Settings } from "../types";
import type { ModuleStatus } from "../api";
import { AboutView } from "./AboutView";
import { ConfirmDialog } from "./ConfirmDialog";
import { HotkeyCapture } from "./HotkeyCapture";
import { TRANSLATE_LANGS } from "../langs";
import { ASR_LANGS } from "../asrlangs";
import {
  allModels,
  clearHistory,
  copyText,
  ensureCuda,
  exportConfig,
  getRecordingDir,
  importConfig,
  listMicrophones,
  listModels,
  modelDirs,
  modelPretty,
  getSystemInfo,
  modulesDownload,
  modulesList,
  modulesRemove,
  modulesVerify,
  openInExplorer,
  openLink,
  openTextFile,
  pickModelFolder,
  readTextFile,
  setSettings,
  startMicMonitor,
  stopMicMonitor,
  testGroqService,
  writeTextFile,
} from "../api";

interface Props {
  ui: UiState;
  setUi: (fn: (u: UiState) => UiState) => void;
  t: T;
  setLang: (l: Lang) => void;
}

type Tab = "general" | "online" | "overlay" | "recognition" | "model" | "modules" | "hotkeys" | "translate" | "mic" | "input" | "data" | "history" | "save" | "server" | "about";

const TABS: Tab[] = ["general", "online", "overlay", "model", "modules", "hotkeys", "translate", "mic", "input", "recognition", "data", "history", "server", "save", "about"];

const HOTWORDS_FILE = "hotwords.txt";
const EXCLUSIONS_FILE = "exclusions.txt";

const HOTWORDS_HEADER = "# Горячие слова — каждое слово или фраза на отдельной строке.\n# Комментарии начинаются с # и игнорируются.\n# Пример:\n# Олег\n# SwiftUI\n# дизельный генератор\n\n";
const EXCLUSIONS_HEADER = "# Фразы-исключения — каждая фраза на отдельной строке.\n# Удаляется из текста перед вставкой, где бы ни встретилась.\n# Комментарии начинаются с # и игнорируются.\n# Пример:\n# Продолжение следует\n\n";

function parseTextFile(raw: string): string[] {
  return raw
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l.length > 0 && !l.startsWith("#"));
}

export function SettingsView({ ui, setUi, t }: Props) {
  const [tab, setTab] = useState<Tab>("general");
  const [draft, setDraft] = useState<Settings>(ui.settings);
  const [models, setModels] = useState<string[]>([]);
  const [allModelsList, setAllModels] = useState<string[]>([]);
  const [mics, setMics] = useState<string[]>([]);
  const [dirs, setDirs] = useState<{ default: string; program: string }>({
    default: "",
    program: "",
  });
  const [hotkeyConflict, setHotkeyConflict] = useState(false);
  const [capturingKey, setCapturingKey] = useState<string | null>(null);
  const [hotkeyDuplicate, setHotkeyDuplicate] = useState<string | null>(null);
  const micTestBar = useRef<HTMLDivElement>(null);

  const [hotwordsText, setHotwordsText] = useState("");
  const [exclusionsText, setExclusionsText] = useState("");
  const [hotwordsLoaded, setHotwordsLoaded] = useState(false);
  const [exclusionsLoaded, setExclusionsLoaded] = useState(false);
  const [groqStatus, setGroqStatus] = useState<{ ok: boolean; code: number; message: string } | null>(null);
  const [groqChecking, setGroqChecking] = useState(false);
  const [showGroqKey, setShowGroqKey] = useState(false);
  const [clearHistoryConfirm, setClearHistoryConfirm] = useState(false);
  const [promptsResetDone, setPromptsResetDone] = useState(false);
  const [modules, setModules] = useState<ModuleStatus[]>([]);
  const [busyModule, setBusyModule] = useState<string | null>(null);
  const [moduleProgress, setModuleProgress] = useState<{
    id: string; phase: string; label: string; percent: number; error?: string;
  } | null>(null);
  const [moduleMessage, setModuleMessage] = useState("");
  const [removeModuleConfirm, setRemoveModuleConfirm] = useState<string | null>(null);
  const [sysInfo, setSysInfo] = useState<{ gpu_name: string; gpu_vendor: string; vram_mb: number; ram_mb: number } | null>(null);

  const draftRef = useRef(draft);
  draftRef.current = draft;
  const saveTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const persist = useRef(() => {
    const d = draftRef.current;
    setSettings(d)
      .then(() => setUi((u) => ({ ...u, settings: d })))
      .catch(() => {});
  }).current;
  const scheduleSave = useRef((delay: number) => {
    if (saveTimer.current) clearTimeout(saveTimer.current);
    saveTimer.current = setTimeout(() => persist(), delay);
  }).current;
  useEffect(() => () => {
    if (saveTimer.current) clearTimeout(saveTimer.current);
  }, []);

  useEffect(() => {
    listModels().then(setModels);
    allModels().then(setAllModels);
    modelDirs().then(setDirs).catch(() => {});
    refreshMics();
    getSystemInfo().then(setSysInfo).catch(() => {});
  }, []);

  const refreshModules = () => modulesList().then(setModules).catch(() => {});

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    listen<{ id: string; phase: string; label: string; percent: number; error?: string }>(
      "modules-progress",
      (event) => {
        setModuleProgress(event.payload);
        if (event.payload.phase === "done" || event.payload.phase === "error") {
          setBusyModule(null);
          refreshModules();
        }
      },
    )
      .then((fn) => { unlisten = fn; })
      .catch(() => {});
    return () => unlisten?.();
  }, []);

  useEffect(() => {
    if (tab === "modules") refreshModules();
  }, [tab]);

  useEffect(() => {
    setDraft(ui.settings);
  }, [ui.settings]);

  useEffect(() => {
    setHotkeyConflict(ui.recording);
  }, [ui.recording]);

  useEffect(() => {
    if (tab === "input" && !hotwordsLoaded) {
      readTextFile(HOTWORDS_FILE)
        .then((raw) => {
          const lines = parseTextFile(raw || "");
          setHotwordsText(lines.join("\n"));
          setHotwordsLoaded(true);
        })
        .catch(() => setHotwordsLoaded(true));
    }
    if (tab === "input" && !exclusionsLoaded) {
      readTextFile(EXCLUSIONS_FILE)
        .then((raw) => {
          const lines = parseTextFile(raw || "");
          setExclusionsText(lines.length > 0 ? lines.join("\n") : "Продолжение следует");
          setExclusionsLoaded(true);
        })
        .catch(() => setExclusionsLoaded(true));
    }
  }, [tab, hotwordsLoaded, exclusionsLoaded]);

  useEffect(() => {
    if (!micTestBar.current) return;
    const v = Math.min(1, Math.max(0, ui.micLevel));
    micTestBar.current.style.width = `${Math.round(v * 100)}%`;
  }, [ui.micLevel]);

  useEffect(() => {
    if (tab === "mic") {
      startMicMonitor().catch(() => {});
    }
    return () => {
      stopMicMonitor();
    };
  }, [tab]);

  const refreshMics = () => listMicrophones().then(setMics);

  const moduleStatusLabel = (s: ModuleStatus["status"]) =>
    s === "installed"
      ? t("modulesInstalled")
      : s === "external"
        ? t("modulesExternal")
        : t("modulesMissing");

  const formatModuleSize = (bytes: number) =>
    bytes >= 1024 * 1024 ? `${(bytes / 1024 / 1024).toFixed(0)} МБ` : `${Math.ceil(bytes / 1024)} КБ`;

  const downloadModule = async (m: ModuleStatus) => {
    setBusyModule(m.id);
    setModuleMessage("");
    try {
      await modulesDownload(m.id);
      setModuleMessage(`${m.title}: ${t("modulesInstalled")}`);
    } catch (e) {
      setModuleMessage(`${t("modulesError")}: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusyModule(null);
      refreshModules();
    }
  };

  const verifyModule = async (m: ModuleStatus) => {
    setModuleMessage("");
    try {
      const r = await modulesVerify(m.id);
      setModuleMessage(
        `${m.title}: ${r.ok ? t("modulesVerified") : t("modulesVerifyFailed")}` +
          (r.ok ? "" : ` (${r.actual || "—"} / ${r.expected || "—"})`),
      );
    } catch (e) {
      setModuleMessage(`${m.title}: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => {
    setDraft((d) => ({ ...d, [key]: value }));
    scheduleSave(400);
  };

  // Toggle a model in the "enabled models" list. Empty list means "all" — we
  // preserve that invariant: after toggling, if the result equals the full
  // registry we store [] (everything), otherwise the explicit subset.
  const toggleModel = (m: string) => {
    const base = draft.enabled_models.length === 0 ? [...allModelsList] : draft.enabled_models;
    const raw = base.includes(m) ? base.filter((x) => x !== m) : [...base, m];
    const full = allModelsList.length > 0 && raw.length === allModelsList.length;
    set("enabled_models", full ? [] : raw.sort());
  };

  const HOTKEY_KEYS: (keyof Settings)[] = ["hold_key", "toggle_key", "translate_hold_key", "translate_toggle_key"];
  const HOTKEY_LABELS: Record<string, string> = {
    hold_key: t("holdKey"),
    toggle_key: t("toggleKey"),
    translate_hold_key: t("translateHoldKey"),
    translate_toggle_key: t("translateToggleKey"),
  };

  const setHotkey = (key: keyof Settings, value: string) => {
    const cleaned = value.trim();
    setHotkeyDuplicate(null);
    if (cleaned) {
      const dup = HOTKEY_KEYS.find((k) => k !== key && String(draft[k]) === cleaned);
      if (dup) {
        setHotkeyDuplicate(HOTKEY_LABELS[dup] || String(dup));
        return; // reject duplicate assignment
      }
    }
    set(key, cleaned);
  };

  const startHotkeyCapture = (key: string) => setCapturingKey(key);
  const endHotkeyCapture = () => setCapturingKey(null);

  const saveHotwords = (text: string) => {
    setHotwordsText(text);
    const lines = parseTextFile(text);
    set("hotwords", lines);
    writeTextFile(HOTWORDS_FILE, HOTWORDS_HEADER + lines.join("\n") + "\n").catch(() => {});
  };

  const saveExclusions = (text: string) => {
    setExclusionsText(text);
    const lines = parseTextFile(text);
    set("exclusions", lines);
    writeTextFile(EXCLUSIONS_FILE, EXCLUSIONS_HEADER + lines.join("\n") + "\n").catch(() => {});
  };

  const checkGroq = async () => {
    setGroqChecking(true);
    try {
      setGroqStatus(await testGroqService());
    } catch (e) {
      setGroqStatus({ ok: false, code: 0, message: String(e) });
    } finally {
      setGroqChecking(false);
    }
  };

  const tabTitle = (tab: Tab): string =>
    ({
      general: t("tabGeneral"),
      online: t("tabOnline"),
      overlay: t("tabOverlay"),
      recognition: t("tabRecognition"),
      model: t("tabModel"),
      modules: t("tabModules"),
      hotkeys: t("tabHotkeys"),
      translate: t("tabTranslate"),
      mic: t("tabMic"),
      input: t("tabInput"),
      data: t("tabData"),
      history: t("tabHistorySettings"),
      server: t("tabServer"),
      save: t("tabSave"),
      about: t("tabAbout"),
    })[tab];

  const persistGroups: { title: string; items: { key: string; label: string }[] }[] = [
    {
      title: t("saveGroupGeneral"),
      items: [
        { key: "theme", label: t("saveTheme") },
        { key: "ui_language", label: t("saveUiLang") },
        { key: "show_overlay", label: t("saveOverlay") },
        { key: "overlay_position", label: t("saveOverlayPos") },
        { key: "overlay_bg", label: t("saveOverlayBg") },
        { key: "groq_api_key", label: t("saveGroqKey") },
      ],
    },
    {
      title: t("saveGroupDictation"),
      items: [
        { key: "model", label: t("saveModel") },
        { key: "language", label: t("saveLanguage") },
        { key: "device", label: t("saveDevice") },
        { key: "compute_type", label: t("saveComputeType") },
        { key: "temperature", label: t("saveTemperature") },
        { key: "condition_on_previous_text", label: t("saveConditionPrev") },
        { key: "suppress_silence_hallucinations", label: t("saveSuppressHall") },
        { key: "repetition_penalty", label: t("saveRepetition") },
        { key: "no_speech_threshold", label: t("saveNoSpeech") },
        { key: "log_prob_threshold", label: t("saveLogProb") },
        { key: "compression_ratio_threshold", label: t("saveCompression") },
        { key: "vad_enabled", label: t("saveVadEnabled") },
        { key: "vad_min_silence_ms", label: t("saveVadMinSilence") },
        { key: "hotword_limit", label: t("saveHotwordLimit") },
        { key: "hotword_weight", label: t("saveHotwordWeight") },
        { key: "initial_prompt", label: t("saveInitialPrompt") },
        { key: "translate_to", label: t("saveTranslateTo") },
      ],
    },
    {
      title: t("saveGroupFiles"),
      items: [
        { key: "transcribe_model", label: t("saveTrModel") },
        { key: "transcribe_language", label: t("saveTrLanguage") },
        { key: "transcribe_format", label: t("saveTrFormat") },
        { key: "transcribe_translate", label: t("saveTrTranslate") },
        { key: "transcribe_keep_original", label: t("saveTrKeepOriginal") },
        { key: "transcribe_keep_temp_wav", label: t("saveTrKeepTempWav") },
        { key: "transcribe_merge", label: t("saveTrMerge") },
        { key: "transcribe_merge_filenames", label: t("saveTrMergeFilenames") },
        { key: "transcribe_merge_keep_separate", label: t("saveTrMergeKeepSeparate") },
      ],
    },
    {
      title: t("saveGroupGroq"),
      items: [
        { key: "groq_prompt_mode", label: t("saveGroqPrompt") },
        { key: "groq_use_hotwords", label: t("saveGroqUseHotwords") },
        { key: "groq_temperature", label: t("saveGroqTemperature") },
        { key: "groq_language", label: t("saveGroqLanguage") },
      ],
    },
  ];

  return (
    <div className="settings">
      <div className="settings-layout">
        <div className="settings-sidebar">
          {TABS.map((tb) => (
            <button key={tb} className={tab === tb ? "active" : ""} onClick={() => setTab(tb)}>
              {tabTitle(tb)}
            </button>
          ))}
        </div>

        <div className="settings-content">
          {hotkeyConflict && (
            <div className="field">
              <div className="desc" style={{ color: "var(--danger)" }}>
                {t("hotkeyRecording")}
              </div>
            </div>
          )}

          {tab === "general" && (
            <>
              <div className="field">
                <label>{t("languageSetting")}</label>
                <select value={draft.ui_language} onChange={(e) => set("ui_language", e.target.value)}>
                  <option value="system">{t("langSystem")}</option>
                  <option value="ru">{t("langRu")}</option>
                  <option value="en">{t("langEn")}</option>
                </select>
              </div>
              <div className="field">
                <label>{t("recognitionLang")}</label>
                <select value={draft.language} onChange={(e) => set("language", e.target.value)}>
                  <option value="auto">{t("langAuto")}</option>
                  {ASR_LANGS.map(([code, name]) => (
                    <option key={code} value={code}>{name}</option>
                  ))}
                </select>
                <div className="desc">{t("recognitionLangDesc")}</div>
              </div>
              <div className="field">
                <label>{t("theme")}</label>
                <select value={draft.theme} onChange={(e) => set("theme", e.target.value)}>
                  <option value="system">{t("themeSystem")}</option>
                  <option value="dark">{t("themeDark")}</option>
                  <option value="light">{t("themeLight")}</option>
                </select>
              </div>
              <div className="check-row">
                <input type="checkbox" checked={draft.auto_start} onChange={(e) => set("auto_start", e.target.checked)} />
                <span className="check-label">{t("autoStart")}</span>
              </div>
              <div className={"check-row" + (!draft.auto_start ? " disabled" : "")}>
                <input
                  type="checkbox"
                  disabled={!draft.auto_start}
                  checked={draft.auto_start_tray}
                  onChange={(e) => set("auto_start_tray", e.target.checked)}
                />
                <span className="check-label">{t("autoStartTray")}</span>
              </div>
              <div className={"desc" + (!draft.auto_start ? " disabled" : "")} style={{ marginTop: 2 }}>
                {t("autoStartTrayDesc")}
              </div>
              <div className="field" style={{ marginTop: 16 }}>
                <button
                  className="btn"
                  onClick={() => {
                    if (saveTimer.current) clearTimeout(saveTimer.current);
                    const cleared: Settings = { ...draftRef.current, prompt_flags: {} };
                    setDraft(cleared);
                    setUi((u) => ({ ...u, settings: cleared }));
                    setSettings(cleared)
                      .then(() => setPromptsResetDone(true))
                      .catch(() => {});
                  }}
                >
                  {t("resetPrompts")}
                </button>
                <div className="desc">
                  {promptsResetDone ? t("resetPromptsDone") : t("resetPromptsDesc")}
                </div>
              </div>
            </>
          )}

          {tab === "online" && (
            <>
              <div className="field">
                <label>{t("onlineServiceName")}</label>
                <div className="desc">{t("onlineServiceGroq")}</div>
              </div>

              <div className="field">
                <label>{t("onlineStatusTitle")}</label>
                <div className="desc">{t("onlineStatusUnknown")}</div>
                <div className="field-row">
                  <button className="btn" onClick={checkGroq} disabled={groqChecking}>
                    {groqChecking ? t("onlineChecking") : t("onlineCheck")}
                  </button>
                </div>
                {groqStatus && (
                  <div
                    className="desc"
                    style={{ marginTop: 6, color: groqStatus.ok ? "var(--success, #2e7d32)" : "var(--danger)" }}
                  >
                    {groqStatus.message}
                  </div>
                )}
                {!groqStatus && groqChecking && (
                  <div className="desc" style={{ marginTop: 6 }}>{t("onlineChecking")}</div>
                )}
              </div>

              <div className="field">
                <label>{t("onlineApiKey")}</label>
                <div className="field-row">
                  <input
                    type={showGroqKey ? "text" : "password"}
                    value={draft.groq_api_key}
                    onChange={(e) => set("groq_api_key", e.target.value)}
                    placeholder={t("onlineApiKeyPlaceholder")}
                    spellCheck={false}
                    autoComplete="off"
                    style={{ flex: 1 }}
                  />
                  <button
                    className="btn"
                    onClick={() => setShowGroqKey((v) => !v)}
                    title={showGroqKey ? t("onlineHideKey") : t("onlineShowKey")}
                  >
                    {showGroqKey ? t("onlineHideKey") : t("onlineShowKey")}
                  </button>
                </div>
              </div>

              <div className="field">
                <label>{t("onlineGetKey")}</label>
                <div className="field-row">
                  <button className="btn" onClick={() => openLink(`https://${t("onlineGetKeyLink")}`)}>
                    {t("onlineGetKeyLink")}
                  </button>
                </div>
                <div className="info-panel" style={{ marginTop: 8 }}>
                  <div className="info-panel-title">{t("onlineGetKey")}</div>
                  <div className="info-panel-text">
                    <div>{t("onlineHowTo1")}</div>
                    <div>{t("onlineHowTo2")}</div>
                    <div>{t("onlineHowTo3")}</div>
                    <div>{t("onlineHowTo4")}</div>
                  </div>
                </div>
              </div>

              <div className="field">
                <div className="desc" style={{ lineHeight: 1.45 }}>{t("onlineFallback")}</div>
                <div className="desc" style={{ marginTop: 4 }}>
                  {t("onlineFallbackModel", { model: modelPretty(draft.default_model) })}
                </div>
              </div>

              <div className="settings-group-title">{t("groqDecodeTitle")}</div>
              <div className="field">
                <label>{t("groqPromptMode")}</label>
                <select value={draft.groq_prompt_mode} onChange={(e) => set("groq_prompt_mode", e.target.value)}>
                  <option value="off">{t("groqPromptOff")}</option>
                  <option value="default">{t("groqPromptDefault")}</option>
                </select>
                <div className="desc">{t("groqPromptModeDesc")}</div>
              </div>
              <div className="field">
                <div className="check-row" style={{ marginBottom: 4 }}>
                  <input
                    type="checkbox"
                    checked={draft.groq_use_hotwords}
                    onChange={(e) => set("groq_use_hotwords", e.target.checked)}
                  />
                  <span className="check-label">{t("groqUseHotwords")}</span>
                </div>
                <div className="desc">{t("groqUseHotwordsDesc")}</div>
              </div>
              <div className="field">
                <label>{t("groqTemperature")}</label>
                <input
                  type="number"
                  min={0}
                  max={1}
                  step={0.05}
                  value={draft.groq_temperature}
                  onChange={(e) => set("groq_temperature", Math.max(0, Math.min(1, parseFloat(e.target.value) || 0)))}
                />
                <div className="desc">{t("groqTemperatureDesc")}</div>
              </div>
              <div className="field">
                <label>{t("groqLanguage")}</label>
                <select value={draft.groq_language} onChange={(e) => set("groq_language", e.target.value)}>
                  <option value="auto">{t("langAuto")}</option>
                  {ASR_LANGS.map(([code, name]) => (
                    <option key={code} value={code}>{name}</option>
                  ))}
                </select>
                <div className="desc">{t("groqLanguageDesc")}</div>
              </div>

              </>
          )}

          {tab === "overlay" && (
            <>
              <div className="check-row">
                <input
                  type="checkbox"
                  checked={draft.show_overlay}
                  onChange={(e) => set("show_overlay", e.target.checked)}
                />
                <span className="check-label">{t("showOverlay")}</span>
              </div>
              <div className="field">
                <label>{t("overlayPosition")}</label>
                <div className="radio-row">
                  <input
                    type="radio"
                    name="overlay-position"
                    value="follow_cursor"
                    checked={draft.overlay_position === "follow_cursor"}
                    onChange={() => set("overlay_position", "follow_cursor")}
                  />
                  <span className="radio-label">{t("overlayPosFollow")}</span>
                </div>
                <div className="radio-row">
                  <input
                    type="radio"
                    name="overlay-position"
                    value="fixed_on_start"
                    checked={draft.overlay_position === "fixed_on_start"}
                    onChange={() => set("overlay_position", "fixed_on_start")}
                  />
                  <span className="radio-label">{t("overlayPosFixed")}</span>
                </div>
                <div className="desc">{t("overlayPosDesc")}</div>
              </div>
              <div className="field">
                <label>{t("overlayBgColor")}</label>
                <div className="field-row">
                  <input
                    type="color"
                    value={draft.overlay_bg_color || "#18191C"}
                    onChange={(e) => set("overlay_bg_color", e.target.value)}
                    style={{ width: 48, height: 30, padding: 0, border: "1px solid var(--card-border)", borderRadius: 6, background: "transparent", cursor: "pointer" }}
                  />
                  <input
                    type="text"
                    value={draft.overlay_bg_color || "#18191C"}
                    onChange={(e) => set("overlay_bg_color", e.target.value)}
                    style={{ maxWidth: 120 }}
                  />
                </div>
                <div className="desc">{t("overlayBgColorDesc")}</div>
              </div>
              <div className="field">
                <label>{t("overlayBgOpacity")}</label>
                <input
                  type="number"
                  min={0}
                  max={100}
                  step={1}
                  value={draft.overlay_bg_opacity}
                  onChange={(e) => set("overlay_bg_opacity", Math.max(0, Math.min(100, parseInt(e.target.value) || 0)))}
                  style={{ maxWidth: 120 }}
                />
                <div className="desc">{t("overlayBgOpacityDesc")}</div>
              </div>
              <div className="field">
                <label>{t("realtimeModel")}</label>
                <select
                  className="settings-select"
                  value={draft.realtime_model}
                  onChange={(e) => set("realtime_model", e.target.value)}
                >
                  {(allModelsList.length ? allModelsList : [draft.realtime_model])
                    .filter((m) => !m.startsWith("groq"))
                    .map((m) => (
                      <option key={m} value={m}>{modelPretty(m)}</option>
                    ))}
                </select>
                <div className="desc">{t("realtimeModelDesc")}</div>
              </div>
            </>
          )}

          {tab === "recognition" && (
            <>
              <div className="field">
                <div className="check-row" style={{ marginBottom: 4 }}>
                  <input
                    type="checkbox"
                    checked={draft.condition_on_previous_text}
                    onChange={(e) => set("condition_on_previous_text", e.target.checked)}
                  />
                  <span className="check-label">{t("conditionOnPrev")}</span>
                </div>
                <div className="desc">{t("conditionOnPrevDesc")}</div>
              </div>
              <div className="field">
                <div className="check-row" style={{ marginBottom: 4 }}>
                  <input
                    type="checkbox"
                    checked={draft.suppress_silence_hallucinations}
                    onChange={(e) => set("suppress_silence_hallucinations", e.target.checked)}
                  />
                  <span className="check-label">{t("suppressHall")}</span>
                </div>
                <div className="desc">{t("suppressHallDesc")}</div>
              </div>
              <div className="field">
                <label>{t("repetitionPenalty")}</label>
                <input
                  type="number"
                  min={1}
                  max={2}
                  step={0.1}
                  value={draft.repetition_penalty}
                  onChange={(e) => set("repetition_penalty", parseFloat(e.target.value) || 1.0)}
                />
                <div className="desc">{t("repetitionPenaltyDesc")}</div>
              </div>
              <div className="field">
                <label>{t("temperature")}</label>
                <input
                  type="text"
                  value={draft.temperature}
                  onChange={(e) => set("temperature", e.target.value)}
                  placeholder="0.0, 0.2, 0.4, 0.6, 0.8, 1.0"
                />
                <div className="desc">{t("temperatureDesc")}</div>
              </div>
              <div className="field">
                <label>{t("noSpeechThreshold")}</label>
                <input
                  type="number"
                  min={0}
                  max={1}
                  step={0.05}
                  value={draft.no_speech_threshold}
                  onChange={(e) => set("no_speech_threshold", parseFloat(e.target.value) || 0.0)}
                />
                <div className="desc">{t("noSpeechThresholdDesc")}</div>
              </div>
              <div className="field">
                <label>{t("logProbThreshold")}</label>
                <input
                  type="number"
                  min={-5}
                  max={0}
                  step={0.1}
                  value={draft.log_prob_threshold}
                  onChange={(e) => set("log_prob_threshold", parseFloat(e.target.value) || -5.0)}
                />
                <div className="desc">{t("logProbThresholdDesc")}</div>
              </div>
              <div className="field">
                <label>{t("compressionRatioThreshold")}</label>
                <input
                  type="number"
                  min={1}
                  max={5}
                  step={0.1}
                  value={draft.compression_ratio_threshold}
                  onChange={(e) => set("compression_ratio_threshold", parseFloat(e.target.value) || 1.0)}
                />
                <div className="desc">{t("compressionRatioThresholdDesc")}</div>
              </div>
              <div className="field">
                <div className="check-row" style={{ marginBottom: 4 }}>
                  <input
                    type="checkbox"
                    checked={draft.vad_enabled}
                    onChange={(e) => set("vad_enabled", e.target.checked)}
                  />
                  <span className="check-label">{t("vadEnabled")}</span>
                </div>
                <div className="desc">{t("vadEnabledDesc")}</div>
              </div>
              <div className="field">
                <label>{t("vadMinSilence")}</label>
                <input
                  type="number"
                  min={100}
                  max={5000}
                  step={100}
                  value={draft.vad_min_silence_ms}
                  onChange={(e) => set("vad_min_silence_ms", Math.max(100, parseInt(e.target.value) || 500))}
                />
                <div className="desc">{t("vadMinSilenceDesc")}</div>
              </div>
              <div className="field">
                <label>{t("hotwordLimit")}</label>
                <input
                  type="number"
                  min={1}
                  max={1000}
                  step={1}
                  value={draft.hotword_limit}
                  onChange={(e) => set("hotword_limit", Math.max(1, parseInt(e.target.value) || 100))}
                />
                <div className="desc">{t("hotwordLimitDesc")}</div>
              </div>
              <div className="field">
                <label>{t("hotwordWeight")}</label>
                <input
                  type="number"
                  min={1}
                  max={10}
                  step={1}
                  value={draft.hotword_weight}
                  onChange={(e) => set("hotword_weight", Math.max(1, parseInt(e.target.value) || 1))}
                />
                <div className="desc">{t("hotwordWeightDesc")}</div>
              </div>
            </>
          )}

          {tab === "model" && (
            <>
              {sysInfo && (
                <div className="field">
                  <label>{t("saveDevice")}</label>
                  <div className="desc">
                    {sysInfo.gpu_name}{sysInfo.vram_mb > 0 ? ` (${Math.round(sysInfo.vram_mb / 1024)} ГБ VRAM)` : ""} · RAM {Math.round(sysInfo.ram_mb / 1024)} ГБ
                  </div>
                </div>
              )}
              <div className="field">
                <label>{t("modelDefault")}</label>
                <select value={draft.model} onChange={(e) => set("model", e.target.value)}>
                  {(models.length ? models : [draft.model]).map((m) => (
                    <option key={m} value={m}>
                      {modelPretty(m)}
                    </option>
                  ))}
                </select>
                <div className="desc">{t("modelDesc")}</div>
              </div>

              <div className="field">
                <label>{t("enabledModels")}</label>
                <div className="desc">{t("enabledModelsDesc")}</div>
                <div className="model-toggle-list">
                  {(allModelsList.length ? allModelsList : [draft.model]).map((m) => {
                    const enabled =
                      draft.enabled_models.length === 0 || draft.enabled_models.includes(m);
                    return (
                      <div key={m} className="check-row">
                        <input type="checkbox" checked={enabled} onChange={() => toggleModel(m)} />
                        <span className="check-label">{modelPretty(m)}</span>
                      </div>
                    );
                  })}
                </div>
              </div>
              <div className="field">
                <label>{t("storageDir")}</label>
                {(["default", "program", "custom"] as const).map((mode) => (
                  <div key={mode} className="radio-row">
                    <input
                      type="radio"
                      name="model-storage"
                      value={mode}
                      checked={draft.model_storage === mode}
                      onChange={() => set("model_storage", mode)}
                    />
                    <span className="radio-label">
                      {mode === "default"
                        ? t("storageDefault")
                        : mode === "program"
                          ? t("storageProgram")
                          : t("storageCustom")}
                    </span>
                  </div>
                ))}
                {draft.model_storage !== "custom" && (
                  <div className="storage-hint">
                    {draft.model_storage === "default" ? dirs.default : dirs.program}
                  </div>
                )}
                {draft.model_storage === "custom" && (
                  <div className="field-row">
                    <input
                      type="text"
                      value={draft.model_storage_dir}
                      onChange={(e) => set("model_storage_dir", e.target.value)}
                      placeholder={dirs.default}
                    />
                    <button
                      className="btn"
                      onClick={async () => {
                        const p = await pickModelFolder();
                        if (p) set("model_storage_dir", p);
                      }}
                    >
                      {t("browse")}
                    </button>
                  </div>
                )}
              </div>
              <div className="field">
                <label>{t("device")}</label>
                <select value={draft.device} onChange={(e) => set("device", e.target.value)}>
                  <option value="auto">{t("deviceAuto")}</option>
                  <option value="cuda">{t("deviceCuda")}</option>
                  <option value="cpu">{t("deviceCpu")}</option>
                </select>
              </div>
              <div className="field">
                <label>{t("components")}</label>
                <div className="component-row">
                  <span className="component-name">{t("componentGpu")}</span>
                  <span className="component-value">{ui.gpu || "—"}</span>
                </div>
                <div className="component-row">
                  <span className="component-name">{t("componentCuda")}</span>
                  <span className="component-value">
                    {ui.cudaReady
                      ? t("cudaReady")
                      : ui.provision.active
                        ? t("cudaDownloading", { p: Math.round(ui.provision.percent) })
                        : t("cudaMissing")}
                  </span>
                </div>
                {ui.provision.active && (
                  <div className="component-progress">
                    <div
                      className="component-progress-fill"
                      style={{ width: `${Math.min(100, Math.max(0, ui.provision.percent))}%` }}
                    />
                  </div>
                )}
                {ui.provision.active && ui.provision.label && (
                  <div className="storage-hint">{ui.provision.label}</div>
                )}
                {!ui.cudaReady && !ui.provision.active && ui.gpuVendor === "NVIDIA" && (
                  <button
                    className="btn"
                    onClick={() => {
                      ensureCuda()
                        .then(() => setUi((u) => ({ ...u, cudaReady: true })))
                        .catch((e) =>
                          setUi((u) => ({
                            ...u,
                            provision: { ...u.provision, error: String(e) },
                          })),
                        );
                    }}
                  >
                    {t("cudaDownload")}
                  </button>
                )}
                {ui.provision.error && (
                  <div className="desc" style={{ color: "var(--danger)" }}>
                    {ui.provision.error}
                  </div>
                )}
              </div>
            </>
          )}

          {tab === "hotkeys" && (
            <>
              <div className="field">
                <label>{t("holdKey")}</label>
                <div className="hotkey-row">
                  <HotkeyCapture
                    value={draft.hold_key}
                    onChange={(v) => setHotkey("hold_key", v)}
                    capturing={capturingKey === "hold_key"}
                    onCaptureStart={() => startHotkeyCapture("hold_key")}
                    onCaptureEnd={endHotkeyCapture}
                  />
                  {draft.hold_key && (
                    <button className="btn-icon danger" onClick={() => { setHotkey("hold_key", ""); }} title="Сбросить">✕</button>
                  )}
                </div>
              </div>
              <div className="field">
                <label>{t("toggleKey")}</label>
                <div className="hotkey-row">
                  <HotkeyCapture
                    value={draft.toggle_key}
                    onChange={(v) => setHotkey("toggle_key", v)}
                    capturing={capturingKey === "toggle_key"}
                    onCaptureStart={() => startHotkeyCapture("toggle_key")}
                    onCaptureEnd={endHotkeyCapture}
                  />
                  {draft.toggle_key && (
                    <button className="btn-icon danger" onClick={() => { setHotkey("toggle_key", ""); }} title="Сбросить">✕</button>
                  )}
                </div>
              </div>
              <div className="field">
                <label>{t("translateHoldKey")}</label>
                <div className="hotkey-row">
                  <HotkeyCapture
                    value={draft.translate_hold_key}
                    onChange={(v) => setHotkey("translate_hold_key", v)}
                    capturing={capturingKey === "translate_hold_key"}
                    onCaptureStart={() => startHotkeyCapture("translate_hold_key")}
                    onCaptureEnd={endHotkeyCapture}
                  />
                  {draft.translate_hold_key && (
                    <button className="btn-icon danger" onClick={() => { setHotkey("translate_hold_key", ""); }} title="Сбросить">✕</button>
                  )}
                </div>
              </div>
              <div className="field">
                <label>{t("translateToggleKey")}</label>
                <div className="hotkey-row">
                  <HotkeyCapture
                    value={draft.translate_toggle_key}
                    onChange={(v) => setHotkey("translate_toggle_key", v)}
                    capturing={capturingKey === "translate_toggle_key"}
                    onCaptureStart={() => startHotkeyCapture("translate_toggle_key")}
                    onCaptureEnd={endHotkeyCapture}
                  />
                  {draft.translate_toggle_key && (
                    <button className="btn-icon danger" onClick={() => { setHotkey("translate_toggle_key", ""); }} title="Сбросить">✕</button>
                  )}
                </div>
              </div>
              {hotkeyDuplicate && (
                <div className="desc" style={{ color: "var(--danger)" }}>
                  {t("hotkeyDuplicate", { action: hotkeyDuplicate })}
                </div>
              )}
              <div className="desc" style={{ marginTop: 4 }}>{t("hotkeyDesc")}</div>
            </>
          )}

          {tab === "translate" && (
            <>
              <div className="field">
                <label>{t("translateTo")}</label>
                <select
                  value={draft.translate_to}
                  onChange={(e) => set("translate_to", e.target.value)}
                  style={{ maxWidth: 220 }}
                >
                  {TRANSLATE_LANGS.map(([code, name]) => (
                    <option key={code} value={code}>{name}</option>
                  ))}
                </select>
                <div className="desc">{t("translateToDesc")}</div>
              </div>
              <div className="info-panel">
                <div className="info-panel-title">{t("translateInfoTitle")}</div>
                <div className="info-panel-text">{t("translateInfoText")}</div>
              </div>
            </>
          )}

          {tab === "mic" && (
            <>
              <div className="field">
                <label>{t("mic")}</label>
                <div className="field-row">
                  <select value={draft.microphone} onChange={(e) => set("microphone", e.target.value)}>
                    <option value="">{t("default")}</option>
                    {mics.map((m) => (
                      <option key={m} value={m}>
                        {m}
                      </option>
                    ))}
                  </select>
                  <button className="btn" onClick={refreshMics}>
                    {t("refresh")}
                  </button>
                </div>
                <div className="desc">{t("micDesc")}</div>
              </div>
              <div className="field">
                <label>{t("test")}</label>
                <div className="mic-test-bar">
                  <div ref={micTestBar} className="fill" />
                </div>
                <div className="mic-test-note">{t("micNote")}</div>
                {ui.micError && (
                  <div className="desc" style={{ color: "var(--danger)" }}>
                    {ui.micError}
                  </div>
                )}
              </div>
            </>
          )}

          {tab === "input" && (
            <>
              <div className="field">
                <label>{t("inputMethod")}</label>
                <select value={draft.input_method} onChange={(e) => set("input_method", e.target.value)}>
                  <option value="clipboard">{t("imClipboard")}</option>
                  <option value="direct">{t("imDirect")}</option>
                </select>
                <div className="desc">{t("inputMethodDesc")}</div>
              </div>
              <div className="field">
                <div className="label-row">
                  <label>{t("hotwords")}</label>
                  <button className="btn small" onClick={() => openTextFile(HOTWORDS_FILE)}>
                    {t("openFile")}
                  </button>
                </div>
                <textarea
                  rows={6}
                  value={hotwordsText}
                  onChange={(e) => saveHotwords(e.target.value)}
                  spellCheck={false}
                />
                <div className="desc">{t("hotwordsDesc")}</div>
              </div>
              <div className="field">
                <div className="label-row">
                  <label>{t("exclusionsLabel")}</label>
                  <button className="btn small" onClick={() => openTextFile(EXCLUSIONS_FILE)}>
                    {t("openFile")}
                  </button>
                </div>
                <textarea
                  rows={6}
                  value={exclusionsText}
                  onChange={(e) => saveExclusions(e.target.value)}
                  spellCheck={false}
                />
                <div className="desc">{t("exclusionsDesc")}</div>
              </div>
              <div className="field">
                <label>{t("initialPrompt")}</label>
                <textarea value={draft.initial_prompt} onChange={(e) => set("initial_prompt", e.target.value)} />
                <div className="desc">{t("initialPromptDesc")}</div>
              </div>
            </>
          )}

          {tab === "data" && (
            <>
              <div className="field-row">
                <button className="btn" onClick={exportConfig}>
                  {t("exportConfig")}
                </button>
                <button className="btn" onClick={importConfig}>
                  {t("importConfig")}
                </button>
                <button className="btn danger" onClick={() => setClearHistoryConfirm(true)}>
                  {t("clearHistory")}
                </button>
              </div>
              <div className="field" style={{ marginTop: 12 }}>
                <label>{t("urlLimitLabel")}</label>
                <div className="field-row">
                  <input
                    type="number"
                    min={0}
                    step={0.5}
                    value={draft.url_download_limit_gb}
                    onChange={(e) =>
                      set("url_download_limit_gb", Math.max(0, parseFloat(e.target.value) || 0))
                    }
                    style={{ maxWidth: 120 }}
                  />
                  <span className="check-label" style={{ alignSelf: "center" }}>
                    {draft.url_download_limit_gb === 0
                      ? t("urlLimitUnlimited")
                      : t("urlLimitDesc")}
                  </span>
                </div>
              </div>
              <div className="check-row">
                <input
                  type="checkbox"
                  checked={draft.export_include_groq_key}
                  onChange={(e) => set("export_include_groq_key", e.target.checked)}
                />
                <span className="check-label">{t("onlineExportKey")}</span>
              </div>
              <div className="desc" style={{ marginTop: 2 }}>{t("onlineExportKeyDesc")}</div>
              <div className="field">
                <label>{t("githubLinkSetting")}</label>
                <input type="text" value={draft.github_link} onChange={(e) => set("github_link", e.target.value)} />
              </div>
              <div className="field">
                <label>{t("vkLinkSetting")}</label>
                <input type="text" value={draft.vk_link} onChange={(e) => set("vk_link", e.target.value)} />
              </div>
            </>
          )}

          {tab === "modules" && (
            <>
              <div className="field">
                <label>{t("modulesTitle")}</label>
                <div className="desc">{t("modulesDesc")}</div>
              </div>
              <div className="field">
                <button className="btn" onClick={refreshModules}>{t("modulesRefresh")}</button>
              </div>
              {moduleMessage && (
                <div className="desc" style={{ color: "var(--danger)", marginBottom: 12 }}>
                  {moduleMessage}
                </div>
              )}
              {moduleProgress && moduleProgress.phase !== "done" && (
                <div className="desc" style={{ marginBottom: 12 }}>
                  {moduleProgress.label}: {moduleProgress.percent}%
                </div>
              )}
              {Array.from(new Set(modules.map((m) => m.group))).map((group) => (
                <div key={group}>
                  <div className="settings-group-title">{group}</div>
                  {modules
                    .filter((m) => m.group === group)
                    .map((m) => (
                      <div className="field" key={m.id}>
                        <label>{m.title}</label>
                        <div className="desc">{m.purpose}</div>
                        <div className="desc">
                          {t("modulesStatus")}: {moduleStatusLabel(m.status)}
                        </div>
                        {m.path && (
                          <div className="desc">
                            {t("modulesPath")}: <code>{m.path}</code>
                          </div>
                        )}
                        <div className="desc">
                          {m.size > 0 ? `${t("modulesSize")}: ${formatModuleSize(m.size)} · ` : ""}
                          {t("modulesLicense")}: {m.license || "—"}
                        </div>
                        <div className="field-row" style={{ marginTop: 6 }}>
                          {m.url && (
                            <button
                              className="btn"
                              disabled={busyModule === m.id}
                              onClick={() => downloadModule(m)}
                            >
                              {busyModule === m.id ? t("modulesDownloading") : t("modulesDownload")}
                            </button>
                          )}
                          {m.kind !== "info" && (
                            <button className="btn" onClick={() => verifyModule(m)}>
                              {t("modulesVerify")}
                            </button>
                          )}
                          {m.removable && (
                            <button className="btn danger" onClick={() => setRemoveModuleConfirm(m.id)}>
                              {t("modulesRemove")}
                            </button>
                          )}
                          {m.links.map((link) => (
                            <button key={link.url} className="btn" onClick={() => openLink(link.url)}>
                              {link.label}
                            </button>
                          ))}
                        </div>
                      </div>
                    ))}
                </div>
              ))}
              <div className="desc" style={{ marginTop: 12 }}>
                {t("modulesInstalledNote")}
              </div>
            </>
          )}

          {tab === "server" && (
            <>
              <div className="field">
                <label>{t("serverApiTitle")}</label>
                <div className="desc">{t("serverApiDesc")}</div>
                <div className="desc" style={{ marginTop: 6 }}>
                  {t("serverApiChannel")}: <code>\\.\pipe\LOCAL\OpenTranscribe-api</code>
                </div>
              </div>

              <div className="check-row">
                <input
                  type="checkbox"
                  checked={draft.api_enabled}
                  onChange={(e) => set("api_enabled", e.target.checked)}
                />
                <span className="check-label">{t("serverApiEnabled")}</span>
              </div>

              <div className="field" style={{ marginTop: 10 }}>
                <label>{t("serverApiTransports")}</label>
                <div className="desc">{t("serverApiTransportPipe")}: <code>\\.\pipe\LOCAL\OpenTranscribe-api</code></div>
                <div className="desc">{t("serverApiTransportHttp")}</div>
                <div className="desc">{t("serverApiTransportMcp")}</div>
                <div className="desc" style={{ marginTop: 6 }}>{t("serverApiFolders")}</div>
              </div>

              <div className="check-row">
                <input
                  type="checkbox"
                  checked={draft.api_http_enabled}
                  onChange={(e) => set("api_http_enabled", e.target.checked)}
                />
                <span className="check-label">{t("serverApiHttpEnabled")}</span>
              </div>

              <div className="field">
                <label>{t("serverApiHttpPort")}</label>
                <input
                  type="number"
                  min={1024}
                  max={65535}
                  value={draft.api_http_port}
                  onChange={(e) =>
                    set(
                      "api_http_port",
                      Math.max(1024, Math.min(65535, parseInt(e.target.value) || 8765)),
                    )
                  }
                />
                <div className="desc">{t("serverApiHttpDesc")}</div>
              </div>

              <div className="field">
                <label>{t("serverApiHttpToken")}</label>
                <div style={{ display: "flex", gap: 8 }}>
                  <input
                    type="password"
                    autoComplete="off"
                    value={draft.api_http_token}
                    onChange={(e) => set("api_http_token", e.target.value)}
                    placeholder="—"
                  />
                  <button
                    className="btn"
                    onClick={() =>
                      set(
                        "api_http_token",
                        btoa(
                          Array.from(crypto.getRandomValues(new Uint8Array(24)), (b) =>
                            String.fromCharCode(b),
                          ).join(""),
                        )
                          .replace(/\+/g, "-")
                          .replace(/\//g, "_")
                          .replace(/=+$/, ""),
                      )
                    }
                  >
                    {t("serverApiHttpTokenGenerate")}
                  </button>
                  <button
                    className="btn"
                    disabled={!draft.api_http_token}
                    onClick={() => void copyText(draft.api_http_token)}
                  >
                    {t("serverApiHttpTokenCopy")}
                  </button>
                </div>
                <div className="desc">{t("serverApiHttpTokenDesc")}</div>
              </div>

              <div className="field">
                <label>{t("serverApiModel")}</label>
                <select value={draft.api_model} onChange={(e) => set("api_model", e.target.value)}>
                  <option value="">{t("serverApiModelDefault")}</option>
                  {(allModelsList.length ? allModelsList : [draft.transcribe_model]).map((m) => (
                    <option key={m} value={m}>{modelPretty(m)}</option>
                  ))}
                </select>
                <div className="desc">{t("serverApiModelDesc")}</div>
              </div>

              <div className="field">
                <label>{t("serverApiPersonal")}</label>
                <div className="desc">{t("serverApiPersonalDesc")}</div>
                <div className="check-row" style={{ marginTop: 6 }}>
                  <input
                    type="checkbox"
                    checked={draft.api_use_hotwords}
                    onChange={(e) => set("api_use_hotwords", e.target.checked)}
                  />
                  <span className="check-label">{t("serverApiHotwords")}</span>
                </div>
                <div className="check-row">
                  <input
                    type="checkbox"
                    checked={draft.api_use_initial_prompt}
                    onChange={(e) => set("api_use_initial_prompt", e.target.checked)}
                  />
                  <span className="check-label">{t("serverApiPrompt")}</span>
                </div>
                <div className="check-row">
                  <input
                    type="checkbox"
                    checked={draft.api_use_groq_key}
                    onChange={(e) => set("api_use_groq_key", e.target.checked)}
                  />
                  <span className="check-label">{t("serverApiGroqKey")}</span>
                </div>
              </div>
            </>
          )}

          {tab === "history" && (
            <>
              <div className="check-row">
                <input
                  type="checkbox"
                  checked={draft.auto_clear_on_start}
                  onChange={(e) => set("auto_clear_on_start", e.target.checked)}
                />
                <span className="check-label">{t("autoClearOnStart")}</span>
              </div>
              <div className={"field" + (!draft.auto_clear_on_start ? " disabled" : "")}>
                <label>{t("autoClearDays")}</label>
                <div className="field-row">
                  <input
                    type="number"
                    min={0}
                    max={365}
                    disabled={!draft.auto_clear_on_start}
                    value={draft.auto_clear_days}
                    onChange={(e) => set("auto_clear_days", parseInt(e.target.value) || 0)}
                    style={{ maxWidth: 120 }}
                  />
                  <span className="check-label" style={{ alignSelf: "center" }}>
                    {draft.auto_clear_days === 0 ? t("autoClearDaysAll") : t("autoClearDaysDesc")}
                  </span>
                </div>
              </div>
              <div className="field">
                <button
                  className="btn"
                  onClick={async () => {
                    try {
                      const dir = await getRecordingDir();
                      await openInExplorer(dir);
                    } catch {
                      /* ignore */
                    }
                  }}
                >
                  {t("openRecordingsFolder")}
                </button>
              </div>
            </>
          )}

          {tab === "save" && (
            <>
              <div className="desc" style={{ marginBottom: 12, lineHeight: 1.5 }}>
                {t("saveTabDesc")}
              </div>
              {persistGroups.map((g) => (
                <div key={g.title}>
                  <div className="settings-group-title">{g.title}</div>
                  {g.items.map((it) => {
                    const resetting = draft.persist_resets.includes(it.key);
                    return (
                      <div className="check-row" key={it.key}>
                        <input
                          type="checkbox"
                          checked={!resetting}
                          onChange={(e) => {
                            const cur = new Set(draft.persist_resets);
                            if (e.target.checked) {
                              cur.delete(it.key);
                            } else {
                              cur.add(it.key);
                            }
                            set("persist_resets", Array.from(cur));
                          }}
                        />
                        <span className="check-label">{it.label}</span>
                      </div>
                    );
                  })}
                </div>
              ))}
            </>
          )}

          {tab === "about" && (
            <div className="settings-about">
              <AboutView ui={ui} t={t} />
            </div>
          )}
        </div>
      </div>

      {clearHistoryConfirm && (
        <ConfirmDialog
          t={t}
          message={t("confirmClear")}
          onCancel={() => setClearHistoryConfirm(false)}
          onConfirm={() => {
            clearHistory();
            setClearHistoryConfirm(false);
          }}
        />
      )}

      {removeModuleConfirm && (
        <ConfirmDialog
          t={t}
          message={t("modulesRemoveConfirm")}
          onCancel={() => setRemoveModuleConfirm(null)}
          onConfirm={() => {
            const id = removeModuleConfirm;
            setRemoveModuleConfirm(null);
            modulesRemove(id)
              .then(() => refreshModules())
              .catch((e) => setModuleMessage(e instanceof Error ? e.message : String(e)));
          }}
        />
      )}
    </div>
  );
}
