import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ExternalLink, Power, RefreshCw, RotateCcw, RotateCw } from "lucide-react";
import { Switch } from "./components/ui/Switch";
import { I18nProvider, useI18n } from "./i18n";
import type { AppSettings, AppUpdateInfo, ProxyRuntimeStatus, UpdateDownloadState } from "./types";

function applyThemeAttrs(s: AppSettings) {
  const html = document.documentElement;
  const resolved =
    s.theme === "auto"
      ? window.matchMedia("(prefers-color-scheme: dark)").matches
        ? "dark"
        : "light"
      : s.theme;
  html.setAttribute("data-theme", resolved);
  html.setAttribute("data-accent", s.accent || "copper");
}

const TrayMenuInner: React.FC = () => {
  const { t } = useI18n();
  const [status, setStatus] = useState<ProxyRuntimeStatus | null>(null);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [busy, setBusy] = useState(false);
  const [updatePhase, setUpdatePhase] = useState<"idle" | "checking" | "downloading" | "ready" | "none" | "error">("idle");
  const [updatePercent, setUpdatePercent] = useState(0);
  const [updateVersion, setUpdateVersion] = useState<string | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);

  // The window starts hidden, and hidden WebView2 windows throttle both
  // requestAnimationFrame and ResizeObserver delivery — so a rAF-based resize
  // may never run and the popup stays at its initial height with a black
  // strip under the content. Synchronous layout queries work even while
  // hidden, so measure with getBoundingClientRect after every render and
  // report the size to Rust, which applies it before every show.
  const lastReportedSize = useRef<{ w: number; h: number } | null>(null);
  const reportSize = () => {
    const el = rootRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const width = Math.ceil(rect.width);
    const height = Math.ceil(rect.height);
    if (width <= 0 || height <= 0) return;
    const prev = lastReportedSize.current;
    if (prev && prev.w === width && prev.h === height) return;
    lastReportedSize.current = { w: width, h: height };
    invoke("tray_content_size", { width, height }).catch(() => {});
  };

  useLayoutEffect(() => {
    reportSize();
  });

  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const observer = new ResizeObserver(reportSize);
    observer.observe(el);
    document.fonts?.ready.then(() => reportSize()).catch(() => {});
    const unlistenFocus = getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) {
        reportSize();
        // A download may have finished while the popup was closed.
        invoke<UpdateDownloadState | null>("get_update_download_state")
          .then((st) => {
            if (st?.ready) {
              setUpdateVersion(st.version);
              setUpdatePhase("ready");
            }
          })
          .catch(() => {});
      } else {
        // The tray window stays mounted between openings; drop the transient
        // "already up to date" / error result so it is not shown on the next
        // open. A pending download or a ready-to-install update stays visible.
        setUpdatePhase((p) => (p === "none" || p === "error" ? "idle" : p));
      }
    });
    return () => {
      observer.disconnect();
      unlistenFocus.then((f) => f()).catch(() => {});
    };
  }, []);

  const refresh = () => {
    invoke<ProxyRuntimeStatus>("get_proxy_status").then(setStatus).catch(() => {});
    invoke<AppSettings>("get_settings")
      .then((s) => {
        setSettings(s);
        applyThemeAttrs(s);
      })
      .catch(() => {});
  };

  useEffect(() => {
    refresh();
    const u1 = listen<ProxyRuntimeStatus>("proxy-status-updated", (ev) => {
      if (ev.payload && typeof ev.payload.running === "boolean") {
        setStatus(ev.payload);
      } else {
        invoke<ProxyRuntimeStatus>("get_proxy_status").then(setStatus).catch(() => {});
      }
    });
    const u2 = listen<AppSettings>("settings-updated", (ev) => {
      if (ev.payload) {
        setSettings(ev.payload);
        applyThemeAttrs(ev.payload);
      }
    });
    invoke<UpdateDownloadState | null>("get_update_download_state")
      .then((st) => {
        if (!st) return;
        if (st.ready) {
          setUpdateVersion(st.version);
          setUpdatePhase("ready");
        }
      })
      .catch(() => {});
    const u3 = listen<{ phase: string; percent: number; message: string }>("app-update-progress", (ev) => {
      const { phase, percent, message } = ev.payload;
      if (phase === "ready") {
        setUpdatePercent(100);
        setUpdatePhase("ready");
        invoke<UpdateDownloadState | null>("get_update_download_state")
          .then((st) => {
            if (st) setUpdateVersion(st.version);
          })
          .catch(() => {});
      } else if (phase === "error") {
        setUpdateError(message || null);
        setUpdatePhase((p) => (p === "downloading" ? "error" : p));
      } else {
        setUpdatePercent(Math.max(0, Math.min(100, percent)));
      }
    });
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        getCurrentWindow().hide().catch(() => {});
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      u1.then((f) => f()).catch(() => {});
      u2.then((f) => f()).catch(() => {});
      u3.then((f) => f()).catch(() => {});
    };
  }, []);

  const running = status?.running ?? false;
  const starting = status?.starting ?? false;

  const hideTray = () => {
    setUpdatePhase((p) => (p === "none" || p === "error" ? "idle" : p));
    getCurrentWindow().hide().catch(() => {});
  };

  const handleOpen = async () => {
    await invoke("show_main_window").catch(() => {});
  };

  const handleToggle = async () => {
    if (busy || starting) return;
    setBusy(true);
    try {
      const next = running
        ? await invoke<ProxyRuntimeStatus>("stop_proxy")
        : await invoke<ProxyRuntimeStatus>("start_proxy");
      setStatus(next);
    } catch (e) {
      console.error(e);
    } finally {
      setBusy(false);
      hideTray();
    }
  };

  const handleRestart = async () => {
    if (busy || starting) return;
    setBusy(true);
    try {
      const next = await invoke<ProxyRuntimeStatus>("restart_proxy");
      setStatus(next);
    } finally {
      setBusy(false);
      hideTray();
    }
  };

  const handleQuit = async () => {
    await invoke("quit_app").catch(() => {});
  };

  const updateBusy = updatePhase === "checking" || updatePhase === "downloading";

  const handleCheckUpdates = async () => {
    if (updateBusy) return;
    setUpdatePhase("checking");
    setUpdateError(null);
    try {
      const info = await invoke<AppUpdateInfo>("check_app_update");
      if (info.hasUpdate && info.assetUrl) {
        setUpdateVersion(info.latestVersion);
        setUpdatePercent(0);
        setUpdatePhase("downloading");
        try {
          const st = await invoke<UpdateDownloadState>("download_app_update", {
            assetUrl: info.assetUrl,
            assetName: info.assetName,
            assetSha256Url: info.assetSha256Url,
            releaseUrl: info.releaseUrl,
            version: info.latestVersion,
          });
          setUpdateVersion(st.version || info.latestVersion);
          if (st.ready) {
            setUpdatePercent(100);
            setUpdatePhase("ready");
          } else if (st.error) {
            setUpdateError(st.error);
            setUpdatePhase("error");
          } else {
            setUpdatePhase("none");
          }
        } catch (e) {
          setUpdateError(String(e));
          setUpdatePhase("error");
        }
      } else {
        setUpdatePhase("none");
      }
    } catch {
      setUpdateError(null);
      setUpdatePhase("error");
    }
  };

  const handleRestartToUpdate = async () => {
    try {
      await invoke("install_downloaded_update");
    } catch (e) {
      setUpdateError(String(e));
      setUpdatePhase("error");
    }
  };

  return (
    <div
      ref={rootRef}
      className="w-screen select-none bg-[var(--bg-elevated)]"
      style={{ fontFamily: '"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif' }}
    >
      <div className="w-full bg-[var(--bg-elevated)] flex flex-col overflow-hidden">
        <div className="px-3 py-2 border-b bg-[var(--sidebar-bg)] flex items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true" className="shrink-0">
              <path
                d="M5.5 7.5L18 12L5.5 16.5"
                stroke="var(--accent)"
                strokeWidth="1.7"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
              <circle cx="5.5" cy="7.5" r="2.1" fill="var(--fg-muted)" />
              <circle cx="5.5" cy="16.5" r="2.1" fill="var(--fg-muted)" />
              <circle cx="18" cy="12" r="2.4" fill="var(--accent)" />
            </svg>
            <span className="text-[12px] font-semibold tracking-[-0.01em] text-[var(--fg)] truncate">
              AI Proxy
            </span>
          </div>
          <span className="inline-flex items-center gap-1.5 text-[11px] font-medium tabular-nums text-[var(--fg-muted)]">
            <span
              className={`size-1.5 rounded-full ${
                starting
                  ? "bg-[var(--warning)] animate-pulse"
                  : running
                    ? "bg-[var(--success)]"
                    : "bg-[var(--fg-subtle)]"
              }`}
            />
            {starting ? t("Запуск") : running ? t("{count} мод.", { count: status?.modelsCount ?? 0 }) : t("Остановлен")}
          </span>
        </div>

        {settings && (
          <div className="px-3 py-1.5 border-b bg-[var(--bg)]/60 grid grid-cols-2 gap-x-4 text-[11px] tabular-nums">
            <span className="inline-flex min-w-0 items-center gap-1.5">
              <span
                className={`size-1.5 shrink-0 rounded-full ${
                  running && settings.enableAnthropic ? "bg-[var(--success)]" : "bg-[var(--border-strong)]"
                }`}
              />
              <span className="truncate text-[var(--fg)]">Anthropic</span>
              <span className="ml-auto text-[var(--fg-muted)]">:{settings.anthropicPort}</span>
            </span>
            <span className="inline-flex min-w-0 items-center gap-1.5">
              <span
                className={`size-1.5 shrink-0 rounded-full ${
                  running && settings.enableOpenai ? "bg-[var(--success)]" : "bg-[var(--border-strong)]"
                }`}
              />
              <span className="truncate text-[var(--fg)]">OpenAI</span>
              <span className="ml-auto text-[var(--fg-muted)]">:{settings.openaiPort}</span>
            </span>
          </div>
        )}

        <div className="p-1.5 flex flex-col">
          <div className="space-y-0.5">
            <button
              type="button"
              onClick={handleOpen}
              className="w-full flex items-center gap-2.5 rounded-[4px] px-2.5 py-[7px] text-[12px] font-medium text-[var(--fg)] hover:bg-[var(--bg-subtle)] transition-colors text-left"
            >
              <ExternalLink className="size-3.5 text-[var(--fg-muted)] shrink-0" />
              <span>{t("Открыть окно")}</span>
            </button>

            <button
              type="button"
              onClick={handleCheckUpdates}
              disabled={updateBusy}
              className="w-full flex items-center gap-2.5 rounded-[4px] px-2.5 py-[7px] text-[12px] font-medium text-[var(--fg)] hover:bg-[var(--bg-subtle)] disabled:opacity-60 disabled:hover:bg-transparent transition-colors text-left"
            >
              <RefreshCw
                className={`size-3.5 text-[var(--fg-muted)] shrink-0 ${updateBusy ? "animate-spin" : ""}`}
              />
              <span>
                {updatePhase === "checking"
                  ? t("Проверяем обновления…")
                  : updatePhase === "downloading"
                    ? t("Скачивание… {percent}%", { percent: Math.round(updatePercent) })
                    : t("Проверить обновления")}
              </span>
            </button>
            {updatePhase === "none" && (
              <div className="px-2.5 pb-1 text-[11px] text-[var(--success)]">{t("У вас последняя версия")}</div>
            )}
            {updatePhase === "error" && (
              <div className="px-2.5 pb-1 break-all text-[11px] text-[var(--danger)]">
                {updateError ?? t("Не удалось проверить обновления")}
              </div>
            )}
            {updatePhase === "ready" && (
              <button
                type="button"
                onClick={handleRestartToUpdate}
                className="w-full flex items-center gap-2.5 rounded-[4px] px-2.5 py-[7px] text-[12px] font-medium text-[var(--accent)] hover:bg-[var(--bg-subtle)] transition-colors text-left"
              >
                <RotateCcw className="size-3.5 shrink-0" />
                <span>
                  {updateVersion ? t("Обновить до v{v}", { v: updateVersion }) : t("Установить обновление")}
                </span>
              </button>
            )}

            <div className="flex items-center justify-between gap-2 rounded-[4px] px-2.5 py-[7px]">
              <span className="text-[12px] font-medium text-[var(--fg)]">{t("Прокси")}</span>
              <Switch
                checked={running}
                disabled={busy || starting}
                onCheckedChange={() => void handleToggle()}
              />
            </div>

            {running && (
              <button
                type="button"
                onClick={handleRestart}
                disabled={busy || starting}
                className="w-full flex items-center gap-2.5 rounded-[4px] px-2.5 py-[7px] text-[12px] font-medium text-[var(--fg-muted)] hover:bg-[var(--bg-subtle)] hover:text-[var(--fg)] disabled:opacity-50 transition-colors text-left"
              >
                <RotateCw className="size-3.5 shrink-0" />
                <span>{t("Перезапустить")}</span>
              </button>
            )}
          </div>

          <div className="mt-1 pt-1">
            <div className="mx-1 mb-1 h-px bg-[var(--border)]" />
            <button
              type="button"
              onClick={handleQuit}
              className="w-full flex items-center gap-2.5 rounded-[4px] px-2.5 py-[7px] text-[12px] font-medium text-[var(--danger)] hover:bg-[var(--danger-soft)] transition-colors text-left"
            >
              <Power className="size-3.5 shrink-0" />
              <span>{t("Выход")}</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};

export const TrayMenu: React.FC = () => {
  const [language, setLanguage] = useState<string | undefined>(undefined);
  useEffect(() => {
    invoke<{ language?: string }>("get_settings")
      .then((s) => setLanguage(s.language))
      .catch(() => {});
    const u = listen<{ language?: string }>("settings-updated", (ev) => {
      if (ev.payload) setLanguage(ev.payload.language);
    });
    return () => {
      u.then((f) => f()).catch(() => {});
    };
  }, []);
  return (
    <I18nProvider languageSetting={language}>
      <TrayMenuInner />
    </I18nProvider>
  );
};
