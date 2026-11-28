import React from "react";
import { CopyButton } from "./components/ui";
import { BrandIcon } from "./BrandIcon";
import { useI18n } from "./i18n";

interface AppProxyPanelProps {
  host: string;
  routerPort: number;
  routerEnabled: boolean;
  anthropicPort: number;
  openaiPort: number;
}

interface AppRecipe {
  id: string;
  name: string;
  brand: string;
  kind: "cli" | "ide";
  apiLines: (host: string, anthropicPort: number, openaiPort: number) => string[] | null;
  trafficLines: (host: string, routerPort: number) => string[];
  noteKey: string;
}

const APPS: AppRecipe[] = [
  {
    id: "claude-code",
    name: "Claude Code",
    brand: "claude",
    kind: "cli",
    apiLines: (host, anthropicPort) => [
      `ANTHROPIC_BASE_URL=http://${host}:${anthropicPort}`,
    ],
    trafficLines: (host, routerPort) => [
      `HTTPS_PROXY=http://${host}:${routerPort}`,
      `HTTP_PROXY=http://${host}:${routerPort}`,
    ],
    noteKey: "Переменные окружения перед запуском CLI",
  },
  {
    id: "codex",
    name: "Codex CLI",
    brand: "openai",
    kind: "cli",
    apiLines: (host, _a, openaiPort) => [
      `OPENAI_BASE_URL=http://${host}:${openaiPort}/v1`,
    ],
    trafficLines: (host, routerPort) => [
      `HTTPS_PROXY=http://${host}:${routerPort}`,
      `HTTP_PROXY=http://${host}:${routerPort}`,
    ],
    noteKey: "Переменные окружения перед запуском CLI",
  },
  {
    id: "antigravity",
    name: "Antigravity IDE",
    brand: "antigravity",
    kind: "ide",
    apiLines: () => null,
    trafficLines: (host, routerPort) => [
      `--proxy-server=http://${host}:${routerPort}`,
    ],
    noteKey: "Флаг запуска ярлыка или системный прокси Windows",
  },
  {
    id: "cursor",
    name: "Cursor",
    brand: "cursor",
    kind: "ide",
    apiLines: () => null,
    trafficLines: (host, routerPort) => [
      `--proxy-server=http://${host}:${routerPort}`,
    ],
    noteKey: "Флаг запуска ярлыка или системный прокси Windows",
  },
  {
    id: "vscode",
    name: "VS Code",
    brand: "vscode",
    kind: "ide",
    apiLines: () => null,
    trafficLines: (host, routerPort) => [
      `"http.proxy": "http://${host}:${routerPort}"`,
    ],
    noteKey: "Настройка http.proxy в settings.json или системный прокси",
  },
  {
    id: "windsurf",
    name: "Windsurf",
    brand: "windsurf",
    kind: "ide",
    apiLines: () => null,
    trafficLines: (host, routerPort) => [
      `--proxy-server=http://${host}:${routerPort}`,
    ],
    noteKey: "Флаг запуска ярлыка или системный прокси Windows",
  },
];

export const AppProxyPanel: React.FC<AppProxyPanelProps> = ({
  host,
  routerPort,
  routerEnabled,
  anthropicPort,
  openaiPort,
}) => {
  const { t } = useI18n();
  return (
    <div>
      <div className="mb-1 text-[11px] font-medium text-[var(--fg-muted)]">
        {t("Проксирование приложений")}
      </div>
      <div className="mb-2.5 text-[11px] leading-relaxed text-[var(--fg-subtle)]">
        {t(
          "Два уровня для любого харнесса: «Только API» — приложение обращается к моделям через шлюз AI-Proxy; «Весь трафик» — приложение целиком идёт через локальный прокси-маршрутизатор (порт {port}) либо через системный прокси Windows. Включите прокси-маршрутизатор выше, чтобы рецепты трафика работали.",
          { port: routerPort },
        )}
      </div>
      <div className="divide-y divide-[var(--border)] rounded-md bg-[var(--bg-subtle)]">
        {APPS.map((app) => {
          const api = app.apiLines(host, anthropicPort, openaiPort);
          const traffic = app.trafficLines(host, routerPort);
          return (
            <div key={app.id} className="flex flex-wrap items-center gap-x-2 gap-y-1.5 px-3 py-2">
              <span className="flex w-36 shrink-0 items-center gap-1.5 text-[12px] text-[var(--fg)]">
                <BrandIcon brand={app.brand} size={14} />
                <span className="truncate">{app.name}</span>
              </span>
              <span className="min-w-0 flex-1 truncate text-[11px] text-[var(--fg-subtle)]">
                {t(app.noteKey)}
              </span>
              <span className="ml-auto flex shrink-0 items-center gap-1">
                {api ? (
                  <CopyButton
                    text={api.join("\n")}
                    label={t("Только API")}
                    copiedLabel={t("Готово")}
                    title={api.join("\n")}
                  />
                ) : (
                  <span
                    className="inline-flex h-6.5 items-center px-2 text-[11px] text-[var(--fg-subtle)] opacity-50"
                    title={t("IDE нельзя направить только на API — используйте прокси трафика")}
                  >
                    {t("Только API")}
                  </span>
                )}
                <CopyButton
                  text={traffic.join("\n")}
                  label={t("Весь трафик")}
                  copiedLabel={t("Готово")}
                  title={
                    routerEnabled
                      ? traffic.join("\n")
                      : `${traffic.join("\n")}\n\n${t("Сначала включите прокси-маршрутизатор выше")}`
                  }
                />
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
};
