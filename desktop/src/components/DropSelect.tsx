import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

export interface DropOption {
  value: string;
  label: string;
}

interface Props {
  value: string;
  options: DropOption[];
  onChange: (v: string) => void;
  disabled?: boolean;
}

/** Custom dropdown that always opens downward, with its own scrollable list.
 * Avoids the native <select> quirks (giant full-screen list, opening upwards
 * near the bottom of the window) and looks identical everywhere. */
export function DropSelect({ value, options, onChange, disabled }: Props) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number; width: number } | null>(null);
  const [menuMaxHeight, setMenuMaxHeight] = useState(280);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      const t = e.target as Node;
      const inTrigger = triggerRef.current?.contains(t) ?? false;
      const inMenu = menuRef.current?.contains(t) ?? false;
      // Close only when the click is outside BOTH the trigger and the (portaled) menu.
      if (!inTrigger && !inMenu) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onDoc);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const toggle = () => {
    if (disabled) return;
    if (open) {
      setOpen(false);
      return;
    }
    const r = triggerRef.current?.getBoundingClientRect();
    if (r) {
      // Menu is anchored to the trigger. Prefer opening downward; flip upward
      // only when there is no room below. Keep the list compact so it never
      // floats "somewhere in the middle" of the window.
      const GAP = 8;
      const bottomSpace = window.innerHeight - r.bottom - GAP;
      const topSpace = r.top - GAP;
      let up = true;
      let available;
      if (bottomSpace >= 200) {
        up = false;
        available = bottomSpace;
      } else if (topSpace >= 200) {
        up = true;
        available = topSpace;
      } else if (topSpace > bottomSpace) {
        up = true;
        available = topSpace;
      } else {
        up = false;
        available = bottomSpace;
      }
      const maxH = Math.max(150, Math.min(240, Math.round(available)));
      const top = up
        ? Math.max(4, Math.round(r.top - maxH - GAP))
        : Math.round(r.bottom + GAP);
      setPos({ top, left: Math.round(r.left), width: Math.max(Math.round(r.width), 220) });
      setMenuMaxHeight(maxH);
    }
    setOpen(true);
  };

  const current = options.find((o) => o.value === value);

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className="dropselect-trigger"
        disabled={disabled}
        onClick={toggle}
      >
        <span className="dropselect-value">{current ? current.label : value}</span>
        <span className="dropselect-caret">▾</span>
      </button>
      {open &&
        pos &&
        createPortal(
          <div
            ref={menuRef}
            className="dropselect-menu"
            role="listbox"
            style={{ top: pos.top, left: pos.left, width: pos.width, maxHeight: menuMaxHeight }}
          >
            {options.map((o) => (
              <button
                type="button"
                key={o.value}
                role="option"
                aria-selected={o.value === value}
                className={"dropselect-option" + (o.value === value ? " selected" : "")}
                onClick={() => {
                  onChange(o.value);
                  setOpen(false);
                }}
              >
                {o.label}
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}