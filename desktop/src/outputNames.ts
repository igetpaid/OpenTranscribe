import { claimOutputFile } from "./api";

export interface NameContext {
  /** Text ASR model id (file tab or «По голосам»). */
  md: string;
  /** Voice-diarization model id; empty in the plain file tab. */
  vm: string;
  language: string;
  prefix: string;
  suffix: string;
  /** Source stem for `%src%`; set by `templatedStem` automatically. */
  src?: string;
}

/** Name shown in the result column, normalised to the active output format. */
export function wantedName(outputName: string | undefined, sourceName: string, format: string): string {
  const base = (outputName || "").trim();
  const stem = base
    ? base.replace(/\.(txt|md|srt|vtt)$/i, "")
    : sourceName.replace(/\.[^.\\/]+$/, "");
  return `${stem}.${format}`;
}

function safeToken(value: string): string {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "") || "auto";
}

/** Short, filename-safe value for `%md%`. */
export function modelToken(model: string): string {
  const v = model.toLowerCase();
  if (v.includes("gigaam")) return "gigaam_v3";
  if (v.includes("turbo")) return "large_v3_turbo";
  if (v.includes("large") && v.includes("v3")) return "large_v3";
  if (v.includes("parakeet")) return "parakeet_v3";
  if (v.includes("groq")) return "groq";
  return safeToken(v);
}

/** Short, filename-safe value for `%vm%`. */
export function voiceToken(model: string): string {
  if (!model) return "";
  const v = model.toLowerCase();
  if (v.includes("nemotron")) return "nemo3";
  if (v.includes("sortformer") && v.includes("v2.1")) return "sortformer_v21";
  if (v.includes("sortformer")) return "sortformer";
  return safeToken(v);
}

function datePart(): string {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

function timePart(): string {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  // Colons are invalid in Windows file names.
  return `${p(d.getHours())}-${p(d.getMinutes())}-${p(d.getSeconds())}`;
}

/** Replace the documented %keys% in a prefix or suffix template. */
export function expandTokens(template: string, ctx: NameContext): string {
  const lang = (ctx.language || "auto").trim().toLowerCase() || "auto";
  return (template || "")
    .replace(/%md%/gi, modelToken(ctx.md))
    .replace(/%vm%/gi, voiceToken(ctx.vm))
    .replace(/%lang%/gi, safeToken(lang))
    .replace(/%date%/gi, datePart())
    .replace(/%time%/gi, timePart())
    .replace(/%src%/gi, ctx.src || "");
}

/** Source stem plus the configured prefix/suffix, ready for collision preview. */
export function templatedStem(sourceName: string, ctx: NameContext): string {
  const src = sourceName.replace(/\.[^.\\/]+$/, "");
  const tokens = { ...ctx, src };
  const value = `${expandTokens(ctx.prefix, tokens)}${src}${expandTokens(ctx.suffix, tokens)}`;
  // The Rust side does the final Windows-safe cleanup; strip our own extension
  // here too so a manually typed `.txt` never becomes `.txt.txt`.
  return value.replace(/\.(txt|md|srt|vtt)$/i, "");
}

/**
 * Reserve every result name before a batch starts. `create_new` makes this
 * atomic, so two tabs can never claim the same name. If the OS refuses for a
 * reason other than "already exists", fall back to the previewed name — the
 * local engines still deduplicate at write time, so nothing gets overwritten.
 */
export async function claimNames(outputDir: string, names: string[]): Promise<string[]> {
  const claimed: string[] = [];
  for (const name of names) {
    try {
      claimed.push(await claimOutputFile(outputDir, name));
    } catch {
      claimed.push(name);
    }
  }
  return claimed;
}
