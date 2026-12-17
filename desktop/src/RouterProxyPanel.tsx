import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertCircle, Globe, Plus, Trash2 } from "lucide-react";
import type { RouteAction, RouteRule, RouterProxyStatus } from "./types";
import { useI18n } from "./i18n";
import { Button, CopyButton, Input, NumberInput, Switch, cn } from "./components/ui";
import { Select } from "./Select";

export const DEFAULT_ROUTER_PATTERNS = [
  "*.googleapis.com",
  "*.openai.com",
  "*.chatgpt.com",
  "*.anthropic.com",
  "*.claude.ai",
  "*.x.ai",
  "*.githubcopilot.com",
  "copilot-proxy.githubusercontent.com",
  "*.kimi.com",
  "*.mistral.ai",
  "*.devin.ai",
  "*.cognition.ai",
];

export const defaultRouterRules: RouteRule[] = DEFAULT_ROUTER_PATTERNS.map((pattern) => ({
  pattern,
  action: "proxy",
  enabled: true,
}));

interface RouterProxyPanelProps {
  enabled: boolean;
  port: number;
  allTraffic: boolean;
  rules: RouteRule[];
  upstreamConfigured: boolean;
  onChange: (patch: Partial<{
    routerProxyEnabled: boolean;
    routerProxyPort: number;
    routerProxyAllTraffic: boolean;
    routerRules: RouteRule[];
  }>) => void;
}

export const RouterProxyPanel: React.FC<RouterProxyPanelProps> = ({
  enabled,
  port,
  allTraffic,
  rules,
  upstreamConfigured,
  onChange,
}) => {
  const { t } = useI18n();
  const [status, setStatus] = useState<RouterProxyStatus | null>(null);
  const [newPattern, setNewPattern] = useState("");

  useEffect(() => {
    let cancelled = false;
    const poll = () => {
      invoke<RouterProxyStatus>("get_router_proxy_status")
        .then((s) => {
          if (!cancelled) setStatus(s);
        })
        .catch(() => {});
    };
    poll();
    const timer = window.setInterval(poll, 5000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  const running = status?.running ?? false;
  const address = `127.0.0.1:${port}`;

  const setRule = (index: number, patch: Partial<RouteRule>) => {
    const next = rules.map((r, i) => (i === index ? { ...r, ...patch } : r));
    onChange({ routerRules: next });
  };

  const removeRule = (index: number) => {
    onChange({ routerRules: rules.filter((_, i) => i !== index) });
  };

  const newPatternTrimmed = () => newPattern.trim().toLowerCase();

  const addRule = () => {
    const pattern = newPatternTrimmed();
    if (!pattern) return;
    if (!rules.some((r) => r.pattern === pattern)) {
      onChange({ routerRules: [...rules, { pattern, action: "proxy", enabled: true }] });
    }
    setNewPattern("");
  };

  const resetDefaults = () => {
    onChange({
      routerRules: DEFAULT_ROUTER_PATTERNS.map((pattern) => ({
        pattern,
        action: "proxy" as const,
        enabled: true,
      })),
    });
  };

  return (
    <div>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 items-start gap-2.5">
          <Globe className="mt-0.5 size-3.5 shrink-0 text-[var(--fg-muted)]" />
          <div className="min-w-0">
            <div className="text-[12px] font-medium text-[var(--fg)]">
              {t("Прокси для обхода блокировок")}
            </div>
            <div className="text-[11px] text-[var(--fg-subtle)]">
              {enabled
                ? running
                  ? t("Запущен и принимает соединения")
                  : status?.error ?? t("Не запущен")
                : t("Выключен")}
            </div>
          </div>
        </div>
        <Switch
          checked={enabled}
          onCheckedChange={(val) => onChange({ routerProxyEnabled: val })}
          aria-label={t("Включить локальный прокси")}
        />
      </div>

      {enabled && (
        <div className="mt-3 space-y-3">
          <div className="text-[11px] leading-relaxed text-[var(--fg-subtle)]">
            {t("Через ваш прокси пойдут запросы AI-сервисов (Google/Antigravity, OpenAI, Anthropic, xAI, GitHub Copilot, Mistral, Kimi, Devin) — домены уже настроены. Чтобы обход работал во всех программах сразу, включите «Системный прокси Windows» ниже.")}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <span className="flex items-center gap-1.5 rounded-md bg-[var(--bg-inset)] px-2 py-1 text-[12px] text-[var(--fg)]">
              <span className={cn("size-1.5 rounded-full", running ? "bg-[var(--success)]" : "bg-[var(--danger)]")} />
              {address}
            </span>
            <CopyButton iconOnly text={address} title={t("Скопировать адрес прокси")} copiedLabel={t("Скопировано")} />
            <span className="text-[11px] text-[var(--fg-subtle)]">
              {t("Этот адрес можно указать вручную в любом приложении вместо системного прокси.")}
            </span>
          </div>

          {!upstreamConfigured && (
            <div className="flex items-start gap-2 rounded-md border border-[var(--warning)]/30 bg-[var(--warning-soft)] px-3 py-2 text-xs text-[var(--warning)]">
              <AlertCircle size={14} className="mt-px shrink-0" />
              <span>
                {t("Укажите свой HTTP-прокси в поле выше — без него домены из списка не будут открываться.")}
              </span>
            </div>
          )}
          {status?.error && (
            <div className="flex items-start gap-2 rounded-md border border-[var(--danger)]/30 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
              <AlertCircle size={14} className="mt-px shrink-0" />
              <span>{status.error}</span>
            </div>
          )}

          <details className="group">
            <summary className="flex cursor-pointer select-none items-center gap-1.5 text-[11px] font-medium text-[var(--fg-muted)] hover:text-[var(--fg)]">
              <span className="transition-transform group-open:rotate-90">›</span>
              <span>{t("Дополнительно")}</span>
              <span className="font-normal text-[var(--fg-subtle)]">
                · {t("порт, режим и правила")} · {rules.filter((r) => r.enabled).length} {t("через прокси")}
              </span>
            </summary>
            <div className="mt-2 space-y-3">
              <div className="flex flex-wrap items-end gap-2">
                <label className="block">
                  <span className="mb-1 block text-[11px] text-[var(--fg-muted)]">{t("Порт")}</span>
                  <NumberInput
                    value={port}
                    onChange={(v) => onChange({ routerProxyPort: v })}
                    min={1024}
                    max={65535}
                    className="w-32"
                  />
                </label>
                <label className="block">
                  <span className="mb-1 block text-[11px] text-[var(--fg-muted)]">{t("Что проксировать")}</span>
                  <Select
                    value={allTraffic ? "all" : "rules"}
                    onChange={(v) => onChange({ routerProxyAllTraffic: v === "all" })}
                    ariaLabel={t("Что проксировать")}
                    className="w-60"
                    options={[
                      { value: "rules", label: t("Только домены из правил") },
                      { value: "all", label: t("Весь трафик через прокси") },
                    ]}
                  />
                </label>
              </div>

              <div className="space-y-2">
                <div className="flex items-center justify-between">
                  <span className="text-[11px] leading-relaxed text-[var(--fg-subtle)]">
                    {allTraffic
                      ? t("Весь трафик идёт через прокси; правила «напрямую» работают как исключения.")
                      : t("Совпавшие домены идут через прокси (их IP становится вашим), остальное — напрямую. Паттерн *.example.com покрывает и сам домен, и поддомены; при нескольких совпадениях побеждает самое длинное правило.")}
                  </span>
                  <Button variant="ghost" size="xs" onClick={resetDefaults} className="shrink-0">
                    {t("Сбросить к пресетам")}
                  </Button>
                </div>
                <div className="space-y-1.5">
                  {rules.map((rule, index) => (
                    <div key={`${rule.pattern}-${index}`} className="flex items-center gap-1.5">
                      <Switch
                        checked={rule.enabled}
                        onCheckedChange={(val) => setRule(index, { enabled: val })}
                        aria-label={t("Включить правило {pattern}", { pattern: rule.pattern })}
                      />
                      <Input
                        value={rule.pattern}
                        onChange={(e) => setRule(index, { pattern: e.target.value })}
                        className="min-w-0 flex-1"
                        placeholder="*.example.com"
                      />
                      <Select
                        value={rule.action}
                        onChange={(v) => setRule(index, { action: v as RouteAction })}
                        ariaLabel={t("Действие правила {pattern}", { pattern: rule.pattern })}
                        className="w-36"
                        options={[
                          { value: "proxy", label: t("Через прокси") },
                          { value: "direct", label: t("Напрямую") },
                        ]}
                      />
                      <Button variant="ghost" size="xs" onClick={() => removeRule(index)} aria-label={t("Удалить правило")}>
                        <Trash2 className="size-3" />
                      </Button>
                    </div>
                  ))}
                  <div className="flex items-center gap-1.5">
                    <Input
                      value={newPattern}
                      onChange={(e) => setNewPattern(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          addRule();
                        }
                      }}
                      className="min-w-0 flex-1"
                      placeholder={t("*.example.com — добавить домен")}
                    />
                    <Button variant="secondary" size="xs" onClick={addRule} disabled={!newPatternTrimmed()}>
                      <Plus className="size-3" />
                      {t("Добавить")}
                    </Button>
                  </div>
                </div>
              </div>
            </div>
          </details>

          <p className="text-[11px] leading-relaxed text-[var(--fg-subtle)]">
            {t("TLS не расшифровывается и сертификаты не устанавливаются: подменяется только маршрут и внешний IP — именно он проверяется региональной блокировкой. Заголовки и machine-id внутри зашифрованного туннеля нечитаемы в принципе, и для снятия блокировки это не нужно.")}
          </p>
        </div>
      )}
    </div>
  );
};
