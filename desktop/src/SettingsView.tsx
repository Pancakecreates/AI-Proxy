import React, { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { FolderOpen, Save, Check, RefreshCw, Download, ExternalLink, Loader2, RotateCcw, Shield } from "lucide-react";
import type {
  AppSettings,
  AppUpdateInfo,
  BackendModelEntry,
  DevinMode,
  KiloFilterMode,
  OpenCodeFilterMode,
  ProcessModel,
  ShowToolsMode,
  SpeedMode,
  ThoughtLevel,
  ProxyMode,
  IdentityMode,
  UpdateDownloadState,
} from "./types";
import { Select } from "./Select";
import { BrandIcon } from "./BrandIcon";
import {
  Button,
  Input,
  NumberInput,
  PageHeader,
  Panel,
  PanelDescription,
  PanelHeader,
  PanelTitle,
  Switch,
} from "./components/ui";
import { useI18n } from "./i18n";
import { ProviderPathProbe, ProxySettingsPanel, SystemProxyPanel } from "./ExternalProvidersPanel";
import { RouterProxyPanel, defaultRouterRules } from "./RouterProxyPanel";
import { AppProxyPanel } from "./AppProxyPanel";

interface SettingsViewProps {
  settings: AppSettings;
  models: BackendModelEntry[];
  updateInfo: AppUpdateInfo | null;
  updateDownload: UpdateDownloadState | null;
  onStartUpdateDownload: () => Promise<void> | void;
  onRestartToUpdate: () => Promise<void> | void;
  onUpdateChecked: (info: AppUpdateInfo | null) => void;
  onSave: (next: AppSettings, restart: boolean) => Promise<void>;
  onToggleAutostart: (enabled: boolean) => Promise<void>;
}

const Field: React.FC<{ label: string; children: React.ReactNode; className?: string }> = ({
  label,
  children,
  className,
}) => (
  <div className={`space-y-1.5 ${className ?? ""}`}>
    <span className="block text-[11px] font-medium text-[var(--fg-muted)]">{label}</span>
    {children}
  </div>
);

const CLI_PROXY_PROVIDERS: { key: string; label: string; brand: string }[] = [
  { key: "devin", label: "Devin", brand: "devin" },
  { key: "antigravity", label: "Antigravity", brand: "gemini" },
  { key: "opencode", label: "OpenCode", brand: "opencode" },
  { key: "grok", label: "Grok Build", brand: "grok" },
  { key: "codex", label: "Codex", brand: "openai" },
  { key: "copilot", label: "GitHub Copilot", brand: "copilot" },
  { key: "cline", label: "Cline", brand: "cline" },
  { key: "mistral", label: "Mistral Vibe", brand: "mistral" },
  { key: "kimi", label: "Kimi", brand: "kimi" },
  { key: "hermes", label: "Hermes", brand: "hermes" },
  { key: "claude", label: "Claude Code", brand: "claude" },
  { key: "custom", label: "Custom ACP", brand: "agent" },
];

export const SettingsView: React.FC<SettingsViewProps> = ({
  settings,
  models,
  updateInfo,
  updateDownload,
  onStartUpdateDownload,
  onRestartToUpdate,
  onUpdateChecked,
  onSave,
  onToggleAutostart,
}) => {
  const { t } = useI18n();
  const [draft, setDraft] = useState<AppSettings>(settings);

  // Provider accounts for network overrides: generic providerAccounts
  // plus legacy antigravity accounts, deduplicated by id — same as AccountsView.
  const accountsForNetworkRows = (
    key: string,
  ): { id: string; label: string; email?: string | null; enabled?: boolean }[] => {
    const generic = (draft.providerAccounts?.[key] ?? []).map((a) => ({
      id: a.id,
      label: a.label,
      email: a.email,
      enabled: a.enabled,
    }));
    if (key !== "antigravity") return generic;
    const legacy = (draft.antigravityAccounts ?? []).map((a) => ({
      id: a.id,
      label: a.label,
      email: a.email,
      enabled: a.enabled,
    }));
    const ids = new Set(generic.map((a) => a.id));
    return [...generic, ...legacy.filter((a) => !ids.has(a.id))];
  };

  React.useEffect(() => {
    setDraft((d) => ({ ...d, theme: settings.theme, autostartOs: settings.autostartOs }));
  }, [settings.theme, settings.autostartOs]);
  const [saving, setSaving] = useState(false);
  const [savedToast, setSavedToast] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateMsg, setUpdateMsg] = useState<string | null>(null);
  const [updateErr, setUpdateErr] = useState<string | null>(null);

  const handleCheckUpdate = async () => {
    setCheckingUpdate(true);
    setUpdateErr(null);
    setUpdateMsg(null);
    try {
      const info = await invoke<AppUpdateInfo>("check_app_update");
      onUpdateChecked(info);
      setUpdateMsg(
        info.hasUpdate
          ? t("Найдена новая версия v{latest} (текущая v{current})", { latest: info.latestVersion, current: info.currentVersion }) +
              (info.isPrerelease ? ` · ${t("бета")}` : "")
          : t("Установлена актуальная версия v{current}", { current: info.currentVersion }),
      );
    } catch (e) {
      setUpdateErr(String(e));
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleDownloadUpdate = async () => {
    setUpdateErr(null);
    setUpdateMsg(null);
    await onStartUpdateDownload();
  };

  const handleRestartToUpdate = async () => {
    setUpdateErr(null);
    setUpdateMsg(null);
    await onRestartToUpdate();
  };

  const pickCwd = async () => {
    const dir = await open({ directory: true, multiple: false, defaultPath: draft.cwd }).catch(() => null);
    if (typeof dir === "string" && dir) {
      setDraft((d) => ({ ...d, cwd: dir }));
    }
  };

  const handleSave = async (restart: boolean) => {
    setSaving(true);
    try {
      await onSave(draft, restart);
      // Resync with the backend-normalized copy so the dirty flag clears
      // even when the backend canonicalizes values (trimming, nulls).
      const canonical = await invoke<AppSettings>("get_settings").catch(() => null);
      if (canonical) setDraft(canonical);
      setSavedToast(true);
      setTimeout(() => setSavedToast(false), 1800);
    } finally {
      setSaving(false);
    }
  };

  const dirty = React.useMemo(
    () => JSON.stringify(draft) !== JSON.stringify(settings),
    [draft, settings],
  );

  return (
    <div className="page-scroll">
      <div className="page-inner max-w-[880px]">
        <PageHeader
          title={t("Настройки")}
          description={t("Параметры HTTP-шлюзов, ACP-выполнения, внешнего вида и автозапуска.")}
        >
          <Button variant="primary" size="sm" onClick={() => handleSave(true)} disabled={saving}>
            {savedToast ? <Check className="size-3.5" /> : <Save className="size-3.5" />}
            <span>{savedToast ? t("Сохранено") : t("Сохранить и применить")}</span>
          </Button>
        </PageHeader>

        <Panel className="overflow-hidden">
          <PanelHeader>
            <PanelTitle>{t("Внешний вид и поведение")}</PanelTitle>
          </PanelHeader>
          <div className="space-y-4 p-4">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
              <Field label={t("Тема")}>
                <Select
                  value={draft.theme}
                  onChange={(v) => setDraft({ ...draft, theme: v as AppSettings["theme"] })}
                  options={[
                    { value: "auto", label: t("Авто") },
                    { value: "dark", label: t("Тёмная") },
                    { value: "light", label: t("Светлая") },
                  ]}
                />
              </Field>
              <Field label={t("Язык")}>
                <Select
                  value={draft.language || "auto"}
                  onChange={(v) => setDraft({ ...draft, language: v })}
                  options={[
                    { value: "auto", label: t("Авто") },
                    { value: "ru", label: "Русский" },
                    { value: "en", label: "English" },
                  ]}
                />
              </Field>
              <Field label={t("Акцентный цвет")}>
                <Select
                  value={draft.accent}
                  onChange={(v) => setDraft({ ...draft, accent: v as AppSettings["accent"] })}
                  options={[
                    { value: "copper", label: t("Оранжевый") },
                    { value: "emerald", label: t("Зелёный") },
                    { value: "cobalt", label: t("Синий") },
                    { value: "zinc", label: t("Серый") },
                  ]}
                />
              </Field>
              <Field label={t("Плотность интерфейса")}>
                <Select
                  value={draft.density}
                  onChange={(v) => setDraft({ ...draft, density: v as AppSettings["density"] })}
                  options={[
                    { value: "comfortable", label: t("Обычная") },
                    { value: "compact", label: t("Компактная") },
                  ]}
                />
              </Field>
              <Field label={t("Модель для названий чатов")}>
                {/* Clients generate the title over the same protocol and drag
                    the whole context along. Routing it to a free model saves
                    quota. */}
                <Select
                  value={draft.autoTitleModel ?? "off"}
                  onChange={(v) =>
                    setDraft({ ...draft, autoTitleModel: v === "off" ? null : v })
                  }
                  options={[
                    { value: "off", label: t("Как в чате (выкл.)") },
                    { value: "free", label: t("Любая бесплатная") },
                    ...models
                      .filter((m) => m.isFree)
                      .slice(0, 40)
                      .map((m) => ({ value: m.qualifiedId, label: `${m.displayName} · ${m.backendLabel}` })),
                  ]}
                />
              </Field>
            </div>

            <div className="grid grid-cols-1 gap-x-10 gap-y-0.5 border-t pt-2 sm:grid-cols-2">
              <Switch
                checked={draft.autostartOs}
                onCheckedChange={(val) => {
                  setDraft({ ...draft, autostartOs: val });
                  onToggleAutostart(val).catch(() => {});
                }}
                label={t("Запускать вместе с системой")}
              />
              <Switch
                checked={draft.autoStartProxy}
                onCheckedChange={(val) => setDraft({ ...draft, autoStartProxy: val })}
                label={t("Автозапуск прокси при старте")}
              />
              <Switch
                checked={draft.minimizeToTray}
                onCheckedChange={(val) => setDraft({ ...draft, minimizeToTray: val })}
                label={t("Сворачивать в системный трей")}
              />
              <Switch
                checked={draft.showThinkingInChat}
                onCheckedChange={(val) => setDraft({ ...draft, showThinkingInChat: val })}
                label={t("Раскрывать блок мыслей в плейграунде")}
              />
              <Switch
                checked={draft.checkUpdatesOnStart ?? true}
                onCheckedChange={(val) => setDraft({ ...draft, checkUpdatesOnStart: val })}
                label={t("Проверять обновления на GitHub")}
              />
              <Switch
                checked={draft.receiveBetaUpdates ?? false}
                onCheckedChange={(val) => setDraft({ ...draft, receiveBetaUpdates: val })}
                label={t("Получать бета-версии")}
              />
            </div>
          </div>
        </Panel>

        <Panel className="overflow-hidden">
          <PanelHeader className="items-start">
            <div className="min-w-0 flex-1">
              <PanelTitle>{t("Обновления приложения")}</PanelTitle>
              <PanelDescription>
                {t("Обновление скачивается в фоне. После перезапуска новая версия откроется автоматически. Токен, аккаунты и настройки сохраняются.")}
              </PanelDescription>
            </div>
            <div className="ml-auto flex shrink-0 items-center gap-1.5">
              <Button variant="secondary" size="xs" onClick={handleCheckUpdate} disabled={checkingUpdate}>
                {checkingUpdate ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : (
                  <RefreshCw className="size-3.5" />
                )}
                <span>{t("Проверить")}</span>
              </Button>
              {updateDownload?.ready ? (
                <Button variant="primary" size="xs" onClick={handleRestartToUpdate}>
                  <RotateCcw className="size-3.5" />
                  <span>{t("Перезапустить и обновить")}</span>
                </Button>
              ) : updateInfo?.hasUpdate ? (
                <Button
                  variant="primary"
                  size="xs"
                  onClick={handleDownloadUpdate}
                  disabled={Boolean(updateDownload?.downloading)}
                >
                  {updateDownload?.downloading ? (
                    <Loader2 className="size-3.5 animate-spin" />
                  ) : (
                    <Download className="size-3.5" />
                  )}
                  <span>
                    {updateDownload?.downloading
                      ? t("Скачивание…")
                      : t("Скачать обновление")}
                  </span>
                </Button>
              ) : null}
              {updateInfo?.releaseUrl && (
                <Button
                  variant="secondary"
                  size="icon-xs"
                  onClick={() => openUrl(updateInfo.releaseUrl).catch(() => {})}
                  title={t("Открыть на GitHub")}
                  aria-label={t("Открыть на GitHub")}
                >
                  <ExternalLink className="size-3" />
                </Button>
              )}
            </div>
          </PanelHeader>
          <div className="space-y-2 p-4">
            {(updateDownload?.downloading || updateDownload?.ready) && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between text-[11px] tabular-nums text-[var(--fg-muted)]">
                  <span>
                    {updateDownload.ready
                      ? t("Обновление скачано и готово к установке")
                      : t("Скачивание обновления…")}
                  </span>
                  <span>{Math.round(updateDownload.percent)}%</span>
                </div>
                <div className="progress-track">
                  <div
                    className="progress-fill"
                    style={{ width: `${Math.max(4, Math.min(100, updateDownload.percent))}%` }}
                  />
                </div>
              </div>
            )}
            {updateDownload?.ready && (
              <p className="text-[12px] text-[var(--success)]">
                {t("Версия v{version} скачана. Нажмите «Перезапустить и обновить» — приложение установит её и откроется заново.", { version: updateDownload.version })}
              </p>
            )}
            {updateDownload?.error && <p className="text-[12px] text-[var(--danger)]">{updateDownload.error}</p>}
            {updateDownload && !updateDownload.downloading && !updateDownload.ready && updateDownload.message && (
              <p className="text-[12px] text-[var(--fg-muted)]">{updateDownload.message}</p>
            )}
            {updateMsg && <p className="text-[12px] text-[var(--success)]">{updateMsg}</p>}
            {updateErr && <p className="text-[12px] text-[var(--danger)]">{updateErr}</p>}
            {!updateMsg && !updateErr && !updateDownload?.downloading && !updateDownload?.ready && (
              <p className="text-[11px] text-[var(--fg-subtle)]">
                {t("Проверка идёт через GitHub Releases. Перед установкой приложение закроет прокси.")}
              </p>
            )}
          </div>
        </Panel>

        <Panel className="overflow-hidden">
          <PanelHeader>
            <PanelTitle>{t("HTTP-шлюзы")}</PanelTitle>
          </PanelHeader>
          <div className="space-y-4 p-4">
            <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
              <Field label={t("Хост")}>
                <Input value={draft.host} onChange={(e) => setDraft({ ...draft, host: e.target.value })} />
              </Field>
              <Field label={t("Порт Anthropic")}>
                <NumberInput
                  value={draft.anthropicPort}
                  onChange={(v) => setDraft({ ...draft, anthropicPort: v })}
                  min={1024}
                  max={65535}
                  ariaLabel={t("Порт Anthropic")}
                />
              </Field>
              <Field label={t("Порт OpenAI и Codex")}>
                <NumberInput
                  value={draft.openaiPort}
                  onChange={(v) => setDraft({ ...draft, openaiPort: v })}
                  min={1024}
                  max={65535}
                  ariaLabel={t("Порт OpenAI и Codex")}
                />
              </Field>
              <Field label={t("API ключ")}>
                <Input
                  type="password"
                  value={draft.apiKey ?? ""}
                  onChange={(e) => setDraft({ ...draft, apiKey: e.target.value || null })}
                  placeholder={t("Без ключа")}
                />
              </Field>
            </div>
            <div className="grid grid-cols-1 gap-x-10 gap-y-0.5 border-t pt-2 sm:grid-cols-3">
              <Switch
                checked={draft.enableAnthropic}
                onCheckedChange={(val) => setDraft({ ...draft, enableAnthropic: val })}
                label="Anthropic API"
              />
              <Switch
                checked={draft.enableOpenai}
                onCheckedChange={(val) => setDraft({ ...draft, enableOpenai: val })}
                label="OpenAI API"
              />
              <Switch
                checked={draft.gatewayAliases}
                onCheckedChange={(val) => setDraft({ ...draft, gatewayAliases: val })}
                label={t("Алиасы Claude Desktop")}
              />
            </div>
          </div>
        </Panel>

        <Panel className="overflow-hidden">
          <PanelHeader className="flex-col items-start gap-0.5">
            <PanelTitle>{t("Движки ACP и модели")}</PanelTitle>
            <PanelDescription>
              {t("Таймаут считается по молчанию процесса: пока модель присылает мысли, текст или вызовы инструментов, запрос живёт.")}
            </PanelDescription>
          </PanelHeader>
          <div className="space-y-4 p-4">
            <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
              <Field label={t("Рабочая директория")} className="md:col-span-2">
                <div className="flex gap-1.5">
                  <Input
                    value={draft.cwd}
                    onChange={(e) => setDraft({ ...draft, cwd: e.target.value })}
                    className="flex-1"
                  />
                  <Button variant="secondary" size="icon-xs" onClick={pickCwd} aria-label={t("Выбрать директорию")}>
                    <FolderOpen className="size-3.5" />
                  </Button>
                </div>
              </Field>
              <Field label={t("Режим прав")}>
                <Select
                  value={draft.mode}
                  onChange={(v) => setDraft({ ...draft, mode: v as DevinMode })}
                  options={[
                    { value: "bypass", label: t("Без подтверждений") },
                    { value: "accept-edits", label: t("Принимать правки") },
                    { value: "smart", label: t("Умный") },
                    { value: "ask", label: t("Спрашивать") },
                    { value: "plan", label: t("План") },
                  ]}
                />
              </Field>
              <Field label={t("Усилие по умолчанию")}>
                <Select
                  value={draft.thoughtLevel ?? ""}
                  onChange={(v) =>
                    setDraft({ ...draft, thoughtLevel: (v || null) as ThoughtLevel | null })
                  }
                  options={[
                    { value: "", label: t("По выбору клиента") },
                    { value: "none", label: t("Выкл") },
                    { value: "minimal", label: t("Минимальное") },
                    { value: "low", label: t("Низкое") },
                    { value: "medium", label: t("Среднее") },
                    { value: "high", label: t("Высокое") },
                    { value: "xhigh", label: t("Очень высокое") },
                    { value: "max", label: t("Максимум") },
                  ]}
                />
              </Field>
              <Field label={t("Скорость")}>
                <Select
                  value={draft.speed ?? ""}
                  onChange={(v) => setDraft({ ...draft, speed: (v || null) as SpeedMode | null })}
                  options={[
                    { value: "", label: t("По умолчанию") },
                    { value: "standard", label: t("Стандартная") },
                    { value: "fast", label: t("Быстрая") },
                    { value: "ultrafast", label: t("Максимальная") },
                  ]}
                />
              </Field>
              <Field label={t("Ожидание модели, мин")}>
                <NumberInput
                  value={Math.max(1, Math.round((draft.requestTimeoutMs || 900_000) / 60_000))}
                  onChange={(mins) => setDraft({ ...draft, requestTimeoutMs: mins * 60_000 })}
                  min={1}
                  max={120}
                  ariaLabel={t("Ожидание модели в минутах")}
                />
              </Field>
              <Field label={t("Сессий на агента")}>
                {/* Every ACP session keeps its own CLI process and the MCP servers
                    that CLI spawned, so this is the main memory knob. */}
                <NumberInput
                  value={draft.maxSessions || 4}
                  onChange={(v) => setDraft({ ...draft, maxSessions: v })}
                  min={1}
                  max={32}
                  ariaLabel={t("Сессий на агента")}
                />
              </Field>
              <Field label={t("Простой сессии, мин")}>
                <NumberInput
                  value={Math.max(1, Math.round((draft.idleSessionTtlMs || 600_000) / 60_000))}
                  onChange={(mins) => setDraft({ ...draft, idleSessionTtlMs: mins * 60_000 })}
                  min={1}
                  max={720}
                  ariaLabel={t("Простой сессии в минутах")}
                />
              </Field>
              <Field label={t("Показ инструментов")}>
                <Select
                  value={draft.showTools}
                  onChange={(v) => setDraft({ ...draft, showTools: v as ShowToolsMode })}
                  options={[
                    { value: "thinking", label: t("В блоке мыслей") },
                    { value: "text", label: t("В тексте ответа") },
                    { value: "none", label: t("Скрывать") },
                  ]}
                />
              </Field>
              <Field label={t("Фильтр OpenCode")}>
                <Select
                  value={draft.opencodeFilter}
                  onChange={(v) => setDraft({ ...draft, opencodeFilter: v as OpenCodeFilterMode })}
                  options={[
                    { value: "go-free", label: t("Go и бесплатные") },
                    { value: "all", label: t("Все модели") },
                    { value: "custom", label: t("Свой список провайдеров") },
                  ]}
                />
              </Field>
              <Field label={t("Фильтр Kilo")}>
                <Select
                  value={draft.kiloFilter ?? "free-only"}
                  onChange={(v) => setDraft({ ...draft, kiloFilter: v as KiloFilterMode })}
                  options={[
                    { value: "free-only", label: t("Только бесплатные") },
                    { value: "all", label: t("Все модели") },
                  ]}
                />
              </Field>
              <Field label={t("Модель процесса Devin")}>
                <Select
                  value={draft.processModel}
                  onChange={(v) => setDraft({ ...draft, processModel: v as ProcessModel })}
                  options={[
                    { value: "in-process", label: "in-process" },
                    { value: "daemon", label: "daemon" },
                  ]}
                />
              </Field>
              <Field label={t("Ключ XAI для Grok")}>
                <Input
                  type="password"
                  value={draft.xaiApiKey ?? ""}
                  onChange={(e) => setDraft({ ...draft, xaiApiKey: e.target.value || null })}
                  placeholder={t("Или cached_token")}
                />
              </Field>
            </div>
            <div className="grid grid-cols-1 gap-x-10 gap-y-0.5 border-t pt-2 sm:grid-cols-2">
              <Switch
                checked={draft.flexEnabled ?? true}
                onCheckedChange={(val) => setDraft({ ...draft, flexEnabled: val })}
                label={t("Показывать модель Flex")}
              />
              <Switch
                checked={draft.debug}
                onCheckedChange={(val) => setDraft({ ...draft, debug: val })}
                label={t("Подробные debug-логи stderr и RPC")}
                className="max-w-sm"
              />
            </div>
            <ModelMapEditor
              value={draft.modelMap ?? {}}
              onChange={(modelMap) => setDraft({ ...draft, modelMap })}
            />
          </div>
        </Panel>

        <Panel className="overflow-hidden">
          <PanelHeader>
            <div className="space-y-1">
              <PanelTitle>{t("Сеть и прокси")}</PanelTitle>
              <PanelDescription>
                {t("Свой прокси используется для запросов AI-Proxy к провайдерам и для обхода блокировок приложениями. Для отдельного провайдера можно задать свой адрес ниже. Системный прокси Windows охватывает любые программы.")}
              </PanelDescription>
            </div>
          </PanelHeader>
          <div className="space-y-4 p-4">
            <ProxySettingsPanel
              value={draft.proxyUrl ?? ""}
              onChange={(v) => setDraft({ ...draft, proxyUrl: v.trim() ? v : null })}
            />
            <div className="border-t pt-3">
              <RouterProxyPanel
                enabled={draft.routerProxyEnabled ?? false}
                port={draft.routerProxyPort ?? 53131}
                allTraffic={draft.routerProxyAllTraffic ?? false}
                rules={draft.routerRules ?? defaultRouterRules}
                upstreamConfigured={Boolean(draft.proxyUrl?.trim())}
                onChange={(patch) => setDraft({ ...draft, ...patch })}
              />
            </div>
            <div className="border-t pt-3">
              <SystemProxyPanel proxyUrl={draft.proxyUrl ?? ""} />
            </div>
            <div className="border-t pt-3">
              <AppProxyPanel
                host={draft.host}
                routerPort={draft.routerProxyPort ?? 53131}
                routerEnabled={draft.routerProxyEnabled ?? false}
                anthropicPort={draft.anthropicPort}
                openaiPort={draft.openaiPort}
              />
            </div>
            <div className="border-t pt-3">
              <div className="mb-1 text-[11px] font-medium text-[var(--fg-muted)]">
                {t("Переопределения по провайдерам и аккаунтам")}
              </div>
              <div className="mb-2.5 text-[11px] leading-relaxed text-[var(--fg-subtle)]">
                {t("Цепочка: аккаунт → провайдер → глобальный прокси → напрямую. Подмена идентификаторов задаёт каждому профилю аккаунта собственный стабильный machine-id и маскирует отпечаток запросов самого AI-Proxy к провайдеру; содержимое зашифрованного трафика самих CLI она изменить не может, но для этого и не нужны патчи — всё работает на сетевом уровне и уровне профилей.")}
              </div>
              <div className="space-y-2.5">
                {CLI_PROXY_PROVIDERS.map(({ key, label, brand }) => {
                  const accounts = accountsForNetworkRows(key);
                  const row = (rowKey: string, rowLabel: string, isAccount: boolean) => {
                    const current = draft.providerProxies?.[rowKey];
                    const mode = current?.mode ?? "inherit";
                    const identity: IdentityMode = current?.identityMode ?? "inherit";
                    // Effective row path along the chain account → provider → global,
                    // mirroring net::resolve_provider_proxy on the backend.
                    const levelAnswer = (cfg: { mode: ProxyMode; proxyUrl: string | null } | undefined): string | undefined => {
                      if (!cfg) return undefined;
                      if (cfg.mode === "disabled") return "";
                      if (cfg.mode === "custom" && cfg.proxyUrl?.trim()) return cfg.proxyUrl.trim();
                      return undefined;
                    };
                    const providerPart = rowKey.split(":")[0] ?? rowKey;
                    const accountScoped = providerPart.length !== rowKey.length;
                    let effectiveProxy: string | undefined;
                    if (accountScoped) effectiveProxy = levelAnswer(draft.providerProxies?.[rowKey]);
                    if (effectiveProxy === undefined) effectiveProxy = levelAnswer(draft.providerProxies?.[providerPart]);
                    if (effectiveProxy === undefined) effectiveProxy = draft.proxyUrl?.trim() || "";
                    // An account row without its own override inherits the provider path —
                    // its badge would duplicate the provider's, so probes show only on
                    // accounts with their own setting (custom/disabled).
                    const accountHasOwnAnswer = isAccount && levelAnswer(draft.providerProxies?.[rowKey]) !== undefined;
                    const showProbe = !isAccount || accountHasOwnAnswer;
                    const setEntry = (patch: Partial<{ mode: ProxyMode; proxyUrl: string | null; identityMode: IdentityMode }>) => {
                      const next = { ...(draft.providerProxies ?? {}) };
                      const merged = {
                        mode: patch.mode ?? current?.mode ?? "inherit",
                        proxyUrl: patch.proxyUrl !== undefined ? patch.proxyUrl : current?.proxyUrl ?? null,
                        identityMode: patch.identityMode ?? current?.identityMode ?? "inherit",
                      };
                      if (merged.mode === "inherit" && merged.identityMode === "inherit") {
                        delete next[rowKey];
                      } else {
                        next[rowKey] = merged;
                      }
                      setDraft({ ...draft, providerProxies: next });
                    };
                    const proxyOptions = isAccount
                      ? [
                          { value: "inherit", label: t("Как у провайдера") },
                          { value: "disabled", label: t("Напрямую") },
                          { value: "custom", label: t("Свой прокси") },
                        ]
                      : [
                          { value: "inherit", label: t("Как глобально") },
                          { value: "disabled", label: t("Напрямую") },
                          { value: "custom", label: t("Свой прокси") },
                        ];
                    const identityOptions = isAccount
                      ? [
                          { value: "inherit", label: t("Подмена: как у провайдера") },
                          { value: "enabled", label: t("Подмена: вкл") },
                          { value: "disabled", label: t("Подмена: выкл") },
                        ]
                      : [
                          { value: "inherit", label: t("Подмена: выкл") },
                          { value: "enabled", label: t("Подмена: вкл") },
                        ];
                    const identityValue = !isAccount && identity === "disabled" ? "inherit" : identity;
                    return (
                      <div key={rowKey} className={`flex flex-wrap items-center gap-x-2 gap-y-1.5 ${isAccount ? "pl-5" : ""}`}>
                        <span className={`flex w-36 shrink-0 items-center gap-1.5 text-[12px] ${isAccount ? "text-[var(--fg-muted)]" : "text-[var(--fg)]"}`}>
                          {isAccount ? (
                            <span className="truncate pl-0.5">{rowLabel}</span>
                          ) : (
                            <>
                              <BrandIcon brand={brand} size={14} />
                              <span className="truncate">{rowLabel}</span>
                            </>
                          )}
                        </span>
                        <Select
                          value={mode}
                          onChange={(m) => setEntry({ mode: m as ProxyMode })}
                          ariaLabel={t("Прокси для {label}", { label: rowLabel })}
                          className="w-36"
                          options={proxyOptions}
                        />
                        {mode === "custom" && (
                          <>
                            <Input
                              value={current?.proxyUrl ?? ""}
                              onChange={(e) => setEntry({ mode: "custom", proxyUrl: e.target.value.trim() ? e.target.value.trim() : null })}
                              placeholder="http://host:8080"
                              className="min-w-36 flex-1"
                            />
                          </>
                        )}
                        {showProbe && (
                          <ProviderPathProbe providerKey={rowKey} proxyUrl={effectiveProxy} />
                        )}
                        <span className="ml-auto flex items-center gap-1">
                          <Shield className="size-3 text-[var(--fg-subtle)]" />
                          <Select
                            value={identityValue}
                            onChange={(m) => setEntry({ identityMode: m as IdentityMode })}
                            ariaLabel={t("Подмена идентификаторов для {label}", { label: rowLabel })}
                            className="w-44"
                            options={identityOptions}
                          />
                        </span>
                      </div>
                    );
                  };
                  return (
                    <div key={key} className="space-y-1.5">
                      {row(key, label, false)}
                      {accounts
                        .filter((a) => a.enabled !== false)
                        .map((a) => row(`${key}:${a.id}`, a.email || a.label, true))}
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        </Panel>
      </div>

      {dirty && (
        <div className="animate-savebar sticky bottom-3 z-20 mx-auto flex w-fit max-w-[calc(100%-2rem)] items-center gap-2.5 rounded-[10px] bg-[var(--bg-elevated)] px-3.5 py-2 shadow-[var(--shadow-popover)]">
          <span className="text-[12px] text-[var(--fg-muted)]">{t("Есть несохранённые изменения")}</span>
          <Button variant="ghost" size="xs" onClick={() => setDraft(settings)} disabled={saving}>
            {t("Сбросить")}
          </Button>
          <Button variant="primary" size="xs" onClick={() => handleSave(true)} disabled={saving}>
            {savedToast ? <Check className="size-3" /> : <Save className="size-3" />}
            <span>{savedToast ? t("Сохранено") : t("Сохранить и применить")}</span>
          </Button>
        </div>
      )}
    </div>
  );
};


// Model id remap editor: one line per rule "incoming-id = target-id".
// Invalid lines stay in the text but never reach the settings.
const ModelMapEditor: React.FC<{
  value: Record<string, string>;
  onChange: (next: Record<string, string>) => void;
}> = ({ value, onChange }) => {
  const { t } = useI18n();
  const serialize = (map: Record<string, string>) =>
    Object.keys(map).sort().map((k) => `${k} = ${map[k]}`).join("\n");
  const [text, setText] = useState(() => serialize(value));
  const [invalidCount, setInvalidCount] = useState(0);
  const textRef = useRef(text);
  textRef.current = text;

  const parse = (raw: string): { map: Record<string, string>; invalid: number } => {
    const map: Record<string, string> = {};
    let invalid = 0;
    for (const line of raw.split("\n")) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      const eq = trimmed.indexOf("=");
      if (eq <= 0) { invalid += 1; continue; }
      const from = trimmed.slice(0, eq).trim();
      const to = trimmed.slice(eq + 1).trim();
      if (!from || !to) { invalid += 1; continue; }
      map[from] = to;
    }
    return { map, invalid };
  };

  // The settings draft can be replaced from outside (Reset, reload): the text
  // area has to follow the incoming map instead of keeping its own copy.
  useEffect(() => {
    const incoming = serialize(value);
    if (incoming !== serialize(parse(textRef.current).map)) {
      setText(incoming);
      setInvalidCount(0);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value]);

  return (
    <div className="border-t pt-3">
      <div className="mb-1 text-[11px] font-medium text-[var(--fg-muted)]">
        {t("Подмена id моделей")}
      </div>
      <div className="mb-2 text-[11px] leading-relaxed text-[var(--fg-subtle)]">
        {t("Формат строки: «запрошенный-id = реальный-id». Срабатывает до маршрутизации; регистр и датированный суффикс ревизии (claude-…-20250929) не важны. Например: claude-sonnet-4-5 = opencode/big-pickle — все запросы Sonnet уйдут в бесплатную модель.")}
      </div>
      <textarea
        value={text}
        onChange={(e) => {
          const raw = e.target.value;
          setText(raw);
          const { map, invalid } = parse(raw);
          setInvalidCount(invalid);
          onChange(map);
        }}
        spellCheck={false}
        rows={Math.max(2, Math.min(8, text.split("\n").length + 1))}
        placeholder={"claude-sonnet-4-5 = opencode/big-pickle\nclaude-opus-4-5 = flex"}
        className="w-full rounded-md border border-[var(--border)] bg-[var(--bg-inset,var(--bg))] px-2 py-1.5 font-mono text-[11px] leading-relaxed text-[var(--fg)] placeholder:text-[var(--fg-subtle)] focus:outline-none focus:ring-1 focus:ring-[var(--accent)]"
      />
      <div className="mt-1 flex items-center justify-between text-[10px] text-[var(--fg-subtle)]">
        <span>{t("Активных правил: {n}", { n: Object.keys(value).length })}</span>
        {invalidCount > 0 && (
          <span className="text-amber-500">{t("Строк без «=»: {n} — игнорируются", { n: invalidCount })}</span>
        )}
      </div>
    </div>
  );
};
