// App-level store for the «По голосам» queue. Mirrors transcribeStore so both
// file tabs have exactly the same lifecycle: events are handled in App (always
// mounted) and the view only renders this store's current state.

import type { TFile, TProgress } from "./transcribeStore";

export type DiarFile = TFile;

interface DBatchParams {
  outputDir: string;
  asrModel: string;
  diarModel: string;
  format: string;
  language: string;
  translate: boolean;
  translateTo: string;
  keepOriginal: boolean;
  outputNames?: string[];
  speakerNames?: string[];
}

interface DStore {
  files: DiarFile[];
  outputDir: string;
  outputPicked: boolean;
  running: boolean;
  progress: Record<string, TProgress>;
  version: number;
  batchStartedAt: number | null;
  batchParams: DBatchParams | null;
}

const store: DStore = {
  files: [],
  outputDir: "",
  outputPicked: false,
  running: false,
  progress: {},
  version: 0,
  batchStartedAt: null,
  batchParams: null,
};

const listeners = new Set<() => void>();

function notify() {
  store.version++;
  listeners.forEach((l) => l());
}

/** Whisper text models of the «По голосам» tab; the rest go through Neo. */
export function isWhisperAsr(model: string): boolean {
  return model === "large-v3-turbo" || model === "large-v3" || model === "whisper-local";
}

export const diarizeStore = {
  get files() {
    return store.files;
  },
  get outputDir() {
    return store.outputDir;
  },
  get outputPicked() {
    return store.outputPicked;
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
  get batchStartedAt() {
    return store.batchStartedAt;
  },
  get batchParams() {
    return store.batchParams;
  },
  subscribe: (fn: () => void) => {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  },
  setFiles: (f: DiarFile[]) => {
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
  setBatch: (params: DBatchParams) => {
    store.batchParams = params;
    store.batchStartedAt = Date.now();
    notify();
  },
  patchFile: (idOrName: string, patch: Partial<DiarFile>) => {
    let idx = store.files.findIndex((f) => f.id === idOrName);
    if (idx === -1) {
      // Progress events carry only the source name; a done row kept as history
      // must not steal updates from a newly queued attempt of the same file.
      const matches = store.files
        .map((f, i) => ({ f, i }))
        .filter(({ f }) => f.name === idOrName);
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
