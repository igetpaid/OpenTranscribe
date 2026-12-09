import { useEffect, useRef } from "react";
import { setCaptureMode } from "../api";

interface Props {
  value: string;
  onChange: (v: string) => void;
  capturing: boolean;
  onCaptureStart: () => void;
  onCaptureEnd: () => void;
  label?: string;
}

function formatKeys(e: KeyboardEvent): string {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Control");
  if (e.shiftKey) parts.push("Shift");
  if (e.altKey) parts.push("Alt");
  if (e.metaKey) parts.push("Super");

  const key = e.key;
  if (["Control", "Shift", "Alt", "Meta"].includes(key)) {
    return parts.join("+");
  }

  let keyName = key;
  if (key === " ") keyName = "Space";
  else if (key.length === 1) keyName = key.toUpperCase();
  else if (key.startsWith("Arrow")) keyName = key.slice(5);

  parts.push(keyName);
  return parts.join("+");
}

export function HotkeyCapture({ value, onChange, capturing, onCaptureStart, onCaptureEnd, label }: Props) {
  const capturingRef = useRef(capturing);
  const valueRef = useRef(value);
  const lastShortcut = useRef("");

  useEffect(() => {
    capturingRef.current = capturing;
    valueRef.current = value;
  }, [capturing, value, onChange]);

  useEffect(() => {
    if (!capturing) return;

    lastShortcut.current = "";
    setCaptureMode(true).catch(() => {});

    const endCapture = (save: boolean) => {
      setCaptureMode(false).catch(() => {});
      if (save && lastShortcut.current) {
        onChange(lastShortcut.current);
      }
      onCaptureEnd();
    };

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        endCapture(false);
        return;
      }
      lastShortcut.current = formatKeys(e);
    };

    const onKeyUp = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") return;
      // Save when all non-modifier keys are released.
      const isModifier = ["Control", "Shift", "Alt", "Meta"].includes(e.key);
      if (!isModifier) {
        endCapture(true);
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("keyup", onKeyUp, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("keyup", onKeyUp, true);
      setCaptureMode(false).catch(() => {});
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [capturing]);

  return (
    <div
      className={`hotkey-capture${capturing ? " capturing" : ""}`}
      onClick={() => {
        if (!capturing) onCaptureStart();
      }}
      role="button"
      tabIndex={0}
      onKeyDown={(e) => {
        if ((e.key === "Enter" || e.key === " ") && !capturing) {
          e.preventDefault();
          onCaptureStart();
        }
      }}
      title={label}
    >
      {capturing ? "Нажмите клавишу…" : value || "Нажмите"}
      {capturing && <span className="hotkey-capture-hint">…</span>}
    </div>
  );
}