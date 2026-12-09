import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { T } from "../i18n";
import type { UiState } from "../App";
import {
  clearLiveText,
  copyText,
  listMicrophones,
  listModels,
  modelPretty,
  NEO_LIVE_MODEL,
  pickOutputFolder,
  saveTextFile,
  setSettings,
  startLiveSelected,
  startNeoLive,
  stopLive,
  stopNeoLive,
  translateText,
} from "../api";
import { ASR_LANGS } from "../asrlangs";
import { TRANSLATE_LANGS } from "../langs";
import { liveStore } from "../liveStore";
import { ConfirmDialog } from "./ConfirmDialog";
import { DropSelect } from "./DropSelect";

interface Props {
  ui: UiState;
  t: T;
}

type Engine = "whisper" | "nemotron";

const STATUS_KEY: Record<string, string> = {
  idle: "liveIdle",
  starting: "liveStarting",
  listening: "liveListening",
  stopping: "liveStopping",
  stopped: "liveIdle",
  error: "liveError",
};

export function LiveView({ ui, t }: Props) {
  useSyncExternalStore(liveStore.subscribe, () => liveStore.version);
  const text = liveStore.text;
  const active = liveStore.active;
  const phase = liveStore.phase;
  const error = liveStore.error;

  const [mics, setMics] = useState<string[]>([]);
  const [models, setModels] = useState<string[]>([]);
  const [model, setModel] = useState(ui.settings.live_model || NEO_LIVE_MODEL);
  const [engine, setEngine] = useState<Engine>(
    (ui.settings.live_model || NEO_LIVE_MODEL) === NEO_LIVE_MODEL ? "nemotron" : "whisper",
  );
  const [mic, setMic] = useState(ui.settings.live_mic || "");
  const [language, setLanguage] = useState(ui.settings.live_language || "ru");
  const [keepDictation, setKeepDictation] = useState(ui.settings.live_keep_dictation);
  const [paragraph, setParagraph] = useState(ui.settings.live_paragraph);
  const [pauseSec, setPauseSec] = useState(ui.settings.live_pause_sec || 2);
  const [format, setFormat] = useState<"txt" | "md">(
    (ui.settings.live_format as "txt" | "md") || "txt",
  );
  const [withTime, setWithTime] = useState(ui.settings.live_with_time);
  const [translateOn, setTranslateOn] = useState(ui.settings.live_translate);
  const [translateTo, setTranslateTo] = useState(ui.settings.live_translate_to || "en");
  const [saveDir, setSaveDir] = useState(ui.settings.live_save_dir || "");
  const [notice, setNotice] = useState("");
  const [copied, setCopied] = useState(false);
  const [additionalOpen, setAdditionalOpen] = useState(true);
  const [translateOpen, setTranslateOpen] = useState(true);
  const [clearConfirm, setClearConfirm] = useState(false);
  const boxRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  const noticeTimer = useRef<number | null>(null);
  const startPending = useRef<Promise<void> | null>(null);
  const stopRequested = useRef(false);

  const isNeo = model === NEO_LIVE_MODEL;

  useEffect(() => {
    listMicrophones().then(setMics).catch(() => {});
    listModels().then(setModels).catch(() => {});
  }, []);

  // Adopt persisted settings once they arrive from the backend. Each tab owns
  // its own fields, so changing a file setting can never change these.
  useEffect(() => {
    const m = ui.settings.live_model || NEO_LIVE_MODEL;
    setModel((cur) => (cur === m ? cur : m));
    setEngine(m === NEO_LIVE_MODEL ? "nemotron" : "whisper");
    setMic((cur) => (cur === ui.settings.live_mic ? cur : ui.settings.live_mic || ""));
    setLanguage((cur) => (cur === ui.settings.live_language ? cur : ui.settings.live_language || "ru"));
    setKeepDictation((cur) => (cur === ui.settings.live_keep_dictation ? cur : ui.settings.live_keep_dictation));
    setParagraph((cur) => (cur === ui.settings.live_paragraph ? cur : ui.settings.live_paragraph));
    setPauseSec((cur) => (cur === ui.settings.live_pause_sec ? cur : ui.settings.live_pause_sec || 2));
    const fmt = (ui.settings.live_format as "txt" | "md") || "txt";
    setFormat((cur) => (cur === fmt ? cur : fmt));
    setWithTime((cur) => (cur === ui.settings.live_with_time ? cur : ui.settings.live_with_time));
    setTranslateOn((cur) => (cur === ui.settings.live_translate ? cur : ui.settings.live_translate));
    const tl = ui.settings.live_translate_to || "en";
    setTranslateTo((cur) => (cur === tl ? cur : tl));
    setSaveDir((cur) => (cur === ui.settings.live_save_dir ? cur : ui.settings.live_save_dir || ""));
  }, [
    ui.settings.live_model,
    ui.settings.live_mic,
    ui.settings.live_language,
    ui.settings.live_keep_dictation,
    ui.settings.live_paragraph,
    ui.settings.live_pause_sec,
    ui.settings.live_format,
    ui.settings.live_with_time,
    ui.settings.live_translate,
    ui.settings.live_translate_to,
    ui.settings.live_save_dir,
  ]);

  useEffect(() => () => {
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
  }, []);

  // Keep the newest text visible, but never fight the user's own scrolling.
  useEffect(() => {
    const box = boxRef.current;
    if (box && stickRef.current) box.scrollTop = box.scrollHeight;
  }, [text]);

  const flash = (msg: string) => {
    setNotice(msg);
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(""), 2200);
  };

  const persist = (patch: Partial<typeof ui.settings>) => {
    setSettings({ ...ui.settings, ...patch }).catch(() => {});
  };

  const requestStop = () => {
    // Stop the engine that actually started, even if the dropdown was changed
    // while the session was running.
    if (engine === "nemotron") stopNeoLive();
    else stopLive();
  };

  const onToggle = async () => {
    if (active) {
      // Stop may be clicked before `start_*` has reached the backend. Record
      // the intent and repeat it once the session actually exists.
      stopRequested.current = true;
      requestStop();
      return;
    }
    liveStore.clear();
    stopRequested.current = false;
    const nextEngine = isNeo ? "nemotron" : "whisper";
    setEngine(nextEngine);
    // Show the loading stage immediately, before the model is created. This
    // also makes Stop clickable while the backend is still preparing the stream.
    liveStore.setState({ active: true, phase: "starting", error: null });
    const pending = isNeo
      ? startNeoLive(mic, language)
      : startLiveSelected(mic, keepDictation, model, "");
    startPending.current = pending;
    try {
      await pending;
      if (stopRequested.current) {
        // The first stop could have arrived before the session was registered.
        requestStop();
      }
    } catch (e) {
      liveStore.setState({ active: false, phase: "error", error: String(e) });
    } finally {
      if (startPending.current === pending) startPending.current = null;
    }
  };

  const preparedText = async (): Promise<string> => {
    if (!translateOn || !text) return text;
    try {
      return await translateText(text, translateTo, language);
    } catch {
      flash(t("liveSaveFailed"));
      return text;
    }
  };

  const onCopy = async () => {
    if (!text) return;
    try {
      await copyText(await preparedText());
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
      flash(t("copied"));
    } catch {
      flash(t("liveSaveFailed"));
    }
  };

  const onSave = async () => {
    if (!text.trim()) return;
    let dir = saveDir;
    if (!dir) {
      try {
        dir = await pickOutputFolder();
      } catch {
        return;
      }
      if (!dir) return;
      setSaveDir(dir);
    }
    const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
    const ready = await preparedText();
    const body = withTime
      ? `[${new Date().toLocaleString("ru-RU")}]\n\n${ready}\n`
      : `${ready}\n`;
    const file = `${dir.replace(/[\\/]+$/, "")}\\live_${stamp}.${format}`;
    try {
      await saveTextFile(file, body);
      flash(t("liveSaved"));
    } catch {
      flash(t("liveSaveFailed"));
    }
  };

  const onClear = () => {
    if (!text) return;
    setClearConfirm(true);
  };

  const confirmClear = () => {
    liveStore.clear();
    void clearLiveText().catch(() => {});
    setCopied(false);
    setClearConfirm(false);
  };

  const statusText = error
    ? `${t("liveError")}: ${error}`
    : t((STATUS_KEY[phase] ?? "liveIdle") as Parameters<T>[0]);

  const micOptions = [
    { value: "", label: t("liveMicDefault") },
    { value: "__system__", label: t("liveSourceSystem") },
    { value: "__both__", label: t("liveSourceBoth") },
    ...mics.map((m) => ({ value: m, label: m })),
  ];

  // Nemotron is first and default; every locally available Whisper model stays
  // selectable below it. Device (GPU/CPU) is the one already shown in the header.
  const localModels = (models.length ? models : [model]).filter(
    (m) => m !== NEO_LIVE_MODEL && !m.startsWith("groq"),
  );
  const modelOptions = [
    { value: NEO_LIVE_MODEL, label: "Nemotron 3.5 Live (рекомендуется)" },
    ...localModels.map((m) => ({ value: m, label: modelPretty(m) })),
  ];

  // Action buttons live in the text header — the same row as the section title,
  // exactly like the other tabs. Only reusable primitives are used here.
  const actions = (
    <div className="live-actions">
      <button
        className={`btn small ${active ? "stop" : "primary"}`}
        onClick={onToggle}
        title={active ? t("liveStop") : t("liveStart")}
      >
        {active ? t("liveStop") : t("liveStart")}
      </button>
      <button className="icon-btn" disabled={!text} onClick={onCopy} title={t("liveCopy")}>
        {copied ? (
          <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="2"><path d="M3 8.5l3 3 7-7"/></svg>
        ) : (
          <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5"><rect x="5" y="5" width="9" height="9" rx="1.5"/><path d="M3 11V3.5A1.5 1.5 0 014.5 2H11"/></svg>
        )}
      </button>
      <button className="icon-btn" disabled={!text.trim()} onClick={onSave} title={t("liveSave")}>
        <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5">
          <rect x="2.5" y="2.5" width="11" height="11" rx="1.5" />
          <path d="M5.5 2.5v4h5" />
          <path d="M5 13.5v-4h6v4" />
        </svg>
      </button>
      <button className="icon-btn danger" disabled={!text} onClick={onClear} title={t("liveClear")}>
        <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5">
          <path d="M3.5 4.5h9M6 4.5V2.5h4v2M5 4.5l0.8 9h4.4l0.8-9" />
        </svg>
      </button>
      {notice && <span className="live-notice">{notice}</span>}
    </div>
  );

  return (
    <div className="live-view">
      <div className="live-split">
        <div className="live-pane live-pane-left">
          <div className="transcribe-section">
            <div className="transcribe-section-title">{t("liveSettings")}</div>
            <div className="transcribe-section-body">
              <div className="field transcribe-field">
                <label>{t("model")}</label>
                <DropSelect
                  value={model}
                  options={modelOptions}
                  onChange={(v) => {
                    setModel(v);
                    setEngine(v === NEO_LIVE_MODEL ? "nemotron" : "whisper");
                  }}
                />
                {isNeo && <div className="desc">{t("liveNeoHint")}</div>}
              </div>
              <div className="field transcribe-field">
                <label>{t("sourceLanguage")}</label>
                <DropSelect
                  value={language || "auto"}
                  options={[{ value: "auto", label: t("langAuto") }, ...ASR_LANGS.map(([code, name]) => ({ value: code, label: name }))]}
                  onChange={setLanguage}
                />
                {!isNeo && <div className="desc">{t("liveLanguageWhisperNote")}</div>}
              </div>
              <div className="field transcribe-field">
                <label>{t("liveSource")}</label>
                <DropSelect value={mic} options={micOptions} onChange={setMic} />
              </div>
              {!isNeo && (
                <div className="field transcribe-field">
                  <label>{t("liveModelMode")}</label>
                  <div className="check-row">
                    <input
                      type="checkbox"
                      checked={keepDictation}
                      onChange={(e) => setKeepDictation(e.target.checked)}
                    />
                    <span className="check-label">{t("liveKeepDictation")}</span>
                  </div>
                  <div className="desc">
                    {keepDictation ? t("liveModelFile") : t("liveModelMic")}
                  </div>
                  <div className="desc">{t("liveKeepDictationHint")}</div>
                </div>
              )}
            </div>
          </div>

          <div className="transcribe-section">
            <button
              type="button"
              className="transcribe-section-toggle"
              aria-expanded={additionalOpen}
              onClick={() => setAdditionalOpen((v) => !v)}
            >
              <span>{t("transcribeAdditional")}</span>
              <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.8">
                <path d="M4 6l4 4 4-4" />
              </svg>
            </button>
            {additionalOpen && (
              <div className="transcribe-section-content">
                <div className="check-row">
                  <input
                    type="checkbox"
                    checked={paragraph}
                    onChange={(e) => setParagraph(e.target.checked)}
                  />
                  <span className="check-label">{t("liveParagraph")}</span>
                </div>
                <div className={"field transcribe-field" + (!paragraph ? " disabled" : "")}>
                  <label>{t("livePauseSec")}</label>
                  <input
                    type="number"
                    min={0.2}
                    max={60}
                    step={0.5}
                    disabled={!paragraph}
                    value={pauseSec}
                    onChange={(e) => setPauseSec(parseFloat(e.target.value) || 2)}
                  />
                  <div className="desc">{t("livePauseHint")}</div>
                </div>
                <div className="field transcribe-field">
                  <label>{t("liveFormat")}</label>
                  <DropSelect
                    value={format}
                    options={[
                      { value: "txt", label: ".txt" },
                      { value: "md", label: ".md" },
                    ]}
                    onChange={(v) => setFormat(v as "txt" | "md")}
                  />
                </div>
                <div className="check-row">
                  <input type="checkbox" checked={withTime} onChange={(e) => setWithTime(e.target.checked)} />
                  <span className="check-label">{t("liveTimestamp")}</span>
                </div>
              </div>
            )}
          </div>

          <div className="transcribe-section">
            <button
              type="button"
              className="transcribe-section-toggle"
              aria-expanded={translateOpen}
              onClick={() => setTranslateOpen((v) => !v)}
            >
              <span>{t("transcribeTranslate")}</span>
              <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.8">
                <path d="M4 6l4 4 4-4" />
              </svg>
            </button>
            {translateOpen && (
              <div className="transcribe-section-content">
                <div className="check-row">
                  <input type="checkbox" checked={translateOn} onChange={(e) => setTranslateOn(e.target.checked)} />
                  <span className="check-label">{t("translateText")}</span>
                </div>
                <div className={"field transcribe-field" + (!translateOn ? " disabled" : "")}>
                  <label>{t("translateTo")}</label>
                  <DropSelect
                    value={translateTo}
                    options={TRANSLATE_LANGS.map(([code, name]) => ({ value: code, label: name }))}
                    onChange={setTranslateTo}
                    disabled={!translateOn}
                  />
                  <div className="desc">{t("liveTranslateHint")}</div>
                </div>
              </div>
            )}
          </div>
        </div>
        <div className="live-divider" />

        <div className="live-pane live-pane-right">
          <div className="live-text-head">
            <span className="live-head-left">
              <span>{t("liveTextTitle")}</span>
              <span className={`live-status${phase === "starting" ? " starting" : ""}${error ? " err" : ""}`}>{statusText}</span>
              <span className="live-count">{text.length} {t("liveChars")}</span>
            </span>
            {actions}
          </div>
          <div
            ref={boxRef}
            className="live-text-box"
            tabIndex={0}
            onScroll={(e) => {
              const el = e.currentTarget;
              stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
            }}
          >
            {text ? text : <span className="live-placeholder">{t("liveEmpty")}</span>}
          </div>
        </div>
      </div>

      {/* Persist on change, after the local state has already updated. */}
      <LivePersist
        model={model}
        language={language}
        mic={mic}
        keepDictation={keepDictation}
        paragraph={paragraph}
        pauseSec={pauseSec}
        format={format}
        withTime={withTime}
        translateOn={translateOn}
        translateTo={translateTo}
        saveDir={saveDir}
        settings={ui.settings}
        persist={persist}
      />

      {clearConfirm && (
        <ConfirmDialog
          t={t}
          message={t("liveClearConfirm")}
          onCancel={() => setClearConfirm(false)}
          onConfirm={confirmClear}
        />
      )}
    </div>
  );
}

function LivePersist({
  model,
  language,
  mic,
  keepDictation,
  paragraph,
  pauseSec,
  format,
  withTime,
  translateOn,
  translateTo,
  saveDir,
  settings,
  persist,
}: {
  model: string;
  language: string;
  mic: string;
  keepDictation: boolean;
  paragraph: boolean;
  pauseSec: number;
  format: "txt" | "md";
  withTime: boolean;
  translateOn: boolean;
  translateTo: string;
  saveDir: string;
  settings: UiState["settings"];
  persist: (patch: Partial<UiState["settings"]>) => void;
}) {
  useEffect(() => {
    if (
      settings.live_model === model &&
      settings.live_language === language &&
      settings.live_mic === mic &&
      settings.live_keep_dictation === keepDictation &&
      settings.live_paragraph === paragraph &&
      settings.live_pause_sec === pauseSec &&
      settings.live_format === format &&
      settings.live_with_time === withTime &&
      settings.live_translate === translateOn &&
      settings.live_translate_to === translateTo &&
      settings.live_save_dir === saveDir
    ) {
      return;
    }
    persist({
      live_model: model,
      live_language: language,
      live_mic: mic,
      live_keep_dictation: keepDictation,
      live_paragraph: paragraph,
      live_pause_sec: pauseSec,
      live_format: format,
      live_with_time: withTime,
      live_translate: translateOn,
      live_translate_to: translateTo,
      live_save_dir: saveDir,
    });
    // `persist` is recreated every render; only real value changes matter here.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [model, language, mic, keepDictation, paragraph, pauseSec, format, withTime, translateOn, translateTo, saveDir]);
  return null;
}
