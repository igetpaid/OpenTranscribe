import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { T } from "../i18n";
import type { UiState } from "../App";
import { ASR_LANGS } from "../asrlangs";
import { TRANSLATE_LANGS } from "../langs";
import { DropSelect } from "./DropSelect";
import { OutputSection } from "./OutputSection";
import { FileNameEditor } from "./FileNameEditor";
import { FileInfoRow } from "./FileInfoRow";
import { FolderOpenIcon } from "./FolderOpenIcon";
import { ExternalLinkIcon } from "./ExternalLinkIcon";
import { UrlLinkIcon } from "./UrlLinkIcon";
import { UrlImportDialog, type UrlDownloadResult } from "./UrlImportDialog";
import { diarizeStore, isWhisperAsr, type DiarFile } from "../diarizeStore";
import { fileKey, nameFromUrl, nextFileId } from "../transcribeStore";
import { claimNames, wantedName, templatedStem, type NameContext } from "../outputNames";
import {
  askIncludeNested,
  cancelDiarization,
  cancelDiarizeFile,
  cleanupEmptyOutputs,
  expandDropPaths,
  formatMs,
  GIGAAM_ASR_MODEL,
  GIGAAM_VOICE_MODEL,
  modelPretty,
  neoDiarizeFiles,
  neoDiarizeFilesWhisper,
  openInExplorer,
  openResultFile,
  pickAudioFiles,
  pickInputFolderDir,
  pickOutputFolder,
  previewOutputNames,
  setSettings,
} from "../api";

interface Props {
  ui: UiState;
  t: T;
  /** Only the visible file tab reacts to global drag-and-drop events. */
  active?: boolean;
}

type Format = "txt" | "md" | "srt" | "vtt";

const DIARIZE_ASR_MODELS = [
  { value: GIGAAM_ASR_MODEL, labelKey: "asrGigaam" },
  { value: "large-v3-turbo", labelKey: "asrWhisperTurbo" },
  { value: "large-v3", labelKey: "asrWhisperV3" },
  { value: "parakeet-tdt-0.6b-v3.q8_0.gguf", labelKey: "asrParakeet" },
] as const;

const DIARIZE_VOICE_MODELS = [
  { value: "Nemotron-3-Diarization.q8_0.gguf", labelKey: "diarNemotron" },
  { value: "diar_streaming_sortformer_4spk-v2.q8_0.gguf", labelKey: "diarSortformer" },
  { value: GIGAAM_VOICE_MODEL, labelKey: "diarSortformer21" },
] as const;

function voiceLabel(t: T, model?: string): string {
  // Short label for the result badge. The selector keeps the full
  // «до 8 / до 4 голосов» wording; the badge only needs the model family.
  const found = DIARIZE_VOICE_MODELS.find((m) => m.value === model);
  if (!found) return model || "";
  const shortKey = found.value.startsWith("Nemotron") ? "diarNemotronShort" : "diarSortformerShort";
  return t(shortKey);
}

export function DiarizeView({ ui, t, active = false }: Props) {
  const s = ui.settings;
  // Drag-drop handlers are registered once; read settings through a ref so a
  // freshly loaded lock state is never missed in those callbacks.
  const uiRef = useRef(ui);
  uiRef.current = ui;
  const activeRef = useRef(active);
  activeRef.current = active;

  // Same app-level lifecycle as «Распознать из файла»: the queue survives tab
  // switches and all progress events are handled in App.
  useSyncExternalStore(diarizeStore.subscribe, () => diarizeStore.version);
  const files = diarizeStore.files;
  const running = diarizeStore.running;
  const outputDir = diarizeStore.outputDir;

  const [, setTick] = useState(0);
  useEffect(() => {
    if (!running) return;
    const id = window.setInterval(() => setTick((v) => v + 1), 1000);
    return () => window.clearInterval(id);
  }, [running]);

  const [asrModel, setAsrModel] = useState(s.diarize_asr_model || DIARIZE_ASR_MODELS[0].value);
  const [diarModel, setDiarModel] = useState(s.diarize_model || DIARIZE_VOICE_MODELS[0].value);
  const [format, setFormat] = useState<Format>((s.diarize_format as Format) || "txt");
  const [language, setLanguage] = useState(s.diarize_language === "auto" ? "" : s.diarize_language);
  const [translateOn, setTranslateOn] = useState(s.diarize_translate);
  const [translateTo, setTranslateTo] = useState(s.diarize_translate_to || "en");
  const [keepOriginal, setKeepOriginal] = useState(s.diarize_keep_original);
  const [dragOver, setDragOver] = useState(false);
  const [urlDialogOpen, setUrlDialogOpen] = useState(false);
  // Local mirror of the saving mode: the checkbox must take effect at once,
  // before the settings write round-trip finishes.
  const [folderMode, setFolderMode] = useState(s.diarize_output_locked);
  useEffect(() => setFolderMode(s.diarize_output_locked), [s.diarize_output_locked]);
  // Same collapsible translation header as the file tab; position is saved.
  const [translateOpen, setTranslateOpen] = useState(s.diarize_translate_open);
  // «Дополнительно» (speaker renaming) is hidden by default like the other
  // optional sections, and remembers its last position.
  const [additionalOpen, setAdditionalOpen] = useState(s.diarize_additional_open);
  const [namePrefix, setNamePrefix] = useState(s.diarize_name_prefix || "");
  const [nameSuffix, setNameSuffix] = useState(s.diarize_name_suffix || "");
  const [speakerNames, setSpeakerNames] = useState<string[]>(() => {
    const saved = s.diarize_speaker_names || [];
    return Array.from({ length: 8 }, (_, i) => saved[i] || "");
  });
  // Drag-drop is registered once; read the live form values from here so a
  // typed prefix or changed model is never the stale value from mount time.
  const formRef = useRef({
    asrModel, diarModel, format, language, namePrefix, nameSuffix, folderMode,
  });
  formRef.current = {
    asrModel, diarModel, format, language, namePrefix, nameSuffix, folderMode,
  };
  const unlistenRef = useRef<(() => void) | null>(null);

  const update = (patch: Partial<typeof s>) => {
    setSettings({ ...uiRef.current.settings, ...patch }).catch(() => {});
  };

  // Adopt persisted selections when they arrive from the backend. The legacy
  // `whisper-local` marker from the previous build maps to large-v3-turbo.
  useEffect(() => {
    const am = s.diarize_asr_model === "whisper-local" ? "large-v3-turbo" : s.diarize_asr_model || DIARIZE_ASR_MODELS[0].value;
    setAsrModel((cur) => (cur === am ? cur : am));
    const dm = s.diarize_model || DIARIZE_VOICE_MODELS[0].value;
    setDiarModel((cur) => (cur === dm ? cur : dm));
    const fmt = (s.diarize_format as Format) || "txt";
    setFormat((cur) => (cur === fmt ? cur : fmt));
    const lng = s.diarize_language === "auto" ? "" : s.diarize_language;
    setLanguage((cur) => (cur === lng ? cur : lng));
    setTranslateOn((cur) => (cur === s.diarize_translate ? cur : s.diarize_translate));
    const tl = s.diarize_translate_to || "en";
    setTranslateTo((cur) => (cur === tl ? cur : tl));
    setKeepOriginal((cur) => (cur === s.diarize_keep_original ? cur : s.diarize_keep_original));
    setTranslateOpen(s.diarize_translate_open);
    setAdditionalOpen(s.diarize_additional_open);
    setNamePrefix((cur) => (cur === s.diarize_name_prefix ? cur : s.diarize_name_prefix || ""));
    setNameSuffix((cur) => (cur === s.diarize_name_suffix ? cur : s.diarize_name_suffix || ""));
    const savedNames = s.diarize_speaker_names || [];
    setSpeakerNames(Array.from({ length: 8 }, (_, i) => savedNames[i] || ""));
  }, [
    s.diarize_asr_model,
    s.diarize_model,
    s.diarize_format,
    s.diarize_language,
    s.diarize_translate,
    s.diarize_translate_to,
    s.diarize_keep_original,
    s.diarize_translate_open,
    s.diarize_additional_open,
    s.diarize_name_prefix,
    s.diarize_name_suffix,
    s.diarize_speaker_names,
  ]);

  const toggleTranslate = () => {
    const next = !translateOpen;
    setTranslateOpen(next);
    update({ diarize_translate_open: next });
  };

  const toggleAdditional = () => {
    const next = !additionalOpen;
    setAdditionalOpen(next);
    update({ diarize_additional_open: next });
  };

  const setSpeakerName = (index: number, value: string) => {
    const next = speakerNames.map((n, i) => (i === index ? value : n));
    setSpeakerNames(next);
    update({ diarize_speaker_names: next });
  };

  // Restore the folder only when pinned. In «Сохранять рядом с исходниками»
  // mode no old path is restored — the folder follows the queued files.
  useEffect(() => {
    if (!diarizeStore.outputDir && folderMode && s.diarize_output_dir) {
      diarizeStore.setOutputDir(s.diarize_output_dir);
    }
  }, [s.diarize_output_dir, folderMode]);

  const setOutputDirAndSave = (d: string) => {
    diarizeStore.setOutputDir(d);
    if (folderMode) update({ diarize_output_dir: d });
  };

  const folderOf = (path: string) => path.replace(/[\\/][^\\/]+$/, "");

  /** Folder results will actually be written to for the given paths. */
  const effectiveOutputDir = (paths: string[]) => {
    if (folderMode) return diarizeStore.outputDir || s.diarize_output_dir || "";
    return paths.length > 0 ? folderOf(paths[0]) : "";
  };

  const onSetOutputFolderMode = (enabled: boolean) => {
    setFolderMode(enabled);
    if (!enabled) {
      // Checkbox turned on: forget the pinned folder at once and follow the
      // files already waiting in the queue.
      const paths = diarizeStore.files.map((f) => f.path);
      diarizeStore.setOutputDir(paths.length > 0 ? folderOf(paths[0]) : "");
    }
    update({
      diarize_output_locked: enabled,
      diarize_output_dir: enabled ? diarizeStore.outputDir : "",
    });
  };

  // Tauri native drag-and-drop (identical to the file tab).
  useEffect(() => {
    let mounted = true;
    getCurrentWebview()
      .onDragDropEvent((event) => {
        if (!mounted || !activeRef.current) return;
        if (event.payload.type === "drop") {
          setDragOver(false);
          addFromPaths(event.payload.paths);
        } else if (event.payload.type === "enter") {
          setDragOver(true);
        } else if (event.payload.type === "leave") {
          setDragOver(false);
        }
      })
      .then((unlisten) => {
        unlistenRef.current = unlisten;
      });
    return () => {
      mounted = false;
      unlistenRef.current?.();
    };
  }, []);

  const addFiles = useCallback(
    (paths: string[], displayNames: string[] = []) => {
      const newEntries: DiarFile[] = paths.map((p, i) => {
        const name = p.split(/[\\/]/).pop() || p;
        return {
          id: nextFileId(),
          path: p,
          name,
          status: "queued" as const,
          outputName: displayNames[i] || name,
          outputClaimed: false,
        };
      });
      diarizeStore.setFiles([...newEntries, ...diarizeStore.files]);
    },
    [],
  );

  const addFromPaths = async (paths: string[]) => {
    let list = paths;
    try {
      const r = await expandDropPaths(paths, false);
      list = r.files;
      if (r.nested) {
        const includeNested = await askIncludeNested();
        if (includeNested) {
          const r2 = await expandDropPaths(paths, true);
          list = r2.files;
        }
      }
    } catch {
      list = paths;
    }
    // Done rows are history only — the same file can be dropped again.
    const existing = new Set(
      diarizeStore.files.filter((f) => f.status !== "done").map((f) => f.path),
    );
    const fresh = list.filter((p) => !existing.has(p));

    // Same add-time preview as «Распознать из файла»: show the exact `_2` name
    // in the row the moment the file is dropped. Read live values from the ref:
    // the drop callback itself was created before the settings were loaded.
    const form = formRef.current;
    const settings = uiRef.current.settings;
    const locked = form.folderMode;
    const targetDir = locked
      ? diarizeStore.outputDir || settings.diarize_output_dir || ""
      : paths[0]?.replace(/[\\/][^\\/]+$/, "") || "";
    const fmt = (settings.diarize_format as Format) || "txt";
    const nameCtx: NameContext = {
      md: form.asrModel,
      vm: form.diarModel,
      language: form.language,
      prefix: form.namePrefix,
      suffix: form.nameSuffix,
    };
    const desired = fresh.map((p) => templatedStem(p.split(/[\\/]/).pop() || p, nameCtx));
    let displayNames: string[] = [];
    if (targetDir && fresh.length > 0) {
      try {
        displayNames = await previewOutputNames(
          targetDir,
          fresh,
          fmt,
          diarizeStore.files.map((f) => f.outputName || f.name),
          desired,
        );
      } catch {
        // Filesystem check unavailable — derive plain result names.
      }
    }
    if (displayNames.length !== fresh.length) {
      displayNames = desired.map((stem) => `${stem}.${fmt}`);
    }
    addFiles(fresh, displayNames);
    if (!locked && paths.length > 0 && targetDir) setOutputDirAndSave(targetDir);
  };

  // Downloaded links become ordinary local files. Failed links are ordinary
  // error rows in the same queue — no separate URL entity survives.
  const handleUrlDownloaded = (result: UrlDownloadResult) => {
    setUrlDialogOpen(false);
    const form = formRef.current;
    const fmt = (uiRef.current.settings.diarize_format as Format) || "txt";
    const ctx: NameContext = {
      md: form.asrModel,
      vm: form.diarModel,
      language: form.language,
      prefix: form.namePrefix,
      suffix: form.nameSuffix,
    };
    const filesAdded: DiarFile[] = result.files.map((media) => ({
      id: nextFileId(),
      path: media.path,
      name: media.name,
      outputName: `${templatedStem(media.name, ctx)}.${fmt}`,
      outputClaimed: false,
      status: "queued",
    }));
    const errorRows: DiarFile[] = result.errors.map(({ url, error }) => ({
      id: nextFileId(),
      path: url,
      name: nameFromUrl(url),
      outputName: nameFromUrl(url),
      status: "error",
      error: t("urlDownloadError", { error }),
    }));
    if (filesAdded.length > 0 || errorRows.length > 0) {
      diarizeStore.setFiles([...filesAdded, ...errorRows, ...diarizeStore.files]);
      if (!folderMode && result.files.length > 0) {
        setOutputDirAndSave(result.files[0].dir);
      }
    }
    if (result.autoStart && filesAdded.length > 0) {
      void onStart(filesAdded);
    }
  };

  // Same live retemplating as the file tab: rows whose result name has not
  // been claimed yet follow every prefix/suffix/model change immediately.
  useEffect(() => {
    const timer = window.setTimeout(() => {
      const settings = uiRef.current.settings;
      const form = formRef.current;
      const targets = diarizeStore.files.filter(
        (f) => f.status === "queued" && !f.outputClaimed && !f.nameManuallyEdited,
      );
      if (targets.length === 0) return;
      const fmt = (settings.diarize_format as Format) || "txt";
      const ctx: NameContext = {
        md: form.asrModel,
        vm: form.diarModel,
        language: form.language,
        prefix: form.namePrefix,
        suffix: form.nameSuffix,
      };
      const desired = targets.map((f) => templatedStem(f.name, ctx));
      const dir = form.folderMode
        ? diarizeStore.outputDir || settings.diarize_output_dir || ""
        : targets[0].path.replace(/[\\/][^\\/]+$/, "");
      if (!dir) return;
      const targetPaths = new Set(targets.map((f) => f.path));
      const seed = diarizeStore.files
        .filter((f) => !targetPaths.has(f.path))
        .map((f) => f.outputName || f.name);
      previewOutputNames(dir, targets.map((f) => f.path), fmt, seed, desired)
        .then((names) => {
          names.forEach((n, i) =>
            diarizeStore.patchFile(targets[i].id || targets[i].name, { outputName: n }),
          );
        })
        .catch(() => {
          desired.forEach((stem, i) =>
            diarizeStore.patchFile(targets[i].id || targets[i].name, {
              outputName: `${stem}.${fmt}`,
            }),
          );
        });
    }, 120);
    return () => window.clearTimeout(timer);
  }, [
    namePrefix, nameSuffix, asrModel, diarModel, format, language, folderMode,
    s.diarize_output_dir,
  ]);

  const onPickFiles = async () => {
    const paths = await pickAudioFiles();
    if (paths.length > 0) addFromPaths(paths);
  };

  const onPickFolder = async () => {
    const dir = await pickInputFolderDir();
    if (dir) await addFromPaths([dir]);
  };

  const onPickOutputFolder = async () => {
    const path = await pickOutputFolder();
    if (path) setOutputDirAndSave(path);
  };

  const onRemoveFile = (idx: number) => {
    diarizeStore.setFiles(diarizeStore.files.filter((_, i) => i !== idx));
  };

  const onClearAll = () => {
    if (!running) diarizeStore.setFiles([]);
  };

  const startBatch = (paths: string[], names: string[], dir: string) => {
    const namesForSpeakers = speakerNames.slice();
    if (isWhisperAsr(asrModel)) {
      return neoDiarizeFilesWhisper(
        paths, dir, format, language, translateOn, translateTo, asrModel, diarModel,
        names, keepOriginal, namesForSpeakers,
      );
    }
    return neoDiarizeFiles(
      paths, dir, format, language, translateOn, translateTo, asrModel, diarModel,
      names, keepOriginal, namesForSpeakers,
    );
  };

  const onStart = async (overrideFiles?: DiarFile[]) => {
    const source = overrideFiles ?? files;
    if (source.length === 0 || running) return;
    const pending = source.filter((f) => f.status === "queued");
    if (pending.length === 0) return;
    const pendingPaths = pending.map((f) => f.path);
    if (pendingPaths.length === 0) return;
    // Re-check the folder at launch. A folder picked earlier is irrelevant in
    // «Сохранять рядом с исходниками» mode — results go next to the files that
    // are actually queued now, not to a stale saved directory.
    const dir = effectiveOutputDir(pendingPaths);
    if (!dir) return;
    diarizeStore.setOutputDir(dir);
    // Claim names before starting: the empty placeholders make the names
    // visible (and taken) to the other tab right away.
    const claimed = await claimNames(
      dir,
      pending.map((f) => wantedName(f.outputName, f.name, format)),
    );
    claimed.forEach((name, i) =>
      diarizeStore.patchFile(pending[i].id || pending[i].name, {
        outputName: name,
        outputClaimed: true,
      }),
    );
    diarizeStore.setBatch({
      outputDir: dir,
      asrModel,
      diarModel,
      format,
      language,
      translate: translateOn,
      translateTo: translateOn ? translateTo : "",
      keepOriginal,
      outputNames: claimed,
      speakerNames: speakerNames.slice(),
    });
    diarizeStore.setRunning(true);
    try {
      await startBatch(pendingPaths, claimed, dir);
    } catch (e) {
      diarizeStore.setFiles(
        diarizeStore.files.map((f) =>
          f.status === "transcribing" ? { ...f, status: "error", error: String(e) } : f,
        ),
      );
      diarizeStore.setRunning(false);
    }
  };

  const onRetryFile = async (f: DiarFile) => {
    if (running) return;
    const dir = effectiveOutputDir([f.path]);
    if (!dir) return;
    diarizeStore.setOutputDir(dir);
    const claimed = await claimNames(dir, [wantedName(f.outputName, f.name, format)]);
    const name = claimed[0];
    diarizeStore.patchFile(f.id || f.name, {
      outputName: name,
      outputClaimed: true,
      status: "queued",
      error: undefined,
      output: undefined,
      chars: undefined,
      language: undefined,
      duration: undefined,
      asr_s: undefined,
      translate_to: undefined,
      translate_s: undefined,
      diarModel: undefined,
      speakers: undefined,
    });
    try {
      await startBatch([f.path], [name], dir);
    } catch (e) {
      diarizeStore.patchFile(f.id || f.name, { status: "error", error: String(e) });
    }
  };

  const onOpenOutput = () => {
    if (outputDir) openInExplorer(outputDir).catch(() => {});
  };

  const onOpenFile = (filePath: string) => {
    openInExplorer(filePath).catch(() => {});
  };

  const onOpenResult = (filePath: string) => {
    openResultFile(filePath).catch(() => {});
  };

  /** Drop zero-byte placeholders of cancelled «По голосам» files. */
  const cleanupOutputs = (items: DiarFile[]) => {
    const claimed = items.filter((f) => f.outputClaimed);
    if (claimed.length === 0) return;
    const dir = effectiveOutputDir(claimed.map((f) => f.path));
    if (!dir) return;
    const base = dir.replace(/[\\/]+$/, "");
    const paths = claimed.map(
      (f) => `${base}\\${wantedName(f.outputName, f.name, format)}`,
    );
    window.setTimeout(() => cleanupEmptyOutputs(paths).catch(() => {}), 400);
  };

  const onCancel = () => {
    const cancelled = files.filter((f) => f.status !== "done" && f.status !== "error");
    cancelDiarization().catch(() => {});
    cleanupOutputs(cancelled);
    cancelled.forEach((f) =>
      diarizeStore.patchFile(f.id || f.name, { outputClaimed: false }),
    );
  };

  const onCancelFile = (f: DiarFile) => {
    // Cancelling one file stops the whole diarization batch.
    const cancelled = files.filter((x) => x.status !== "done" && x.status !== "error");
    cancelDiarizeFile(fileKey(f)).catch(() => {});
    cleanupOutputs(cancelled);
    cancelled.forEach((x) =>
      diarizeStore.patchFile(x.id || x.name, { outputClaimed: false }),
    );
  };

  const formatTime = (seconds: number): string => {
    const h = Math.floor(seconds / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const sec = Math.floor(seconds % 60);
    if (h > 0) return `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
    return `${m}:${String(sec).padStart(2, "0")}`;
  };

  const doneCount = files.filter((f) => f.status === "done").length;
  const errorCount = files.filter((f) => f.status === "error").length;
  const totalCount = files.length;
  const queuedCount = files.filter((f) => f.status === "queued").length;
  const canStart = queuedCount > 0 && !!outputDir && !running;

  // GigaAM always uses Sortformer v2.1 — the older v2 and Nemotron GGUFs lack
  // the metadata transcribe.cpp needs. The selector stays visible but inactive.
  const isGigaam = asrModel === GIGAAM_ASR_MODEL;

  return (
    <div className="transcribe-view">
      <div className="transcribe-split">
        {/* ── Left: settings (two model selectors are diarize-specific) ── */}
        <div className="transcribe-pane transcribe-pane-left">
          <div className="transcribe-section">
            <div className="transcribe-section-title">{t("transcribeParams")}</div>
            <div className="transcribe-section-body">
              <div className="field transcribe-field">
                <label>{t("diarizeAsrModel")}</label>
                <DropSelect
                  value={asrModel}
                  options={DIARIZE_ASR_MODELS.map((m) => ({ value: m.value, label: t(m.labelKey) }))}
                  onChange={(v) => {
                    setAsrModel(v);
                    update({ diarize_asr_model: v });
                  }}
                />
              </div>
              <div className="field transcribe-field">
                <label>{t("diarizeVoiceModel")}</label>
                <DropSelect
                  value={isGigaam ? GIGAAM_VOICE_MODEL : diarModel}
                  disabled={isGigaam}
                  options={DIARIZE_VOICE_MODELS.map((m) => ({ value: m.value, label: t(m.labelKey) }))}
                  onChange={(v) => {
                    setDiarModel(v);
                    update({ diarize_model: v });
                  }}
                />
              </div>
              <div className="field transcribe-field">
                <label>{t("outputFormat")}</label>
                <DropSelect
                  value={format}
                  options={[
                    { value: "txt", label: t("formatTxt") },
                    { value: "md", label: t("formatMd") },
                    { value: "srt", label: t("formatSrt") },
                    { value: "vtt", label: t("formatVtt") },
                  ]}
                  onChange={(v) => {
                    setFormat(v as Format);
                    update({ diarize_format: v });
                  }}
                />
              </div>
              <div className="field transcribe-field">
                <label>{t("sourceLanguage")}</label>
                <DropSelect
                  value={language || "auto"}
                  options={[{ value: "auto", label: t("langAuto") }, ...ASR_LANGS.map(([code, name]) => ({ value: code, label: name }))]}
                  onChange={(v) => {
                    setLanguage(v === "auto" ? "" : v);
                    update({ diarize_language: v });
                  }}
                />
              </div>
            </div>
          </div>

          {/* ── «Дополнительно»: speaker renaming, collapsed by default ── */}
          <div className="transcribe-section">
            <button
              type="button"
              className="transcribe-section-toggle"
              aria-expanded={additionalOpen}
              onClick={toggleAdditional}
            >
              <span>{t("transcribeAdditional")}</span>
              <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.8">
                <path d="M4 6l4 4 4-4" />
              </svg>
            </button>
            {additionalOpen && (
              <div className="transcribe-section-content">
                <div className="speaker-names-hint">{t("diarizeSpeakerNamesHint")}</div>
                {speakerNames.map((name, i) => (
                  <div className="field transcribe-field speaker-name-field" key={i}>
                    <label>{`${t("diarizeSpeakerNames")} ${i + 1}`}</label>
                    <input
                      type="text"
                      value={name}
                      spellCheck={false}
                      onChange={(e) => setSpeakerName(i, e.target.value)}
                    />
                  </div>
                ))}
                <label className="check-row speaker-retry-row">
                  <input
                    type="checkbox"
                    checked={s.diarize_show_retry}
                    onChange={(e) => update({ diarize_show_retry: e.target.checked })}
                  />
                  <span className="check-label">{t("diarizeShowRetry")}</span>
                </label>
              </div>
            )}
          </div>

          {/* ── Translation section: same collapsible header as the file tab ── */}
          <div className="transcribe-section">
            <button
              type="button"
              className="transcribe-section-toggle"
              aria-expanded={translateOpen}
              onClick={toggleTranslate}
            >
              <span>{t("transcribeTranslate")}</span>
              <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.8">
                <path d="M4 6l4 4 4-4" />
              </svg>
            </button>
            {translateOpen && (
              <div className="transcribe-section-content">
                <div className="check-row">
                  <input
                    type="checkbox"
                    checked={translateOn}
                    onChange={(e) => {
                      setTranslateOn(e.target.checked);
                      update({ diarize_translate: e.target.checked });
                    }}
                  />
                  <span className="check-label">{t("translateText")}</span>
                </div>
                <div className={"field transcribe-field" + (!translateOn ? " disabled" : "")}>
                  <label>{t("translateTo")}</label>
                  <DropSelect
                    value={translateTo}
                    options={TRANSLATE_LANGS.map(([code, name]) => ({ value: code, label: name }))}
                    onChange={(v) => {
                      setTranslateTo(v);
                      update({ diarize_translate_to: v });
                    }}
                    disabled={!translateOn}
                  />
                </div>
                <div className={"check-row" + (!translateOn ? " disabled" : "")}>
                  <input
                    type="checkbox"
                    disabled={!translateOn}
                    checked={keepOriginal}
                    onChange={(e) => {
                      setKeepOriginal(e.target.checked);
                      update({ diarize_keep_original: e.target.checked });
                    }}
                  />
                  <span className="check-label">{t("keepOriginal")}</span>
                </div>
              </div>
            )}
          </div>

          {/* ── Output section (shared with «Распознать из файла») ── */}
          <OutputSection
            t={t}
            outputDir={outputDir}
            folderMode={folderMode}
            prefix={namePrefix}
            suffix={nameSuffix}
            onPrefix={(v) => {
              setNamePrefix(v);
              update({ diarize_name_prefix: v });
            }}
            onSuffix={(v) => {
              setNameSuffix(v);
              update({ diarize_name_suffix: v });
            }}
            onPick={onPickOutputFolder}
            onOpen={onOpenOutput}
            onSetFolderMode={onSetOutputFolderMode}
          />
        </div>

        <div className="transcribe-divider" aria-hidden="true" />

        {/* ── Right: drop area, queue and the same footer as the file tab ── */}
        <div className="transcribe-pane transcribe-pane-right">
          <div
            className={`dropzone${dragOver ? " drag-over" : ""}`}
            onClick={onPickFiles}
          >
            <div className="dropzone-icon">
              <svg viewBox="0 0 24 24" width="36" height="36" fill="none" stroke="currentColor" strokeWidth="1.5">
                <path d="M12 16V4m0 0l-4 4m4-4l4 4" />
                <path d="M4 17v2a2 2 0 002 2h12a2 2 0 002-2v-2" />
              </svg>
            </div>
            <div className="dropzone-title">{t("dropzoneTitle")}</div>
            <div className="dropzone-hint">{t("dropzoneHint")}</div>
          </div>

          <div className="transcribe-btn-row transcribe-drop-actions">
            <button className="btn" onClick={onPickFiles}>{t("pickFiles")}</button>
            <button className="btn" onClick={onPickFolder}>{t("pickInputFolder")}</button>
            <button
              className="btn url-import-btn"
              title={t("urlDialogHint")}
              onClick={() => setUrlDialogOpen(true)}
            >
              <UrlLinkIcon />
              {t("pickUrl")}
            </button>
          </div>
          <UrlImportDialog
            open={urlDialogOpen}
            t={t}
            limitGb={s.url_download_limit_gb}
            onClose={() => setUrlDialogOpen(false)}
            onDone={handleUrlDownloaded}
          />

          {files.length > 0 && (
            <div className="transcribe-queue">
              <div className="transcribe-queue-header">
                <span>{totalCount} файл(ов)</span>
                {queuedCount > 0 && <span className="transcribe-queued">{queuedCount} в очереди</span>}
                {doneCount > 0 && <span className="transcribe-done">{doneCount} готово</span>}
                {errorCount > 0 && <span className="transcribe-error">{errorCount} ошибок</span>}
                <button
                  className="btn small danger transcribe-clear-queue"
                  onClick={onClearAll}
                  disabled={running || files.length === 0}
                >
                  {t("clearQueue")}
                </button>
              </div>
              {files.map((f, i) => (
                <div className={`transcribe-file ${f.status}`} key={f.id || f.path}>
                  <div className="transcribe-file-top">
                    <div className="file-tools-left">
                      <FileNameEditor
                        name={f.name}
                        outputName={f.outputName}
                        disabled={running}
                        renameLabel={t("renameFile")}
                        onCommit={(v) =>
                          diarizeStore.patchFile(f.id || f.name, {
                            outputName: v,
                            nameManuallyEdited: true,
                          })
                        }
                      />
                    </div>
                    <div className="file-tools-right">
                      {f.status === "done" && f.output && (
                        <>
                          <button
                            className="icon-btn file-open"
                            title={t("openResultFile")}
                            aria-label={t("openResultFile")}
                            onClick={() => onOpenResult(f.output!)}
                          >
                            <ExternalLinkIcon />
                          </button>
                          <button
                            className="icon-btn file-open"
                            title={t("openFile")}
                            aria-label={t("openFile")}
                            onClick={() => onOpenFile(f.output!)}
                          >
                            <FolderOpenIcon />
                          </button>
                        </>
                      )}
                      {f.status === "transcribing" ? (
                        <button
                          className="icon-btn cancel danger"
                          title={t("cancelFile")}
                          onClick={() => onCancelFile(f)}
                        >
                          <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5">
                            <path d="M4 4l8 8M12 4l-8 8" />
                          </svg>
                        </button>
                      ) : (
                        <>
                          {/*
                            ВНИМАНИЕ: кнопка «Заново» в «По голосам» по умолчанию
                            скрыта. Код обработчика и сама кнопка сохранены —
                            включаются переключателем в «Дополнительно».
                            When enabled, it still appears only for done/error rows.
                          */}
                          {s.diarize_show_retry && (f.status === "done" || f.status === "error") && (
                            <button
                              className="icon-btn"
                              title={t("retry")}
                              disabled={running}
                              onClick={() => onRetryFile(f)}
                            >
                              <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5">
                                <path d="M2.5 8a5.5 5.5 0 019.4-3.8M13.5 8a5.5 5.5 0 01-9.4 3.8" />
                                <path d="M12 1v3.5h-3.5M4 15v-3.5h3.5" />
                              </svg>
                            </button>
                          )}
                          <button
                            className="icon-btn danger"
                            onClick={() => onRemoveFile(i)}
                            disabled={running && f.status !== "done" && f.status !== "error"}
                            title={t("removeFromQueue")}
                          >
                            <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.5">
                              <path d="M3 3l10 10M13 3L3 13" />
                            </svg>
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                  <div className="transcribe-file-actions">
                    {f.status === "transcribing" && (
                      <div className="file-progress-ind">
                        <div className="file-progress-ind-fill" />
                      </div>
                    )}
                  </div>
                  <FileInfoRow>
                    {f.status === "queued" && <span className="badge">{t("fileQueued")}</span>}
                    {f.status === "transcribing" && (
                      <span className="badge loading">{t("fileTranscribing")}</span>
                    )}
                    {f.status === "done" && (
                      <>
                        {f.asr_s != null && <span className="badge">{t("asrTime")}: {formatMs(Math.round(f.asr_s * 1000))}</span>}
                        {f.model && <span className="badge">{modelPretty(f.model)}</span>}
                        {f.diarModel && <span className="badge">{voiceLabel(t, f.diarModel)}</span>}
                        {f.chars != null && <span className="badge">{f.chars} {t("fileChars")}</span>}
                        {f.language && <span className="badge">{f.language}</span>}
                        {f.speakers != null && <span className="badge">{f.speakers} {t("fileVoices")}</span>}
                        {f.translate_to && (
                          <span className="badge">
                            {t("fileTranslatedTo")}: {f.translate_to}
                            {f.translate_s != null ? ` • ${formatMs(Math.round(f.translate_s * 1000))}` : ""}
                          </span>
                        )}
                      </>
                    )}
                    {f.status === "error" && (() => {
                      const msg = f.error === "Cancelled" ? t("cancelledByUser") : f.error;
                      return <span className="badge error" title={msg}>{t("fileError")}: {msg}</span>;
                    })()}
                  </FileInfoRow>
                </div>
              ))}
            </div>
          )}

          {files.length === 0 && !dragOver && (
            <div className="empty">{t("noFiles")}</div>
          )}
        </div>
      </div>

      {/* ── Same bottom progress bar and Start/Cancel as the file tab ── */}
      {(() => {
        const active = files.find((f) => f.status === "transcribing");
        const doneN = files.filter((f) => f.status === "done" || f.status === "error").length;
        const totalN = files.length;
        const elapsed = running && diarizeStore.batchStartedAt
          ? Math.max(0, (Date.now() - diarizeStore.batchStartedAt) / 1000)
          : 0;
        const idx = active ? files.findIndex((f) => f === active) + 1 : Math.min(doneN + 1, totalN);
        const actFrac = active ? 0.35 : 0;
        const pct = totalN > 0 ? ((doneN + actFrac) / totalN) * 100 : 0;
        // Same estimate as the file tab. Diarization has no streaming position,
        // so the active file contributes a fixed 35% until its `done` event.
        // Durations arrive with the `transcribing` event from the WAV we already
        // converted — no ffprobe call and no extra GPU work.
        let knownSecs = 0;
        let doneSecs = 0;
        for (const f of files) {
          if (f === active && f.duration) {
            knownSecs += f.duration;
            doneSecs += f.duration * 0.35;
          } else if (f.status === "done" || f.status === "error") {
            const dur = f.duration ?? 0;
            knownSecs += dur;
            doneSecs += dur;
          }
        }
        const rate = elapsed > 0 ? doneSecs / elapsed : 0;
        const eta = knownSecs > 0 && rate > 0 && doneSecs / knownSecs >= 0.02 && doneSecs < knownSecs
          ? (knownSecs - doneSecs) / rate
          : 0;
        const segments = running && totalN > 0
          ? [
              `${t("progressFile")} ${idx}/${totalN}`,
              `${t("progressPercent")} ${pct.toFixed(0)}%`,
              `${t("progressElapsedEta")} ${formatTime(elapsed)}/${eta > 0 ? `~${formatTime(eta)}` : "—"}`,
            ]
          : [];
        return (
          <div className={"transcribe-progress-row" + (running ? "" : " idle")}>
            <div className="transcribe-progress-container">
              <div className="transcribe-progress-track">
                {running && <div className="transcribe-progress-fill" style={{ width: `${Math.min(100, pct)}%` }} />}
              </div>
              <div className="transcribe-progress-text">
                {segments.length > 0
                  ? segments.map((seg, i) => (
                      <span key={i} className="transcribe-progress-seg">{seg}</span>
                    ))
                  : files.length === 0 ? t("noFiles") : t("transcribeReady")}
              </div>
            </div>
            <button
              className={`btn ${running ? "danger" : "primary"} transcribe-start-btn`}
              disabled={!running && !canStart}
              onClick={() => (running ? onCancel() : void onStart())}
            >
              {running ? t("cancelTranscription") : t("startTranscription")}
            </button>
          </div>
        );
      })()}
    </div>
  );
}
