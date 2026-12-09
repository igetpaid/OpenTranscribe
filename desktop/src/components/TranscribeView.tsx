import { useEffect, useState, useRef, useCallback, useSyncExternalStore } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { T } from "../i18n";
import type { UiState } from "../App";
import { TRANSLATE_LANGS } from "../langs";
import { ASR_LANGS } from "../asrlangs";
import { DropSelect } from "./DropSelect";
import { OutputSection } from "./OutputSection";
import { FileNameEditor } from "./FileNameEditor";
import { FileInfoRow } from "./FileInfoRow";
import { FolderOpenIcon } from "./FolderOpenIcon";
import { ExternalLinkIcon } from "./ExternalLinkIcon";
import { UrlLinkIcon } from "./UrlLinkIcon";
import { UrlImportDialog, type UrlDownloadResult } from "./UrlImportDialog";
import { fileKey, nameFromUrl, nextFileId, runStore, type TFile } from "../transcribeStore";
import { claimNames, wantedName, templatedStem, type NameContext } from "../outputNames";
import {
  askIncludeNested,
  cancelTranscription,
  cancelFileTranscription,
  cleanupEmptyOutputs,
  expandDropPaths,
  formatMs,
  listModels,
  modelPretty,
  openInExplorer,
  openResultFile,
  pickAudioFiles,
  pickInputFolderDir,
  pickOutputFolder,
  previewOutputNames,
  setSettings,
  transcribeFiles,
} from "../api";

interface Props {
  ui: UiState;
  t: T;
  /** Only the visible file tab reacts to global drag-and-drop events. */
  active?: boolean;
}

type FileEntry = TFile;

type Format = "txt" | "md" | "srt" | "vtt";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(0)} MB`;
}


export function TranscribeView({ ui, t, active = false }: Props) {
  const s = ui.settings;
  // Drag-drop handlers are registered once; always read the newest settings
  // through a ref so the lock state can never be stale in those callbacks.
  const uiRef = useRef(ui);
  uiRef.current = ui;
  const activeRef = useRef(active);
  activeRef.current = active;
  // The queue lives in an App-level store; this view just re-renders on change.
  useSyncExternalStore(runStore.subscribe, () => runStore.version);
  const files = runStore.files;
  const running = runStore.running;
  const progress = runStore.progress;
  const outputDir = runStore.outputDir;

  // While a batch runs, repaint every second so the client-clock elapsed time
  // in the bottom bar keeps ticking even if no progress events arrive for a
  // while (long-file start: model reload / VAD pre-roll can stall the engine's
  // heartbeat thread).
  const [, setTick] = useState(0);
  useEffect(() => {
    if (!running) return;
    const id = window.setInterval(() => setTick((t) => t + 1), 1000);
    return () => window.clearInterval(id);
  }, [running]);

  const [models, setModels] = useState<string[]>([]);
  const [selectedModel, setSelectedModel] = useState(s.transcribe_model || s.model);
  const [format, setFormat] = useState<Format>((s.transcribe_format as Format) || "txt");
  const [language, setLanguage] = useState(s.transcribe_language === "auto" ? "" : s.transcribe_language);
  const [translateOn, setTranslateOn] = useState(s.transcribe_translate);
  const [translateTo, setTranslateTo] = useState(s.transcribe_translate_to || "en");
  const [keepOriginal, setKeepOriginal] = useState(s.transcribe_keep_original);
  const [keepTempWav, setKeepTempWav] = useState(s.transcribe_keep_temp_wav);
  const [mergeOn, setMergeOn] = useState(s.transcribe_merge);
  const [mergeFilenames, setMergeFilenames] = useState(s.transcribe_merge_filenames);
  const [mergeKeepSeparate, setMergeKeepSeparate] = useState(s.transcribe_merge_keep_separate);
  const [dragOver, setDragOver] = useState(false);
  const [urlDialogOpen, setUrlDialogOpen] = useState(false);
  // Local mirror of the saving mode: the checkbox must take effect at once,
  // before the settings write round-trip finishes.
  const [folderMode, setFolderMode] = useState(s.transcribe_output_locked);
  useEffect(() => setFolderMode(s.transcribe_output_locked), [s.transcribe_output_locked]);
  // Left panel: «Дополнительно» / «Перевод» remember their last position.
  const [additionalOpen, setAdditionalOpen] = useState(s.transcribe_additional_open);
  const [translateOpen, setTranslateOpen] = useState(s.transcribe_translate_open);
  const [namePrefix, setNamePrefix] = useState(s.transcribe_name_prefix || "");
  const [nameSuffix, setNameSuffix] = useState(s.transcribe_name_suffix || "");
  // The drag-drop listener is registered once. Read the whole form through a
  // ref so a typed prefix, changed model or toggled folder is never lost in a
  // stale closure from the first render.
  const formRef = useRef({ selectedModel, format, language, namePrefix, nameSuffix, folderMode });
  formRef.current = { selectedModel, format, language, namePrefix, nameSuffix, folderMode };
  const unlistenRef = useRef<(() => void) | null>(null);

  // Persist any selection change back into settings.json so it survives
  // navigation and app restarts. Nothing resets by itself.
  const update = (patch: Partial<typeof s>) => {
    setSettings({ ...uiRef.current.settings, ...patch }).catch(() => {});
  };

  // The settings arrive asynchronously — adopt the saved section positions.
  useEffect(() => {
    setAdditionalOpen(s.transcribe_additional_open);
    setTranslateOpen(s.transcribe_translate_open);
  }, [s.transcribe_additional_open, s.transcribe_translate_open]);

  const toggleAdditional = () => {
    const next = !additionalOpen;
    setAdditionalOpen(next);
    update({ transcribe_additional_open: next });
  };

  const toggleTranslate = () => {
    const next = !translateOpen;
    setTranslateOpen(next);
    update({ transcribe_translate_open: next });
  };

  // Adopt the persisted transcribe settings when they arrive from the backend
  // (they load asynchronously after the view mounts). Without this the saved
  // model/language/format/etc. are ignored on app start (the "nothing is
  // saved" bug) — the panel in Settings decides whether they should keep.
  useEffect(() => {
    const vm = s.transcribe_model || s.model;
    setSelectedModel((cur) => (cur === vm ? cur : vm));
    const fmt = (s.transcribe_format as Format) || "txt";
    setFormat((cur) => (cur === fmt ? cur : fmt));
    const lng = s.transcribe_language === "auto" ? "" : s.transcribe_language;
    setLanguage((cur) => (cur === lng ? cur : lng));
    setTranslateOn((cur) => (cur === s.transcribe_translate ? cur : s.transcribe_translate));
    const tl = s.transcribe_translate_to || "en";
    setTranslateTo((cur) => (cur === tl ? cur : tl));
    setKeepOriginal((cur) => (cur === s.transcribe_keep_original ? cur : s.transcribe_keep_original));
    setKeepTempWav((cur) => (cur === s.transcribe_keep_temp_wav ? cur : s.transcribe_keep_temp_wav));
    setMergeOn((cur) => (cur === s.transcribe_merge ? cur : s.transcribe_merge));
    setMergeFilenames((cur) => (cur === s.transcribe_merge_filenames ? cur : s.transcribe_merge_filenames));
    setMergeKeepSeparate((cur) => (cur === s.transcribe_merge_keep_separate ? cur : s.transcribe_merge_keep_separate));
    setNamePrefix((cur) => (cur === s.transcribe_name_prefix ? cur : s.transcribe_name_prefix || ""));
    setNameSuffix((cur) => (cur === s.transcribe_name_suffix ? cur : s.transcribe_name_suffix || ""));
  }, [
    s.transcribe_model,
    s.model,
    s.transcribe_format,
    s.transcribe_language,
    s.transcribe_translate,
    s.transcribe_translate_to,
    s.transcribe_keep_original,
    s.transcribe_keep_temp_wav,
    s.transcribe_merge,
    s.transcribe_merge_filenames,
    s.transcribe_merge_keep_separate,
    s.transcribe_name_prefix,
    s.transcribe_name_suffix,
  ]);

  // A saved output folder is restored only when the lock is on. In
  // «Сохранять рядом с исходниками» mode the folder follows the queue.
  useEffect(() => {
    if (!runStore.outputDir && folderMode && s.transcribe_output_dir) {
      runStore.setOutputDir(s.transcribe_output_dir);
    }
  }, [s.transcribe_output_dir, folderMode]);

  const setOutputDirAndSave = (d: string) => {
    runStore.setOutputDir(d);
    // Never persist an unlocked folder — that is exactly the stale path the
    // lock is meant to prevent.
    if (folderMode) update({ transcribe_output_dir: d });
  };

  const folderOf = (path: string) => path.replace(/[\\/][^\\/]+$/, "");

  /** Folder results will actually be written to for the given paths. */
  const effectiveOutputDir = (paths: string[]) => {
    if (folderMode) return runStore.outputDir || s.transcribe_output_dir || "";
    return paths.length > 0 ? folderOf(paths[0]) : "";
  };

  // «Сохранять в...» keeps the folder (old lock); «Рядом с исходниками»
  // forgets it so the queued files decide where results go.
  const onSetOutputFolderMode = (enabled: boolean) => {
    setFolderMode(enabled);
    if (!enabled) {
      const paths = runStore.files.map((f) => f.path);
      runStore.setOutputDir(paths.length > 0 ? folderOf(paths[0]) : "");
    }
    update({
      transcribe_output_locked: enabled,
      transcribe_output_dir: enabled ? runStore.outputDir : "",
    });
  };

  useEffect(() => {
    listModels().then(setModels).catch(() => {});
  }, []);

  // Tauri native drag-and-drop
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
      const newEntries: FileEntry[] = paths.map((p, i) => {
        const name = p.split(/[\\/]/).pop() || p;
        return {
          id: nextFileId(),
          path: p,
          name,
          status: "queued" as const,
          // Always a real result name (`test.txt` / `test_2.txt`) so the row can
          // show the original name → the name that will actually be written.
          outputName: displayNames[i] || name,
          outputClaimed: false,
        };
      });
      runStore.setFiles([...newEntries, ...runStore.files]);
    },
    [],
  );

  const addFromPaths = async (paths: string[]) => {
    // Same flow for drag&drop and the "Выбрать папку" button: expand paths into
    // media files; if nested folders exist, ask whether to include them too.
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
    // A finished row is kept only as history: it must not block dropping the
    // same source again with different recognition settings.
    const existing = new Set(
      runStore.files.filter((f) => f.status !== "done").map((f) => f.path),
    );
    const fresh = list.filter((p) => !existing.has(p));

    // Output dir follows the dropped file unless it is pinned. Resolve the
    // target dir BEFORE the preview so the suffix is checked in the folder the
    // result will actually land in. Every value comes from the live ref — the
    // drop callback was created on the first render, before settings arrived.
    const form = formRef.current;
    const settings = uiRef.current.settings;
    const locked = form.folderMode;
    const targetDir = locked
      ? runStore.outputDir || settings.transcribe_output_dir || ""
      : paths[0]?.replace(/[\\/][^\\/]+$/, "") || "";
    const fmt = (settings.transcribe_format as Format) || "txt";
    const nameCtx: NameContext = {
      md: form.selectedModel,
      vm: "",
      language: form.language,
      prefix: form.namePrefix,
      suffix: form.nameSuffix,
    };
    // Prefix/suffix are applied BEFORE the collision preview so the row shows
    // the real name (`%date%_%md%_file.txt`) and `_2` accounts for it.
    const desired = fresh.map((p) => templatedStem(p.split(/[\\/]/).pop() || p, nameCtx));
    let displayNames: string[] = [];
    if (targetDir && fresh.length > 0) {
      try {
        displayNames = await previewOutputNames(
          targetDir,
          fresh,
          fmt,
          runStore.files.map((f) => f.outputName || f.name),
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

  // Downloaded links become ordinary local files. Failed links become ordinary
  // error rows in the same queue — no separate URL entity survives.
  const handleUrlDownloaded = (result: UrlDownloadResult) => {
    setUrlDialogOpen(false);
    const form = formRef.current;
    const fmt = (uiRef.current.settings.transcribe_format as Format) || "txt";
    const ctx: NameContext = {
      md: form.selectedModel,
      vm: "",
      language: form.language,
      prefix: form.namePrefix,
      suffix: form.nameSuffix,
    };
    const filesAdded: FileEntry[] = result.files.map((media) => ({
      id: nextFileId(),
      path: media.path,
      name: media.name,
      outputName: `${templatedStem(media.name, ctx)}.${fmt}`,
      outputClaimed: false,
      status: "queued",
    }));
    const errorRows: FileEntry[] = result.errors.map(({ url, error }) => ({
      id: nextFileId(),
      path: url,
      name: nameFromUrl(url),
      outputName: nameFromUrl(url),
      status: "error",
      error: t("urlDownloadError", { error }),
    }));
    if (filesAdded.length > 0 || errorRows.length > 0) {
      runStore.setFiles([...filesAdded, ...errorRows, ...runStore.files]);
      if (!folderMode && result.files.length > 0) {
        setOutputDirAndSave(result.files[0].dir);
      }
    }
    if (result.autoStart && filesAdded.length > 0) {
      void onStart(filesAdded);
    }
  };

  // Live templates: whenever a prefix/suffix (or the model/language behind
  // %md%/%lang%) changes, recompute every row that has not been claimed on
  // disk yet. Zero-byte placeholders already exist for claimed rows, so those
  // must keep their name. Debounced so typing stays smooth.
  useEffect(() => {
    const timer = window.setTimeout(() => {
      const settings = uiRef.current.settings;
      const form = formRef.current;
      const targets = runStore.files.filter(
        (f) => f.status === "queued" && !f.outputClaimed && !f.nameManuallyEdited,
      );
      if (targets.length === 0) return;
      const fmt = (settings.transcribe_format as Format) || "txt";
      const ctx: NameContext = {
        md: form.selectedModel,
        vm: "",
        language: form.language,
        prefix: form.namePrefix,
        suffix: form.nameSuffix,
      };
      const desired = targets.map((f) => templatedStem(f.name, ctx));
      const dir = form.folderMode
        ? runStore.outputDir || settings.transcribe_output_dir || ""
        : targets[0].path.replace(/[\\/][^\\/]+$/, "");
      if (!dir) return;
      const targetPaths = new Set(targets.map((f) => f.path));
      const seed = runStore.files
        .filter((f) => !targetPaths.has(f.path))
        .map((f) => f.outputName || f.name);
      previewOutputNames(dir, targets.map((f) => f.path), fmt, seed, desired)
        .then((names) => {
          names.forEach((n, i) =>
            runStore.patchFile(targets[i].id || targets[i].name, { outputName: n }),
          );
        })
        .catch(() => {
          desired.forEach((stem, i) =>
            runStore.patchFile(targets[i].id || targets[i].name, { outputName: `${stem}.${fmt}` }),
          );
        });
    }, 120);
    return () => window.clearTimeout(timer);
  }, [
    namePrefix, nameSuffix, selectedModel, language, format, folderMode,
    s.transcribe_output_dir,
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
    runStore.setFiles(runStore.files.filter((_, i) => i !== idx));
  };

  const onClearAll = () => {
    if (!running) {
      runStore.setFiles([]);
      runStore.setMergedFile(null);
    }
  };

  const onStart = async (overrideFiles?: FileEntry[]) => {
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
    runStore.setOutputDir(dir);
    // Claim the names NOW: an empty placeholder appears on disk immediately,
    // so the other tab sees the name as taken even before this batch finishes.
    const claimed = await claimNames(
      dir,
      pending.map((f) => wantedName(f.outputName, f.name, format)),
    );
    claimed.forEach((name, i) =>
      runStore.patchFile(pending[i].id || pending[i].name, {
        outputName: name,
        outputClaimed: true,
      }),
    );
    // Remember which model each queued file starts with (per-file retry needs it).
    pending.forEach((f) => {
      runStore.patchFile(f.id || f.name, { model: selectedModel });
    });
    const params = {
      outputDir: dir,
      model: selectedModel,
      format,
      language,
      translate: translateOn,
      translateTo: translateOn ? translateTo : undefined,
      keepOriginal: translateOn && keepOriginal,
      keepTempWav,
      merge: mergeOn,
      mergeFilenames,
      mergeKeepSeparate,
      outputNames: claimed,
    };
    runStore.setMergedFile(null);
    runStore.setBatch(params);
    runStore.setRunning(true);
    await transcribeFiles(pendingPaths, dir, selectedModel, format, {
      language: language || undefined,
      translate: translateOn,
      translateTo: translateOn ? translateTo : undefined,
      keepOriginal: translateOn && keepOriginal,
      keepTempWav,
      merge: mergeOn,
      mergeFilenames,
      mergeKeepSeparate,
      outputNames: claimed,
    });
  };

  // Re-run one finished/failed file (optionally on a different model), like the
  // retry in History. Keeps the same queue entry and output folder.
  const onRetryFile = async (f: FileEntry) => {
    if (running) return;
    const dir = effectiveOutputDir([f.path]);
    if (!dir) return;
    runStore.setOutputDir(dir);
    const claimed = await claimNames(dir, [wantedName(f.outputName, f.name, format)]);
    const name = claimed[0];
    const model = selectedModel;
    runStore.patchFile(f.id || f.name, {
      outputName: name,
      outputClaimed: true,
      status: "queued",
      model,
      error: undefined,
      output: undefined,
      chars: undefined,
      language: undefined,
      duration: undefined,
      asr_s: undefined,
      translate_to: undefined,
      translate_s: undefined,
    });
    await transcribeFiles([f.path], dir, model, format, {
      language: language || undefined,
      translate: translateOn,
      translateTo: translateOn ? translateTo : undefined,
      keepOriginal: translateOn && keepOriginal,
      keepTempWav,
      outputNames: [name],
    }).catch((e: unknown) => {
      runStore.patchFile(f.id || f.name, { status: "error", error: String(e) });
    });
  };

  const onOpenOutput = () => {
    if (outputDir) {
      openInExplorer(outputDir).catch(() => {});
    }
  };

  const onOpenFile = (filePath: string) => {
    openInExplorer(filePath).catch(() => {});
  };

  const onOpenResult = (filePath: string) => {
    openResultFile(filePath).catch(() => {});
  };

  /** Placeholders created at claim time and still empty after a cancel. */
  const cleanupOutputs = (items: TFile[]) => {
    const claimed = items.filter((f) => f.outputClaimed);
    if (claimed.length === 0) return;
    const dir = effectiveOutputDir(claimed.map((f) => f.path));
    if (!dir) return;
    const base = dir.replace(/[\\/]+$/, "");
    const paths = claimed.map(
      (f) => `${base}\\${wantedName(f.outputName, f.name, format)}`,
    );
    // Give the engine a moment to honour the cancel signal; a real result that
    // was already written is non-empty and will be kept by the Rust command.
    window.setTimeout(() => cleanupEmptyOutputs(paths).catch(() => {}), 400);
  };

  const onCancel = () => {
    const cancelled = files.filter((f) => f.status !== "done" && f.status !== "error");
    cancelTranscription().catch(() => {});
    cleanupOutputs(cancelled);
    // The placeholder is gone, so the name is free again: let live templates
    // retimestamp/retemplate the row instead of freezing the cancelled name.
    cancelled.forEach((f) =>
      runStore.patchFile(f.id || f.name, { outputClaimed: false }),
    );
  };

  const onCancelFile = (f: TFile) => {
    // The engine's per-file cancel signal stops the whole batch, so every
    // still-pending placeholder in this batch must be released, not just `f`.
    const cancelled = files.filter((x) => x.status !== "done" && x.status !== "error");
    cancelFileTranscription(fileKey(f)).catch(() => {});
    cleanupOutputs(cancelled);
    cancelled.forEach((x) =>
      runStore.patchFile(x.id || x.name, { outputClaimed: false }),
    );
  };

  const formatTime = (seconds: number): string => {
    const h = Math.floor(seconds / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const s = Math.floor(seconds % 60);
    if (h > 0) return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
    return `${m}:${String(s).padStart(2, "0")}`;
  };

  const doneCount = files.filter((f) => f.status === "done").length;
  const errorCount = files.filter((f) => f.status === "error").length;
  const totalCount = files.length;
  const queuedCount = files.filter((f) => f.status === "queued").length;
  const canStart = queuedCount > 0 && !!outputDir && !running;

  return (
    <div className="transcribe-view">
      <div className="transcribe-split">

        {/* ── Left: settings ── */}
        <div className="transcribe-pane transcribe-pane-left">

          {/* ── Parameters section ── */}
          <div className="transcribe-section">
            <div className="transcribe-section-title">{t("transcribeParams")}</div>
            <div className="transcribe-section-body">
              <div className="field transcribe-field">
                <label>{t("model")}</label>
                <DropSelect
                  value={selectedModel}
                  options={(models.length ? models : [selectedModel]).map((m) => ({ value: m, label: modelPretty(m) }))}
                  onChange={(v) => {
                    setSelectedModel(v);
                    update({ transcribe_model: v });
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
                    update({ transcribe_format: v });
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
                    update({ transcribe_language: v });
                  }}
                />
              </div>
            </div>
          </div>

          {/* ── Additional section (collapsible) ── */}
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
                <div className="check-row">
                  <input
                    type="checkbox"
                    checked={keepTempWav}
                    onChange={(e) => {
                      setKeepTempWav(e.target.checked);
                      update({ transcribe_keep_temp_wav: e.target.checked });
                    }}
                  />
                  <span className="check-label">{t("keepTempWav")}</span>
                </div>
                <div className="check-row">
                  <input
                    type="checkbox"
                    checked={mergeOn}
                    onChange={(e) => {
                      setMergeOn(e.target.checked);
                      update({ transcribe_merge: e.target.checked });
                    }}
                  />
                  <span className="check-label">{t("mergeFiles")}</span>
                </div>
                <div className={"check-row transcribe-subcheck" + (!mergeOn ? " disabled" : "")}>
                  <input
                    type="checkbox"
                    disabled={!mergeOn}
                    checked={mergeFilenames}
                    onChange={(e) => {
                      setMergeFilenames(e.target.checked);
                      update({ transcribe_merge_filenames: e.target.checked });
                    }}
                  />
                  <span className="check-label">{t("mergeFilenames")}</span>
                </div>
                <div className={"check-row transcribe-subcheck" + (!mergeOn ? " disabled" : "")}>
                  <input
                    type="checkbox"
                    disabled={!mergeOn}
                    checked={mergeKeepSeparate}
                    onChange={(e) => {
                      setMergeKeepSeparate(e.target.checked);
                      update({ transcribe_merge_keep_separate: e.target.checked });
                    }}
                  />
                  <span className="check-label">{t("mergeKeepSeparate")}</span>
                </div>
              </div>
            )}
          </div>

          {/* ── Translation section (collapsible) ── */}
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
                      update({ transcribe_translate: e.target.checked });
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
                      update({ transcribe_translate_to: v });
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
                      update({ transcribe_keep_original: e.target.checked });
                    }}
                  />
                  <span className="check-label">{t("keepOriginal")}</span>
                </div>
              </div>
            )}
          </div>

          {/* ── Output section (shared with «По голосам») ── */}
          <OutputSection
            t={t}
            outputDir={outputDir}
            folderMode={folderMode}
            prefix={namePrefix}
            suffix={nameSuffix}
            onPrefix={(v) => {
              setNamePrefix(v);
              update({ transcribe_name_prefix: v });
            }}
            onSuffix={(v) => {
              setNameSuffix(v);
              update({ transcribe_name_suffix: v });
            }}
            onPick={onPickOutputFolder}
            onOpen={onOpenOutput}
            onSetFolderMode={onSetOutputFolderMode}
          />
        </div>

        {/* Divider — a single line, no draggable handle. */}
        <div className="transcribe-divider" aria-hidden="true" />

        {/* ── Right: drop area + file queue ── */}
        <div className="transcribe-pane transcribe-pane-right">

          {/* Drop zone */}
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

          {/* ── File queue ── */}
          {files.length > 0 && (
            <div className="transcribe-queue">
              <div className="transcribe-queue-header">
                <span>{totalCount} файл(ов)</span>
                {queuedCount > 0 && <span className="transcribe-queued">{queuedCount} в очереди</span>}
                {doneCount > 0 && <span className="transcribe-done">{doneCount} готово</span>}
                {errorCount > 0 && <span className="transcribe-error">{errorCount} ошибок</span>}
                {runStore.mergedFile && (
                  <>
                    <span className="badge ok transcribe-merged-name">
                      {t("mergedFile")} {runStore.mergedFile.name}
                    </span>
                    <button className="btn small" onClick={() => onOpenFile(runStore.mergedFile!.path)}>
                      {t("openFile")}
                    </button>
                  </>
                )}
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
                          runStore.patchFile(f.id || f.name, {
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
                      <DropSelect
                        value={selectedModel}
                        disabled={running}
                        options={(models.length ? models : [selectedModel]).map((m) => ({ value: m, label: modelPretty(m) }))}
                        onChange={(v) => {
                          setSelectedModel(v);
                          update({ transcribe_model: v });
                        }}
                      />
                      {f.status === "loading_model" || f.status === "converting" || f.status === "transcribing" || f.status === "translating" || f.status === "fallback" ? (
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
                          {/* No retry while a file is merely queued — there is
                              nothing to retry yet. */}
                          {(f.status === "done" || f.status === "error") && (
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
                    {(f.status === "loading_model" || f.status === "converting" || f.status === "translating" || f.status === "fallback") && (
                      <div className="file-progress-ind">
                        <div className="file-progress-ind-fill" />
                      </div>
                    )}
                  </div>
                  <FileInfoRow>
                    {f.status === "queued" && <span className="badge">{t("fileQueued")}</span>}
                    {f.status === "loading_model" && (() => {
                      const pi = progress[fileKey(f)];
                      return (
                        <>
                          <span className="badge loading">
                            {t("fileLoadingModel")}
                            {pi && pi.elapsed_s > 0 ? ` • ${pi.elapsed_s.toFixed(0)}с` : ""}
                            {pi?.model ? ` • ${modelPretty(pi.model)}` : ""}
                          </span>
                          {pi?.device && <span className="badge">{pi.device}{pi.compute ? ` / ${pi.compute}` : ""}</span>}
                        </>
                      );
                    })()}
                    {f.status === "converting" && (() => {
                      const pi = progress[fileKey(f)];
                      return (
                        <span className="badge loading">
                          {t("fileConverting")}
                          {pi && pi.elapsed_s > 0 ? ` • ${pi.elapsed_s.toFixed(0)}с` : ""}
                        </span>
                      );
                    })()}
                    {f.status === "transcribing" && (() => {
                      const pi = progress[fileKey(f)];
                      if (pi && pi.duration_s > 0) {
                        const pos = Math.min(pi.position_s ?? 0, pi.duration_s);
                        const fileEta = pos > 0
                          ? (((pi.duration_s - pos) / pos) * pi.elapsed_s)
                          : 0;
                        const showEta = fileEta > 0 && (pos / pi.duration_s) >= 0.02;
                        return <span className="badge loading">{pi.percent.toFixed(1)}% • {pi.elapsed_s.toFixed(0)}с{showEta ? ` • ~${formatTime(fileEta)}` : ""}</span>;
                      }
                      return (
                        <span className="badge loading">
                          {t("fileTranscribing")}
                          {pi && pi.elapsed_s > 0 ? ` • ${pi.elapsed_s.toFixed(0)}с` : ""}
                        </span>
                      );
                    })()}
                    {f.status === "translating" && (() => {
                      const pi = progress[fileKey(f)];
                      return (
                        <span className="badge loading">
                          {t("fileTranslating")}
                          {pi && pi.elapsed_s > 0 ? ` • ${pi.elapsed_s.toFixed(0)}с` : ""}
                        </span>
                      );
                    })()}
                    {f.status === "done" && (
                      <>
                        {f.asr_s != null && <span className="badge">{t("asrTime")}: {formatMs(Math.round(f.asr_s * 1000))}</span>}
                        {f.model && <span className="badge">{modelPretty(f.model)}</span>}
                        {f.chars != null && <span className="badge">{f.chars} {t("fileChars")}</span>}
                        {f.language && <span className="badge">{f.language}</span>}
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

          {/* Empty state */}
          {files.length === 0 && !dragOver && (
            <div className="empty">{t("noFiles")}</div>
          )}
        </div>
      </div>

      {/* ── Unified progress bar: flex footer, ALWAYS at the very bottom ── */}
      {(() => {
        let kind: "idle" | "determinate" | "indeterminate" = "idle";
        let text = files.length === 0 ? t("noFiles") : t("transcribeReady");
        let pct = 0;
        const segments: string[] = [];
        if (running) {
          if (ui.modelProgress.active && ui.modelProgress.percent < 100) {
            const mp = ui.modelProgress;
            kind = "determinate";
            pct = mp.percent;
            text = `${t("modelDownloading")} ${mp.percent}% (${formatBytes(mp.downloaded)} / ${formatBytes(mp.total)})`;
          } else {
            // Batch-wide progress: the bottom bar tracks ALL files together
            // (per-file percent/ETA still shown in each file row).
            const active = files.find((f) => f.status === "transcribing");
            const phased = active ?? files.find((f) =>
              ["loading_model", "converting", "translating", "fallback"].includes(f.status),
            );
            const doneN = files.filter((f) => f.status === "done" || f.status === "error").length;
            const totalN = files.length;
            const elapsed = runStore.batchStartedAt ? Math.max(0, (Date.now() - runStore.batchStartedAt) / 1000) : 0;
            const curFile = active ?? phased ?? (totalN > 0 ? files[Math.min(doneN, totalN - 1)] : undefined);
            const idx = curFile ? files.findIndex((f) => f === curFile) + 1 : totalN;
            const pi = active ? progress[fileKey(active)] : undefined;
            const actFrac = pi && pi.duration_s > 0 ? Math.min(1, Math.max(0, (pi.percent ?? 0) / 100)) : 0;
            const doneFrac = Math.min(totalN, doneN + actFrac);
            const batchPct = totalN > 0 ? (doneFrac / totalN) * 100 : 0;

            let knownSecs = 0;
            let doneSecs = 0;
            for (const f of files) {
              if (f === active && pi) {
                const dur = pi.duration_s > 0 ? pi.duration_s : (f.duration ?? 0);
                knownSecs += dur;
                doneSecs += Math.min(pi.position_s ?? 0, dur);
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

            kind = "determinate";
            pct = batchPct;
            segments.push(
              `${t("progressFile")} ${idx}/${totalN}`,
              `${t("progressPercent")} ${batchPct.toFixed(0)}%`,
              `${t("progressElapsedEta")} ${formatTime(elapsed)}/${eta > 0 ? `~${formatTime(eta)}` : "—"}`,
            );
          }
        }
        return (
          <div className={"transcribe-progress-row" + (running ? "" : " idle")}>
            <div className="transcribe-progress-container">
              <div className="transcribe-progress-track">
                {kind === "determinate" && (
                  <div className="transcribe-progress-fill" style={{ width: `${Math.min(100, pct)}%` }} />
                )}
              </div>
              <div className="transcribe-progress-text">
                {segments.length > 0
                  ? segments.map((s, i) => (
                      <span key={i} className="transcribe-progress-seg">{s}</span>
                    ))
                  : text}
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
