import React, { useState } from "react";
import { CopyButton, Switch } from "./components/ui";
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
  const [trafficMode, setTrafficMode] = useState<Record<string, boolean>>({});
  return (
    <div>
      <div className="mb-1 text-[11px] font-medium text-[var(--fg-muted)]">
        {t("Проксирование приложений")}
      </div>
      <div className="mb-2.5 space-y-1 text-[11px] leading-relaxed text-[var(--fg-subtle)]">
        <div>
          {t(
            "Проще всего: укажите «Свой HTTP-прокси» и включите «Системный прокси Windows» выше — тогда обход заработает во всех приложениях сразу, без ручной настройки.",
          )}
        </div>
        <div>
          {t(
            "Либо выберите приложение и нажмите «Скопировать» — получите готовые переменные окружения или флаг. Тумблер переключает режим: «Только API» — приложение ходит к моделям через шлюз AI-Proxy; «Весь трафик» — приложение целиком идёт через прокси-маршрутизатор (порт {port}). Для IDE доступен только второй режим.",
            { port: routerPort },
          )}
        </div>
      </div>
      <div className="divide-y divide-[var(--border)] rounded-md bg-[var(--bg-subtle)]">
        {APPS.map((app) => {
          const api = app.apiLines(host, anthropicPort, openaiPort);
          const traffic = app.trafficLines(host, routerPort);
          const viaTraffic = !api || trafficMode[app.id] === true;
          const lines = viaTraffic ? traffic : api!;
          return (
            <div key={app.id} className="flex flex-wrap items-center gap-x-2 gap-y-1.5 px-3 py-2">
              <span className="flex w-36 shrink-0 items-center gap-1.5 text-[12px] text-[var(--fg)]">
                <BrandIcon brand={app.brand} size={14} />
                <span className="truncate">{app.name}</span>
              </span>
              <span className="min-w-0 flex-1 truncate text-[11px] text-[var(--fg-subtle)]">
                {t(app.noteKey)}
              </span>
              <span className="ml-auto flex shrink-0 items-center gap-2">
                <span className="w-24 text-right text-[11px] text-[var(--fg-muted)]">
                  {viaTraffic ? t("Весь трафик") : t("Только API")}
                </span>
                {api && (
                  <Switch
                    checked={trafficMode[app.id] === true}
                    onCheckedChange={(val) => setTrafficMode((prev) => ({ ...prev, [app.id]: val }))}
                    aria-label={t("Весь трафик для {app}", { app: app.name })}
                  />
                )}
                <CopyButton
                  text={lines.join("\n")}
                  label={t("Скопировать")}
                  copiedLabel={t("Готово")}
                  title={
                    viaTraffic && !routerEnabled
                      ? `${lines.join("\n")}\n\n${t("Сначала включите прокси для обхода блокировок выше")}`
                      : lines.join("\n")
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
