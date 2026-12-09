import { useRef, useState } from "react";

interface Props {
  /** Original source file name as it was dropped (e.g. `test.mp3`). */
  name: string;
  /** Result name that will be written (e.g. `test_2.txt`). */
  outputName?: string;
  disabled?: boolean;
  renameLabel: string;
  onCommit: (value: string) => void;
}

/** File row label: original name → result name, with an inline pencil that
 * changes ONLY the result name. The source path and the format stay untouched. */
export function FileNameEditor({ name, outputName, disabled, renameLabel, onCommit }: Props) {
  const result = outputName?.trim() ? outputName : name;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(result);
  const cancelled = useRef(false);

  const start = () => {
    if (disabled) return;
    cancelled.current = false;
    setDraft(result);
    setEditing(true);
  };

  const commit = () => {
    if (cancelled.current) {
      cancelled.current = false;
      return;
    }
    const value = draft.trim();
    if (value && value !== result) onCommit(value);
    setEditing(false);
  };

  if (editing) {
    return (
      <div className="file-name-editor editing">
        <input
          className="file-name-input"
          value={draft}
          autoFocus
          spellCheck={false}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              commit();
            } else if (e.key === "Escape") {
              e.preventDefault();
              cancelled.current = true;
              setEditing(false);
            }
          }}
        />
      </div>
    );
  }

  return (
    <div className="file-name-editor">
      <div className="transcribe-file-name original" title={name}>{name}</div>
      <span className="file-name-arrow" aria-hidden="true">→</span>
      <div className="transcribe-file-name result" title={result}>{result}</div>
      <button
        type="button"
        className="icon-btn file-rename"
        title={renameLabel}
        aria-label={renameLabel}
        disabled={disabled}
        onClick={start}
      >
        <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.5">
          <path d="M11.2 2.3l2.5 2.5-8 8-3.2.7.7-3.2 8-8z" />
          <path d="M10.1 3.4l2.5 2.5" />
        </svg>
      </button>
    </div>
  );
}
