// App-level store for the "Распознать из файла" queue. Lives OUTSIDE the view
// component so navigating between tabs never cancels or resets a running
// transcription: events are handled in App (always mounted) and the view only
// renders this store's current state.

let fileSeq = 0;
export function nextFileId(): string {
  fileSeq += 1;
  return `f_${Date.now().toString(36)}_${fileSeq}`;
}

/** Name the backend uses in progress/cancel events: the file name on disk. */
export function fileKey(f: { path: string; name: string }): string {
  return f.path.split(/[\\/]/).pop() || f.name;
}

/** Readable queue label for a pasted URL before it has been downloaded. */
export function nameFromUrl(raw: string): string {
  try {
    const u = new URL(raw);
    const last = decodeURIComponent(u.pathname.split("/").filter(Boolean).pop() || "");
    const stem = last.replace(/\.[^.]+$/, "");
    if (!stem || /^(watch|view|video|play|index|download)$/i.test(stem)) {
      return "Watch";
    }
    return stem.slice(0, 80);
  } catch {
    return "URL";
  }
}

export type TFileStatus =
  | "queued"
  | "loading_model"
  | "converting"
  | "transcribing"
  | "translating"
  | "fallback"
  | "done"
  | "error";

export interface TFile {
  /** Unique queue id. A finished row keeps the same source path as history, so
   * the same file can be dropped again without colliding on name/path keys. */
  id?: string;
  /** Local media path. URLs become real files before entering the queue. */
  path: string;
  name: string;
  status: TFileStatus;
  model?: string;
  error?: string;
  output?: string;
  chars?: number;
  language?: string;
  duration?: number;
  asr_s?: number;
  translate_to?: string;
  translate_s?: number;
  /** Custom output name typed in the file row. The source file is untouched. */
  outputName?: string;
  /** True once an empty placeholder for this result has been claimed on disk.
   * Only unclaimed rows react to live prefix/suffix edits. */
  outputClaimed?: boolean;
  /** True after the user edited the result name by hand — live templates must
   * not overwrite that manual choice. */
  nameManuallyEdited?: boolean;
  /** «По голосам» only: selected voice model and detected speaker count. */
  diarModel?: string;
  speakers?: number;
}

export interface TProgress {
  percent: number;
  elapsed_s: number;
  eta_s: number;
  duration_s: number;
  position_s?: number;
  model?: string;
  device?: string;
  compute?: string;
  msg?: string;
}

interface TBatchParams {
  outputDir: string;
  model: string;
  format: string;
  language?: string;
  translate: boolean;
  translateTo?: string;
  keepOriginal: boolean;
  keepTempWav: boolean;
  merge: boolean;
  mergeFilenames: boolean;
  mergeKeepSeparate: boolean;
  /** Parallel to the current batch's file paths; empty entry = source stem. */
  outputNames?: string[];
}

export interface TMergedFile {
  name: string;
  path: string;
}

interface TStore {
  files: TFile[];
  outputDir: string;
  running: boolean;
  progress: Record<string, TProgress>;
  version: number;
  /** True after the user explicitly picked an output folder; auto-follow of
   * the input folder stops once the user chose their own. */
  outputPicked: boolean;
  /** When the current batch started (ms epoch), for batch-wide ETA. */
  batchStartedAt: number | null;
  /** Params of the running batch, re-used when the dynamic queue continues
   * with files dropped mid-run. */
  batchParams: TBatchParams | null;
  mergedFile: TMergedFile | null;
}

const store: TStore = {
  files: [],
  outputDir: "",
  running: false,
  progress: {},
  version: 0,
  outputPicked: false,
  batchStartedAt: null,
  batchParams: null,
  mergedFile: null,
};

const listeners = new Set<() => void>();

function notify() {
  store.version++;
  listeners.forEach((l) => l());
}

export const runStore = {
  get files() {
    return store.files;
  },
  get outputDir() {
    return store.outputDir;
  },
  get running() {
    return store.running;
  },
  get progress() {
    return store.progress;
  },
  get version() {
    return store.version;
  },
  get outputPicked() {
    return store.outputPicked;
  },
  get batchStartedAt() {
    return store.batchStartedAt;
  },
  get batchParams() {
    return store.batchParams;
  },
  get mergedFile() {
    return store.mergedFile;
  },
  subscribe: (fn: () => void) => {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  },
  setFiles: (f: TFile[]) => {
    store.files = f;
    notify();
  },
  setOutputDir: (d: string) => {
    store.outputDir = d;
    notify();
  },
  setOutputPicked: (p: boolean) => {
    store.outputPicked = p;
    notify();
  },
  setRunning: (r: boolean) => {
    if (store.running !== r) {
      store.running = r;
      notify();
    }
  },
  setProgress: (p: Record<string, TProgress>) => {
    store.progress = p;
    notify();
  },
  setBatch: (params: TBatchParams) => {
    store.batchParams = params;
    store.batchStartedAt = Date.now();
    notify();
  },
  setMergedFile: (m: TMergedFile | null) => {
    store.mergedFile = m;
    notify();
  },
  patchFile: (idOrName: string, patch: Partial<TFile>) => {
    let idx = store.files.findIndex((f) => f.id === idOrName);
    if (idx === -1) {
      // Backend progress events only carry the source file name. A downloaded
      // URL keeps its real on-disk name (`url_…mp3`) while the row shows the
      // video title, so match the path's base name too. When a done row is kept
      // as history and the same file is queued again, prefer the ACTIVE row so
      // it — not the historical one — receives the update.
      const matches = store.files
        .map((f, i) => ({ f, i }))
        .filter(
          ({ f }) =>
            f.name === idOrName || f.path === idOrName || fileKey(f) === idOrName,
        );
      idx = matches.find(({ f }) => f.status !== "done" && f.status !== "error")?.i
        ?? matches[matches.length - 1]?.i
        ?? -1;
    }
    if (idx === -1) return;
    const next = [...store.files];
    next[idx] = { ...next[idx], ...patch };
    store.files = next;
    notify();
  },
};