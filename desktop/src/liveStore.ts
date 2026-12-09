// App-level store for the Live tab. It lives outside React so a session keeps
// running while the user switches tabs, and so a popped-out window can render
// the very same text. Rust owns the authoritative text; events update this.

export type LivePhase = "idle" | "starting" | "listening" | "stopping" | "stopped" | "error";

interface LiveStore {
  text: string;
  active: boolean;
  phase: LivePhase;
  error: string | null;
  model: string;
  version: number;
}

const store: LiveStore = {
  text: "",
  active: false,
  phase: "idle",
  error: null,
  model: "",
  version: 0,
};

const listeners = new Set<() => void>();

function notify() {
  store.version++;
  listeners.forEach((l) => l());
}

export const liveStore = {
  get text() {
    return store.text;
  },
  get active() {
    return store.active;
  },
  get phase() {
    return store.phase;
  },
  get error() {
    return store.error;
  },
  get model() {
    return store.model;
  },
  get version() {
    return store.version;
  },
  subscribe: (fn: () => void) => {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  },
  setText: (text: string) => {
    store.text = text;
    notify();
  },
  clear: () => {
    store.text = "";
    store.error = null;
    notify();
  },
  setState: (p: {
    active?: boolean;
    phase?: LivePhase;
    error?: string | null;
    model?: string;
    text?: string;
  }) => {
    if (p.active !== undefined) store.active = p.active;
    if (p.phase !== undefined) store.phase = p.phase;
    if (p.error !== undefined) store.error = p.error;
    if (p.model !== undefined) store.model = p.model;
    if (p.text !== undefined) store.text = p.text;
    notify();
  },
};
