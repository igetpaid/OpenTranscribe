import { useEffect, useRef, useState } from "react";
import type { T } from "../i18n";
import type { UiState } from "../App";

interface Props {
  ui: UiState;
  t: T;
}

const N_BARS = 7;
const MAX_H = 18;

const hexToRgb = (hex: string): [number, number, number] => {
  const m = hex.replace("#", "");
  const full = m.length === 3 ? m.split("").map((c) => c + c).join("") : m;
  const n = parseInt(full.padEnd(6, "0") || "18191C", 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
};

export function Overlay({ ui, t }: Props) {
  const [bars, setBars] = useState<number[]>(Array(N_BARS).fill(2));

  const recording = ui.recording;
  const transcribing = ui.engineState === "transcribing" || ui.engineState === "loading";
  const hidden = !recording && !transcribing;
  const levelRef = useRef(ui.level);
  levelRef.current = ui.level;

  useEffect(() => {
    if (!recording) {
      setBars(Array(N_BARS).fill(2));
      return;
    }
    const id = setInterval(() => {
      setBars((prev) => {
        const db = 20 * Math.log10(Math.max(levelRef.current, 1e-5));
        const norm = Math.min(1, Math.max(0, (db + 42) / 42));
        const base = 2 + norm * (MAX_H - 2);
        const t0 = Date.now();
        const next = prev.map((h, i) => {
          const wobble = 1 + 0.15 * Math.sin(i * 1.9 + t0 / 350);
          const target = Math.max(2, Math.min(MAX_H, base * wobble));
          return h + (target - h) * 0.4;
        });
        return next;
      });
    }, 70);
    return () => clearInterval(id);
  }, [recording]);

  const text = () => {
    if (transcribing) {
      return <i>{t("statusTranscribing")}</i>;
    }
    if (ui.interim) {
      return ui.interim;
    }
    if (recording) {
      return <i>{t("statusStartSpeaking")}</i>;
    }
    return ui.lastError || "";
  };

  const [r, g, b] = hexToRgb(ui.settings.overlay_bg_color || "#18191C");
  const bgOpacity = Math.max(0, Math.min(100, ui.settings.overlay_bg_opacity ?? 82));
  const cardStyle = {
    background: `rgba(${r}, ${g}, ${b}, ${bgOpacity / 100})`,
  };

  return (
    <div className={`overlay-root${hidden ? " hidden" : ""}`}>
      <div className="overlay-card" style={cardStyle}>
        <div className="overlay-wave">
          {bars.map((h, i) => (
            <div key={i} className="bar" style={{ height: h }} />
          ))}
        </div>
        <div className="overlay-text">{text()}</div>
      </div>
    </div>
  );
}
