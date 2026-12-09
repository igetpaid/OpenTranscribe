import type { T } from "../i18n";
import { FolderOpenIcon } from "./FolderOpenIcon";

interface Props {
  t: T;
  outputDir: string;
  /** True when results go into one fixed folder (previous «lock» state). */
  folderMode: boolean;
  prefix: string;
  suffix: string;
  onPrefix: (value: string) => void;
  onSuffix: (value: string) => void;
  onPick: () => void;
  onOpen: () => void;
  onSetFolderMode: (enabled: boolean) => void;
}

/**
 * The «Сохранение» block is identical in «Распознать из файла» and «По голосам».
 * The checkbox replaces the old lock button:
 *   • checked   — results follow the dropped files, nothing is remembered;
 *   • unchecked — «Сохранить в...» picks a folder that is kept until the
 *     checkbox is turned back on.
 *
 * The resolved folder is always visible: in «beside» mode it is derived from
 * the dropped files, in pinned mode from the saved choice. Prefix/suffix
 * templates are applied when a file is added, before the result name is shown
 * in the row and before its place on disk is claimed.
 */
function displayPath(p: string): string {
  if (p.startsWith("\\\\?\\UNC\\")) return "\\\\" + p.slice(8);
  if (p.startsWith("\\\\?\\")) return p.slice(4);
  return p;
}

export function OutputSection({
  t, outputDir, folderMode, prefix, suffix, onPrefix, onSuffix, onPick, onOpen, onSetFolderMode,
}: Props) {
  const shownDir = displayPath(outputDir);
  return (
    <div className="transcribe-section output-section">
      <div className="transcribe-section-title">
        {t("transcribeOutput")}
        <span className="output-help-wrap">
          <button type="button" className="output-help" aria-label={t("nameTokensHelp")}>?</button>
          <span className="output-help-pop">{t("nameTokensHelp")}</span>
        </span>
      </div>
      <div className="transcribe-section-body">
        <label className="check-row output-beside-row">
          <input
            type="checkbox"
            checked={!folderMode}
            onChange={(e) => onSetFolderMode(!e.target.checked)}
          />
          <span className="check-label">{t("outputBesideSources")}</span>
        </label>

        <div className="field transcribe-field output-name-field">
          <label>{t("namePrefix")}</label>
          <input
            type="text"
            value={prefix}
            spellCheck={false}
            onChange={(e) => onPrefix(e.target.value)}
          />
        </div>
        <div className="field transcribe-field output-name-field">
          <label>{t("nameSuffix")}</label>
          <input
            type="text"
            value={suffix}
            spellCheck={false}
            onChange={(e) => onSuffix(e.target.value)}
          />
        </div>

        {folderMode && (
          <button
            type="button"
            className="btn output-pick-btn"
            title={t("pickOutputFolder")}
            onClick={onPick}
          >
            {t("outputSaveIn")}
          </button>
        )}
        <div className="transcribe-output-path">
          {shownDir ? (
            <span className="transcribe-path" title={shownDir}>{shownDir}</span>
          ) : (
            <span className="transcribe-no-path">{t("noOutputFolder")}</span>
          )}
          <button
            type="button"
            className="icon-btn output-open-btn"
            title={t("openOutputFolder")}
            aria-label={t("openOutputFolder")}
            onClick={onOpen}
            disabled={!outputDir}
          >
            <FolderOpenIcon />
          </button>
        </div>
      </div>
    </div>
  );
}
