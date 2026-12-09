import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import type { T } from "../i18n";
import type { UiState } from "../App";
import { openLink, quitApp } from "../api";

interface Props {
  ui: UiState;
  t: T;
}

const VK_URL = "https://vk.ru/club239672881";
const GITHUB_URL = "https://github.com/igetpaid";

/** Official-style VK mark: blue tile with the white «VK» letters. */
function VkLogo() {
  return (
    <svg viewBox="0 0 48 48" className="about-logo-svg" aria-hidden="true">
      <rect x="1" y="1" width="46" height="46" rx="11" fill="#0077FF" />
      <text
        x="24"
        y="32"
        textAnchor="middle"
        fill="#fff"
        fontFamily="Arial, sans-serif"
        fontSize="21"
        fontWeight="700"
        letterSpacing="-1"
      >
        VK
      </text>
    </svg>
  );
}

/** GitHub's octocat mark. */
function GithubLogo() {
  return (
    <svg viewBox="0 0 24 24" className="about-logo-svg" aria-hidden="true">
      <path
        fill="currentColor"
        d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12"
      />
    </svg>
  );
}

export function AboutView({ ui, t }: Props) {
  const [version, setVersion] = useState("1.0.0");

  useEffect(() => {
    getVersion().then(setVersion).catch(() => {});
  }, []);

  // Keep the bundle in semver (1.0.0) but show the short, human-friendly form.
  const shownVersion = version.replace(/\.0$/, "");

  return (
    <div className="about-page">
      <div className="about-card">
        <h2>{t("appName")}</h2>
        <div className="ver">
          {t("version")} {shownVersion}
        </div>
        <div className="tagline" style={{ color: "var(--text-dim)", marginBottom: 18 }}>
          {t("tagline")}
        </div>

        <div className="about-links">
          <a
            className="about-link"
            href={ui.settings.vk_link || VK_URL}
            target="_blank"
            rel="noreferrer"
            onClick={(e) => {
              e.preventDefault();
              void openLink(ui.settings.vk_link || VK_URL);
            }}
          >
            <span className="about-logo about-logo-vk"><VkLogo /></span>
            <span className="about-link-label">{t("vkLinkLabel")}</span>
          </a>
          <a
            className="about-link"
            href={ui.settings.github_link || GITHUB_URL}
            target="_blank"
            rel="noreferrer"
            onClick={(e) => {
              e.preventDefault();
              void openLink(ui.settings.github_link || GITHUB_URL);
            }}
          >
            <span className="about-logo about-logo-gh"><GithubLogo /></span>
            <span className="about-link-label">{t("githubLinkLabel")}</span>
          </a>
        </div>

        <button className="btn danger" onClick={() => confirm(t("quit")) && quitApp()}>
          {t("quit")}
        </button>
      </div>
    </div>
  );
}
