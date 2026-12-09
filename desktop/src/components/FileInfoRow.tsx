import { useLayoutEffect, useRef, useState, type ReactNode } from "react";

/** One-line row of result badges. The leading badges (ASR time, model) never
 * shrink; later ones may be cut with an ellipsis. When the row overflows a
 * round `•••` marker appears at the right edge — stretch the window to see the
 * rest of the information. */
export function FileInfoRow({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [overflow, setOverflow] = useState(false);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const check = () => setOverflow(el.scrollWidth > el.clientWidth + 1);
    check();
    const ro = new ResizeObserver(check);
    ro.observe(el);
    const mo = new MutationObserver(check);
    mo.observe(el, { childList: true, subtree: true, characterData: true });
    return () => {
      ro.disconnect();
      mo.disconnect();
    };
  }, []);

  return (
    <div className="transcribe-file-info" ref={ref}>
      {children}
      {overflow && <span className="badge more" aria-hidden="true">•••</span>}
    </div>
  );
}
