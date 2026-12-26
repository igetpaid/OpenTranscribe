import { invoke } from "@tauri-apps/api/core";
import type { AccelerationPrompt, AppState, HistoryEntry, Settings } from "./types";

export const getState = () => invoke<AppState>("get_state");
export interface SystemInfo {
  gpu_name: string;
  gpu_vendor: string;
  vram_mb: number;
  ram_mb: number;
}
export const getSystemInfo = () => invoke<SystemInfo>("get_system_info");
export const testGroqService = () =>
  invoke<{ ok: boolean; code: number; message: string }>("test_groq_service");

/// Internal ids of the online (Groq) models shown in the model picker.
export const GROQ_TURBO_MODEL = "groq-large-v3-turbo";
export const GROQ_V3_MODEL = "groq-large-v3";

/// Pseudo model ids for the two Nemotron subprograms. They are UI-only —
/// the old Whisper paths receive real Whisper model names.
export const NEO_LIVE_MODEL = "nemotron-live";
export const NEO_DIARIZE_MODEL = "nemotron-diarize";

/// GigaAM-v3 uses a second runtime (transcribe.cpp) and Sortformer v2.1.
export const GIGAAM_ASR_MODEL = "gigaam-v3-e2e-rnnt-Q8_0.gguf";
export const GIGAAM_VOICE_MODEL = "diar_streaming_sortformer_4spk-v2.1-Q8_0.gguf";

export function modelPretty(m: string): string {
  switch (m) {
    case "groq-large-v3-turbo":
    case "groq(online)":
      return "groq-large-v3-turbo (online)";
    case "groq-large-v3":
      return "groq-large-v3 (online)";
    case "gigaam-v3":
      return "GigaAM v3 (Q8_0 GGUF)";
    default:
      return m;
  }
}
export const startRecording = (mode: string, trigger: string) =>
  invoke<void>("start_recording", { mode, trigger });
export const stopRecording = () => invoke<void>("stop_recording");

// ── Live tab ──────────────────────────────────────────────────────────
export const startLive = (mic: string, keepDictation: boolean) =>
  invoke<void>("start_live", { mic, keepDictation });
/// Same old Whisper Live path, but with the model/language picked in the Live
/// tab. The original `start_live` callers keep their unchanged behaviour.
export const startLiveSelected = (
  mic: string,
  keepDictation: boolean,
  model: string,
  language: string,
) =>
  invoke<void>("start_live_selected", { mic, keepDictation, model, language });
export const stopLive = () => invoke<void>("stop_live");
export const clearLiveText = () => invoke<void>("clear_live_text");
export const getLiveState = () => invoke<{ active: boolean; text: string }>("get_live_state");
export const startNeoLive = (mic: string, language: string) =>
  invoke<void>("start_neo_live", { mic, language });
export const stopNeoLive = () => invoke<void>("stop_neo_live");
export interface DownloadedMedia {
  path: string;
  name: string;
  dir: string;
  size: number;
  source: string;
}

/** Download one pasted URL to disk. Called by the URL dialog before queueing. */
export const downloadUrlMedia = (url: string, limitGb: number) =>
  invoke<DownloadedMedia>("download_url_media", { url, limitGb });

export const neoDiarizeFile = (path: string) => invoke<string>("neo_diarize_file", { path });
export const neoDiarizeFiles = (
  files: string[],
  outputDir: string,
  format: string,
  language: string,
  translate: boolean,
  translateTo: string,
  asrModel: string,
  diarModel: string,
  outputNames?: string[],
  keepOriginal?: boolean,
  speakerNames?: string[],
) =>
  invoke<void>("neo_diarize_files", {
    files,
    outputDir,
    format,
    language,
    translate,
    translateTo,
    asrModel,
    diarModel,
    outputNames: outputNames || null,
    keepOriginal: !!keepOriginal,
    speakerNames: speakerNames || null,
  });
export const neoDiarizeFilesWhisper = (
  files: string[],
  outputDir: string,
  format: string,
  language: string,
  translate: boolean,
  translateTo: string,
  asrModel: string,
  diarModel: string,
  outputNames?: string[],
  keepOriginal?: boolean,
  speakerNames?: string[],
) =>
  invoke<void>("neo_diarize_files_whisper", {
    files,
    outputDir,
    format,
    language,
    translate,
    translateTo,
    asrModel,
    diarModel,
    outputNames: outputNames || null,
    keepOriginal: !!keepOriginal,
    speakerNames: speakerNames || null,
  });
export const cancelDiarization = () => invoke<void>("cancel_diarization");
export const cancelDiarizeFile = (file: string) =>
  invoke<void>("cancel_diarize_file", { file });
export const translateText = (text: string, target: string, source = "auto") =>
  invoke<string>("translate_text", { text, target, source });
export const saveTextFile = (path: string, content: string) =>
  invoke<void>("save_text_file", { path, content });
export const startMicMonitor = () => invoke<void>("start_mic_monitor");
export const stopMicMonitor = () => invoke<void>("stop_mic_monitor");
export const setSettings = (settings: Settings) =>
  invoke<void>("set_settings", { settings });
export const setCaptureMode = (active: boolean) =>
  invoke<void>("set_capture_mode", { active });
export const listModels = () => invoke<string[]>("list_models");
export const allModels = () => invoke<string[]>("all_models");
export interface ModuleStatus {
  id: string;
  group: string;
  kind: string;
  title: string;
  purpose: string;
  target: string;
  file: string;
  size: number;
  license: string;
  url: string;
  links: { label: string; url: string }[];
  status: "installed" | "missing" | "external";
  path: string;
  removable: boolean;
}

export const modulesList = () => invoke<ModuleStatus[]>("modules_list");
export const modulesDownload = (id: string) =>
  invoke<{ ok: boolean; id: string; status: string }>("modules_download", { id });
export const modulesVerify = (id: string) =>
  invoke<{ ok: boolean; id: string; status: string; expected?: string; actual?: string }>(
    "modules_verify",
    { id },
  );
export const modulesRemove = (id: string) =>
  invoke<{ ok: boolean; id: string; status: string }>("modules_remove", { id });

export const modelDirs = () =>
  invoke<{ default: string; program: string }>("model_dirs");
export const pickModelFolder = () => invoke<string>("pick_model_folder");
export const listMicrophones = () => invoke<string[]>("list_microphones");
export const retryTranscription = (entryId: string, model: string) =>
  invoke<void>("retry_transcription", { entryId, model });
export const deleteHistoryEntry = (entryId: string) =>
  invoke<void>("delete_history_entry", { entryId });
export const clearHistory = () => invoke<void>("clear_history");
export const clearHistoryExceptSession = () => invoke<void>("clear_history_except_session");
export const showMain = (view: string) => invoke<void>("show_main", { view });
export const exportConfig = () => invoke<void>("export_config");
export const importConfig = () => invoke<void>("import_config");
export const ensureCuda = () =>
  invoke<{ ok: boolean; already: boolean; dlls: number }>("ensure_cuda");
export const getAccelerationPrompt = () =>
  invoke<AccelerationPrompt>("get_acceleration_prompt");
export const setPromptFlag = (key: string, decision: string) =>
  invoke<void>("set_prompt_flag", { key, decision });
export const openLink = (url: string) => invoke<void>("open_link", { url });
export const quitApp = () => invoke<void>("quit");
export const readTextFile = (name: string) => invoke<string>("read_text_file", { name });
export const writeTextFile = (name: string, content: string) =>
  invoke<void>("write_text_file", { name, content });
export const openTextFile = (name: string) => invoke<void>("open_text_file", { name });

export function formatDuration(sec: number): string {
  if (!isFinite(sec) || sec < 0) return "—";
  const m = Math.floor(sec / 60);
  const s = Math.floor(sec % 60);
  return m > 0 ? `${m}м ${s}с` : `${s}с`;
}

export function formatMs(ms: number): string {
  if (!isFinite(ms) || ms < 0) return "—";
  if (ms >= 1000) return `${(ms / 1000).toFixed(1)}с`;
  return `${ms}мс`;
}

export function formatLang(lang: string | null | undefined): string {
  if (!lang) return "—";
  const map: Record<string, string> = {
    ru: "Русский",
    en: "English",
    de: "Deutsch",
    fr: "Français",
    es: "Español",
    it: "Italiano",
    uk: "Українська",
    tr: "Türkçe",
    zh: "中文",
    ja: "日本語",
    ko: "한국어",
  };
  return map[lang] ?? lang.toUpperCase();
}

export function formatTime(unix: number): string {
  const d = new Date(unix * 1000);
  const date = d.toLocaleDateString("ru-RU", {
    day: "2-digit",
    month: "2-digit",
    year: "numeric",
  });
  const time = d.toLocaleTimeString("ru-RU", {
    hour: "2-digit",
    minute: "2-digit",
  });
  return `${date}  ${time}`;
}

export function copyText(text: string): Promise<void> {
  return navigator.clipboard.writeText(text);
}

export function isRecordingEntry(e: HistoryEntry): boolean {
  return e.has_audio;
}

// ── File transcription ────────────────────────────────────────────────

export const pickAudioFiles = () => invoke<string[]>("pick_audio_files");
export const pickInputFolder = () => invoke<string[]>("pick_input_folder");
export const pickInputFolderDir = () => invoke<string>("pick_input_folder_dir");
export const expandDropPaths = (paths: string[], recursive: boolean) =>
  invoke<{ files: string[]; nested: boolean }>("expand_drop_paths", { paths, recursive });
export const askIncludeNested = () => invoke<boolean>("ask_include_nested");
export const pickOutputFolder = () => invoke<string>("pick_output_folder");
/// Free output names for files that were just added — shown in the row right
/// away so the user sees the `_2` suffix before pressing «Начать расшифровку».
export const previewOutputNames = (
  outputDir: string,
  files: string[],
  format: string,
  queuedNames: string[],
  names?: string[],
) =>
  invoke<string[]>("preview_output_names", {
    outputDir,
    files,
    format,
    queuedNames,
    names: names || null,
  });

/// Atomically claim a result name by creating its empty placeholder on disk.
/// Two tabs starting at once can never get the same name: `create_new` fails
/// for the second one and it moves on to `_2`. The engine writes the real text
/// into exactly this path afterwards.
export const claimOutputFile = (outputDir: string, name: string) =>
  invoke<string>("claim_output_file", { outputDir, name });
export const transcribeFiles = (
  files: string[],
  outputDir: string,
  model: string,
  format: string,
  options: {
    language?: string;
    translate?: boolean;
    translateTo?: string;
    keepOriginal?: boolean;
    keepTempWav?: boolean;
    merge?: boolean;
    mergeFilenames?: boolean;
    mergeKeepSeparate?: boolean;
    /** Parallel to `files`; empty entry means the source file stem. */
    outputNames?: string[];
  } = {},
) =>
  invoke<void>("transcribe_files", {
    files,
    outputDir,
    model,
    format,
    language: options.language || null,
    translate: !!options.translate,
    translateTo: options.translateTo || null,
    keepTempWav: !!options.keepTempWav,
    keepOriginal: !!options.keepOriginal,
    merge: !!options.merge,
    mergeFilenames: !!options.mergeFilenames,
    mergeKeepSeparate: options.mergeKeepSeparate !== false,
    outputNames: options.outputNames || null,
  });
export const cancelTranscription = () => invoke<void>("cancel_transcription");
export const cancelFileTranscription = (file: string) => invoke<void>("cancel_file_transcription", { file });
/// Remove result placeholders left empty after a cancellation. Only zero-byte
/// files are touched — a real (non-empty) result is always kept.
export const cleanupEmptyOutputs = (paths: string[]) =>
  invoke<void>("cleanup_empty_outputs", { paths });
export const clearVram = () => invoke<void>("clear_vram");
export const getRecordingDir = () => invoke<string>("get_recording_dir");
export const openInExplorer = (path: string) => invoke<void>("open_in_explorer", { path });
/// Open a finished .txt/.md result in the system default editor.
export const openResultFile = (path: string) => invoke<void>("open_result_file", { path });
