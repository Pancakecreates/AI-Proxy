import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { CheckCircle2, AlertCircle, Loader2, Pencil, Plus, Trash2, Globe, MonitorCog } from "lucide-react";
import type {
  AppSettings,
  ExternalApiFormat,
  ExternalManualModel,
  ExternalProviderConfig,
  ProxyMode,
  SystemProxyState,
} from "./types";
import { BrandIcon, hasBrandIcon, resolveBackendBrand } from "./BrandIcon";
import { useI18n } from "./i18n";
import {
  Button,
  Input,
  NumberInput,
  Panel,
  PanelDescription,
  PanelHeader,
  PanelTitle,
  Segmented,
  Switch,
  cn,
} from "./components/ui";

interface ExternalProvidersPanelProps {
  settings: AppSettings;
  onSaveSettings: (next: AppSettings, restart?: boolean) => Promise<void>;
}

interface TestResult {
  modelsCount: number;
  sampleModels: string[];
  latencyMs: number;
}

interface DraftState {
  id: string;
  displayName: string;
  baseUrl: string;
  apiKey: string;
  apiFormat: ExternalApiFormat;
  manualModels: ExternalManualModel[];
  proxyMode: ProxyMode;
  proxyUrl: string;
  maxOutputTokens: number | null;
  conversationMemory: boolean;
  freeOnly: boolean;
  extraHeadersText: string;
}

const emptyDraft = (): DraftState => ({
  id: "",
  displayName: "",
  baseUrl: "",
  apiKey: "",
  apiFormat: "openai",
  manualModels: [],
  proxyMode: "inherit",
  proxyUrl: "",
  maxOutputTokens: null,
  conversationMemory: false,
  freeOnly: false,
  extraHeadersText: "",
});

function parseHeaders(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split("\n")) {
    const idx = line.indexOf(":");
    if (idx <= 0) continue;
    const key = line.slice(0, idx).trim();
    const value = line.slice(idx + 1).trim();
    if (key) out[key] = value;
  }
  return out;
}

function headersToText(headers: Record<string, string>): string {
  return Object.entries(headers)
    .map(([k, v]) => `${k}: ${v}`)
    .join("\n");
}

function draftFromConfig(cfg: ExternalProviderConfig): DraftState {
  return {
    id: cfg.id,
    displayName: cfg.displayName,
    baseUrl: cfg.baseUrl,
    apiKey: cfg.apiKey ?? "",
    apiFormat: cfg.apiFormat ?? "openai",
    manualModels: (cfg.manualModels ?? []).map((m) => ({ id: m.id, name: m.name ?? "" })),
    proxyMode: cfg.proxyMode,
    proxyUrl: cfg.proxyUrl ?? "",
    maxOutputTokens: cfg.maxOutputTokens,
    conversationMemory: cfg.conversationMemory ?? false,
    freeOnly: cfg.freeOnly ?? false,
    extraHeadersText: headersToText(cfg.extraHeaders ?? {}),
  };
}

function cleanManualModels(models: ExternalManualModel[]): ExternalManualModel[] {
  const out: ExternalManualModel[] = [];
  const seen = new Set<string>();
  for (const m of models) {
    const id = m.id.trim();
    if (!id) continue;
    const key = id.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    const name = (m.name ?? "").trim();
    out.push({ id, name: name || null });
  }
  return out;
}

function configFromDraft(draft: DraftState, enabled: boolean): ExternalProviderConfig {
  const id =
    draft.id ||
    draft.displayName
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") ||
    `provider-${Date.now()}`;
  return {
    id,
    displayName: draft.displayName.trim() || id,
    baseUrl: draft.baseUrl.trim(),
    apiKey: draft.apiKey.trim() || null,
    enabled,
    apiFormat: draft.apiFormat,
    manualModels: cleanManualModels(draft.manualModels),
    proxyMode: draft.proxyMode,
    proxyUrl: draft.proxyUrl.trim() || null,
    extraHeaders: parseHeaders(draft.extraHeadersText),
    maxOutputTokens: draft.maxOutputTokens && draft.maxOutputTokens > 0 ? draft.maxOutputTokens : null,
    conversationMemory: draft.conversationMemory,
    freeOnly: draft.freeOnly,
  };
}

export const ExternalProvidersPanel: React.FC<ExternalProvidersPanelProps> = ({
  settings,
  onSaveSettings,
}) => {
  const { t } = useI18n();
  const providers = settings.externalProviders ?? [];
  const [draft, setDraft] = useState<DraftState | null>(null);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<TestResult | null>(null);
  const [testError, setTestError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const persist = async (next: ExternalProviderConfig[]) => {
    setSaving(true);
    setError(null);
    try {
      await onSaveSettings({ ...settings, externalProviders: next }, true);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const startEdit = (cfg?: ExternalProviderConfig) => {
    setTestResult(null);
    setTestError(null);
    setDraft(cfg ? draftFromConfig(cfg) : emptyDraft());
  };

  const saveDraft = async () => {
    if (!draft) return;
    if (!draft.displayName.trim()) {
      setTestError(t("Укажите название провайдера"));
      return;
    }
    if (!draft.baseUrl.trim()) {
      setTestError(t("Укажите base URL"));
      return;
    }
    const existing = providers.find((p) => p.id === draft.id);
    const cfg = configFromDraft(draft, existing?.enabled ?? true);
    const rest = providers.filter((p) => p.id !== cfg.id);
    await persist([...rest, cfg]);
    setDraft(null);
  };

  const remove = async (id: string) => {
    await persist(providers.filter((p) => p.id !== id));
  };

  const toggle = async (cfg: ExternalProviderConfig, enabled: boolean) => {
    await persist(providers.map((p) => (p.id === cfg.id ? { ...p, enabled } : p)));
  };

  const runTest = async () => {
    if (!draft) return;
    setTesting(true);
    setTestResult(null);
    setTestError(null);
    try {
      const cfg = configFromDraft(draft, true);
      const result = await invoke<TestResult>("test_external_provider", { config: cfg });
      setTestResult(result);
    } catch (e) {
      setTestError(String(e));
    } finally {
      setTesting(false);
    }
  };

  return (
    <Panel>
      <PanelHeader>
        <div>
          <PanelTitle>{t("Сторонние API")}</PanelTitle>
          <PanelDescription>
            {t("OpenAI- и Anthropic-совместимые провайдеры по base URL и ключу: Anthropic, OpenRouter, Together, локальные серверы и другие. Внутренний Claude-ID выдаётся автоматически; модели берутся из /models или задаются вручную.")}
          </PanelDescription>
        </div>
        {!draft && (
          <Button variant="secondary" size="sm" onClick={() => startEdit()}>
            <Plus size={14} />
            {t("Добавить")}
          </Button>
        )}
      </PanelHeader>

      {error && (
        <div className="mt-3 flex items-start gap-2 rounded-md border border-[var(--danger)]/30 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
          <AlertCircle size={14} className="mt-px shrink-0" />
          <span>{error}</span>
        </div>
      )}

      {providers.length === 0 && !draft && (
        <div className="mt-3 rounded-md border border-dashed border-[var(--border)] px-4 py-6 text-center text-xs text-[var(--fg-muted)]">
          {t("Нет подключённых провайдеров. Добавьте первый — например, OpenRouter или локальный LM Studio.")}
        </div>
      )}

      {providers.length > 0 && (
        <div className="mt-3 divide-y divide-[var(--border)] rounded-md bg-[var(--bg-subtle)]">
          {providers.map((p) => {
            const brand = resolveBackendBrand("external", p.displayName, p.id, p.baseUrl);
            return (
            <div key={p.id} className="flex items-center gap-3 px-3 py-2.5">
              {hasBrandIcon(brand) ? (
                <BrandIcon brand={brand} size={18} />
              ) : (
                <Globe size={15} className="shrink-0 text-[var(--fg-muted)]" />
              )}
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <span className="truncate text-sm font-medium text-[var(--fg)]">{p.displayName}</span>
                  <span className="shrink-0 rounded bg-[var(--bg)] px-1.5 py-0.5 text-[10px] font-medium uppercase tracking-wide text-[var(--fg-muted)]">
                    {(p.apiFormat ?? "openai") === "anthropic" ? "Anthropic" : "OpenAI"}
                  </span>
                </div>
                <div className="truncate text-xs text-[var(--fg-muted)]">
                  {p.baseUrl}
                  {(p.manualModels?.length ?? 0) > 0 && ` · ${p.manualModels!.length} ${t("вручную")}`}
                </div>
              </div>
              <div className="flex items-center gap-1.5">
                <Switch
                  checked={p.enabled}
                  onCheckedChange={(v) => toggle(p, v)}
                  disabled={saving}
                />
                <Button variant="ghost" size="sm" onClick={() => startEdit(p)} disabled={saving}>
                  <Pencil size={13} />
                </Button>
                <Button variant="ghost" size="sm" onClick={() => remove(p.id)} disabled={saving}>
                  <Trash2 size={13} className="text-[var(--danger)]" />
                </Button>
              </div>
            </div>
            );
          })}
        </div>
      )}

      {draft && (
        <div className="mt-3 rounded-md bg-[var(--bg-subtle)] p-4">
          <div className="grid grid-cols-2 gap-3">
            <div className="col-span-2">
              <span className="mb-1 block text-xs text-[var(--fg-muted)]">{t("Формат API")}</span>
              <Segmented
                value={draft.apiFormat}
                onChange={(v) => setDraft({ ...draft, apiFormat: v as ExternalApiFormat })}
                options={[
                  { value: "openai", label: "OpenAI (/chat/completions)" },
                  { value: "anthropic", label: "Anthropic (/v1/messages)" },
                ]}
              />
            </div>
            <label className="block">
              <span className="mb-1 block text-xs text-[var(--fg-muted)]">{t("Название")}</span>
              <Input
                value={draft.displayName}
                onChange={(e) => setDraft({ ...draft, displayName: e.target.value })}
                placeholder={draft.apiFormat === "anthropic" ? "Anthropic" : "OpenRouter"}
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-xs text-[var(--fg-muted)]">Base URL</span>
              <Input
                value={draft.baseUrl}
                onChange={(e) => setDraft({ ...draft, baseUrl: e.target.value })}
                placeholder={
                  draft.apiFormat === "anthropic"
                    ? "https://api.anthropic.com/v1"
                    : "https://openrouter.ai/api/v1"
                }
              />
            </label>
            <label className="col-span-2 block">
              <span className="mb-1 block text-xs text-[var(--fg-muted)]">{t("API-ключ")}</span>
              <Input
                type="password"
                value={draft.apiKey}
                onChange={(e) => setDraft({ ...draft, apiKey: e.target.value })}
                placeholder={draft.apiFormat === "anthropic" ? "sk-ant-..." : "sk-or-..."}
              />
            </label>
            <div className="col-span-2">
              <span className="mb-1 block text-xs text-[var(--fg-muted)]">{t("Прокси")}</span>
              <Segmented
                value={draft.proxyMode}
                onChange={(v) => setDraft({ ...draft, proxyMode: v as ProxyMode })}
                options={[
                  { value: "inherit", label: t("Как везде") },
                  { value: "disabled", label: t("Напрямую") },
                  { value: "custom", label: t("Свой") },
                ]}
              />
              {draft.proxyMode === "custom" && (
                <Input
                  className="mt-2"
                  value={draft.proxyUrl}
                  onChange={(e) => setDraft({ ...draft, proxyUrl: e.target.value })}
                  placeholder={t("http://user:pass@host:port или socks5://host:port")}
                />
              )}
            </div>
            <label className="block">
              <span className="mb-1 block text-xs text-[var(--fg-muted)]">
                {t("Лимит ответа, токены")} <span className="text-[var(--fg-subtle)]">{t("(0 — без лимита)")}</span>
              </span>
              <NumberInput
                value={draft.maxOutputTokens ?? 0}
                onChange={(v) => setDraft({ ...draft, maxOutputTokens: v })}
                min={0}
                max={200000}
                step={1024}
              />
            </label>
            <label className="flex items-start gap-2 pt-5">
              <input
                type="checkbox"
                checked={draft.conversationMemory}
                onChange={(e) => setDraft({ ...draft, conversationMemory: e.target.checked })}
                className="mt-0.5"
              />
              <span className="text-xs text-[var(--fg-muted)]">
                {t("Память диалогов")}{" "}
                <span className="text-[var(--fg-subtle)]">
                  {t("(append-only история для префиксного кэша; перестраивает запросы, включайте осознанно)")}
                </span>
              </span>
            </label>
            <label className="flex items-start gap-2 pt-5">
              <input
                type="checkbox"
                checked={draft.freeOnly}
                onChange={(e) => setDraft({ ...draft, freeOnly: e.target.checked })}
                className="mt-0.5"
              />
              <span className="text-xs text-[var(--fg-muted)]">
                {t("Только бесплатные модели")}{" "}
                <span className="text-[var(--fg-subtle)]">
                  {t("(только чат-модели с нулевой ценой из /models; промо-цены могут стать платными)")}
                </span>
              </span>
            </label>
            <label className="block">
              <span className="mb-1 block text-xs text-[var(--fg-muted)]">
                {t("Доп. заголовки")} <span className="text-[var(--fg-subtle)]">{t("(необязательно)")}</span>
              </span>
              <textarea
                value={draft.extraHeadersText}
                onChange={(e) => setDraft({ ...draft, extraHeadersText: e.target.value })}
                placeholder={"X-Title: My App"}
                rows={2}
                className="w-full rounded-md border border-[var(--border)] bg-[var(--bg)] px-2.5 py-1.5 text-xs text-[var(--fg)] outline-none focus:border-[var(--accent)]"
              />
            </label>
            <div className="col-span-2">
              <div className="mb-1 flex items-center justify-between gap-2">
                <span className="text-xs text-[var(--fg-muted)]">
                  {t("Модели вручную")} <span className="text-[var(--fg-subtle)]">{t("(если /models не отдаёт список)")}</span>
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() =>
                    setDraft({
                      ...draft,
                      manualModels: [...draft.manualModels, { id: "", name: "" }],
                    })
                  }
                >
                  <Plus size={12} />
                  {t("Добавить модель")}
                </Button>
              </div>
              {draft.manualModels.length > 0 && (
                <div className="space-y-2">
                  {draft.manualModels.map((m, idx) => (
                    <div key={idx} className="flex items-center gap-2">
                      <Input
                        value={m.id}
                        onChange={(e) => {
                          const next = [...draft.manualModels];
                          next[idx] = { id: e.target.value, name: m.name ?? "" };
                          setDraft({ ...draft, manualModels: next });
                        }}
                        placeholder={
                          draft.apiFormat === "anthropic" ? "claude-sonnet-4-5" : "gpt-4o"
                        }
                        className="flex-1"
                      />
                      <Input
                        value={m.name ?? ""}
                        onChange={(e) => {
                          const next = [...draft.manualModels];
                          next[idx] = { id: m.id, name: e.target.value };
                          setDraft({ ...draft, manualModels: next });
                        }}
                        placeholder={t("Название (необязательно)")}
                        className="flex-1"
                      />
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => {
                          setDraft({
                            ...draft,
                            manualModels: draft.manualModels.filter((_, i) => i !== idx),
                          });
                        }}
                      >
                        <Trash2 size={13} className="text-[var(--danger)]" />
                      </Button>
                    </div>
                  ))}
                </div>
              )}
              <p className="mt-1 text-[11px] text-[var(--fg-subtle)]">
                {t("Внутренний Claude-ID (claude-fable-acp-…) прокси сгенерирует автоматически.")}
              </p>
            </div>
          </div>

          {testResult && (
            <div className="mt-3 flex items-start gap-2 rounded-md border border-[var(--success)]/30 bg-[var(--success-soft)] px-3 py-2 text-xs text-[var(--success)]">
              <CheckCircle2 size={14} className="mt-px shrink-0" />
              <span>
                {t("Подключение работает: {count} моделей за {latency} мс.", { count: testResult.modelsCount, latency: testResult.latencyMs })}
                {testResult.sampleModels.length > 0 && (
                  <span className="block mt-0.5 text-[var(--fg-muted)]">
                    {testResult.sampleModels.join(", ")}
                    {testResult.modelsCount > testResult.sampleModels.length ? ", …" : ""}
                  </span>
                )}
              </span>
            </div>
          )}
          {testError && (
            <div className="mt-3 flex items-start gap-2 rounded-md border border-[var(--danger)]/30 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
              <AlertCircle size={14} className="mt-px shrink-0" />
              <span>{testError}</span>
            </div>
          )}

          <div className="mt-4 flex items-center gap-2">
            <Button
              variant="primary"
              size="sm"
              onClick={saveDraft}
              disabled={saving || testing}
            >
              {t("Сохранить")}
            </Button>
            <Button variant="secondary" size="sm" onClick={runTest} disabled={testing || saving}>
              {testing && <Loader2 size={13} className="animate-spin" />}
              {t("Проверить подключение")}
            </Button>
            <Button variant="ghost" size="sm" onClick={() => setDraft(null)} disabled={saving}>
              {t("Отмена")}
            </Button>
          </div>
        </div>
      )}
    </Panel>
  );
};

interface ProxySettingsPanelProps {
  value: string;
  onChange: (value: string) => void;
}

interface ProxyTestResult {
  latencyMs: number;
  externalIp: string | null;
  country?: string | null;
  providerStatus?: number | null;
  geoBlocked?: boolean | null;
  providerReachable?: boolean | null;
}

export type { ProxyTestResult };

export const ProxySettingsPanel: React.FC<ProxySettingsPanelProps> = ({ value, onChange }) => {
  const { t } = useI18n();
  const [testing, setTesting] = useState(false);
  const [result, setResult] = useState<ProxyTestResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const test = async () => {
    const url = value.trim();
    if (!url) {
      setError(t("Введите адрес прокси для проверки"));
      setResult(null);
      return;
    }
    setTesting(true);
    setResult(null);
    setError(null);
    try {
      const r = await invoke<ProxyTestResult>("test_proxy_connection", { proxyUrl: url });
      setResult(r);
    } catch (e) {
      setError(String(e));
    } finally {
      setTesting(false);
    }
  };

  return (
    <div>
      <div className="flex items-end gap-2">
        <label className="flex-1 block">
          <span className="mb-1 block text-xs text-[var(--fg-muted)]">
            {t("Свой HTTP-прокси")} <span className="text-[var(--fg-subtle)]">{t("(пусто — напрямую)")}</span>
          </span>
          <Input
            value={value}
            onChange={(e) => {
              onChange(e.target.value);
              setResult(null);
              setError(null);
            }}
            placeholder={t("http://user:pass@host:8080 или socks5://127.0.0.1:1080")}
          />
        </label>
        <Button variant="secondary" size="sm" onClick={test} disabled={testing}>
          {testing && <Loader2 size={13} className="animate-spin" />}
          {t("Проверить")}
        </Button>
      </div>
      <p className="mt-1.5 text-[11px] text-[var(--fg-subtle)]">
        {t("HTTP, HTTPS или SOCKS5: используется для запросов AI-Proxy к провайдерам и для обхода блокировок приложениями. Локальные адреса всегда идут напрямую.")}
      </p>
      {result && (
        <div className="mt-2 flex items-start gap-2 rounded-md border border-[var(--success)]/30 bg-[var(--success-soft)] px-3 py-2 text-xs text-[var(--success)]">
          <CheckCircle2 size={14} className="mt-px shrink-0" />
          <span>
            {t("Прокси работает: ответ за {latency} мс", { latency: result.latencyMs })}
            {result.externalIp ? t(", внешний IP {ip}", { ip: result.externalIp }) : ""}
            {result.country ? t(" ({country})", { country: result.country }) : ""}.
          </span>
        </div>
      )}
      {error && (
        <div className="mt-2 flex items-start gap-2 rounded-md border border-[var(--danger)]/30 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
          <AlertCircle size={14} className="mt-px shrink-0" />
          <span>{error}</span>
        </div>
      )}
    </div>
  );
};

type InlineTestState = "idle" | "testing" | "ok" | "fail";

// Compact per-row proxy check used next to provider override inputs.
// Result is short-lived: editing the URL resets back to idle.
export const ProxyTestButton: React.FC<{ proxyUrl: string; provider?: string }> = ({ proxyUrl, provider }) => {
  const { t } = useI18n();
  const [state, setState] = useState<InlineTestState>("idle");
  const [detail, setDetail] = useState<string | null>(null);

  useEffect(() => {
    setState("idle");
    setDetail(null);
  }, [proxyUrl]);

  const test = async () => {
    const url = proxyUrl.trim();
    if (!url) {
      setState("fail");
      setDetail(t("Введите адрес прокси для проверки"));
      return;
    }
    setState("testing");
    setDetail(null);
    try {
      const r = await invoke<ProxyTestResult>("test_proxy_connection", { proxyUrl: url, provider: provider ?? null });
      const cc = r.country ? ` (${r.country})` : "";
      const base = r.externalIp
        ? t("Прокси работает: ответ за {latency} мс, внешний IP {ip}", { latency: r.latencyMs, ip: r.externalIp }) + cc
        : t("Прокси работает: ответ за {latency} мс", { latency: r.latencyMs });
      if (r.geoBlocked) {
        setState("fail");
        setDetail(base + t(", но провайдер отвечает региональной блокировкой — нужен прокси другой страны"));
      } else if (r.providerReachable === false) {
        setState("fail");
        setDetail(base + t(", но хост провайдера через него недоступен"));
      } else {
        setState("ok");
        setDetail(r.providerStatus ? base + t("; хост провайдера доступен") : base);
      }
    } catch (e) {
      setState("fail");
      setDetail(String(e));
    }
  };

  const title = detail ?? t("Проверить прокси");
  return (
    <Button
      variant={state === "ok" ? "secondary" : state === "fail" ? "danger" : "ghost"}
      size="xs"
      onClick={test}
      disabled={state === "testing"}
      title={title}
      aria-label={title}
      className={cn(state === "ok" && "text-[var(--success)]")}
    >
      {state === "testing" ? (
        <Loader2 size={12} className="animate-spin" />
      ) : state === "ok" ? (
        <CheckCircle2 size={12} />
      ) : state === "fail" ? (
        <AlertCircle size={12} />
      ) : null}
      {t("Проверить")}
    </Button>
  );
};

type PathProbeState =
  | { kind: "testing" }
  | { kind: "ok"; country: string | null; latencyMs: number; ip: string | null }
  | { kind: "geo"; country: string | null }
  | { kind: "unreachable" }
  | { kind: "fail"; message: string };

// Automatic probe of the provider path: on row appearance and after the
// effective path changes, checks provider host reachability (via proxy or
// direct) and compactly shows exit country, regional block or unreachability —
// before the user hits an opaque error on a real request. Click reruns the probe.
export const ProviderPathProbe: React.FC<{ providerKey: string; proxyUrl: string }> = ({ providerKey, proxyUrl }) => {
  const { t } = useI18n();
  const [state, setState] = useState<PathProbeState>({ kind: "testing" });
  const [nonce, setNonce] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setState({ kind: "testing" });
    const timer = setTimeout(async () => {
      try {
        const r = await invoke<ProxyTestResult>("test_proxy_connection", {
          proxyUrl: proxyUrl.trim(),
          provider: providerKey,
        });
        if (cancelled) return;
        if (r.geoBlocked) {
          setState({ kind: "geo", country: r.country ?? null });
        } else if (r.providerReachable === false) {
          setState({ kind: "unreachable" });
        } else {
          setState({ kind: "ok", country: r.country ?? null, latencyMs: r.latencyMs, ip: r.externalIp ?? null });
        }
      } catch (e) {
        if (!cancelled) setState({ kind: "fail", message: String(e) });
      }
    }, 700);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [providerKey, proxyUrl, nonce]);

  const direct = proxyUrl.trim() === "";
  const via = direct ? t("напрямую") : t("через прокси");
  const retry = () => setNonce((n) => n + 1);

  const base = "inline-flex shrink-0 cursor-default select-none items-center gap-1 rounded-[5px] px-1.5 py-0.5 text-[10px] font-medium";
  if (state.kind === "testing") {
    return (
      <span className={cn(base, "text-[var(--fg-subtle)]")} title={t("Проверяем путь {via}…", { via })}>
        <Loader2 size={10} className="animate-spin" />
      </span>
    );
  }
  if (state.kind === "ok") {
    return (
      <button
        type="button"
        onClick={retry}
        className={cn(base, "bg-[var(--success-soft)] text-[var(--success)]")}
        title={t("Хост провайдера доступен {via}{country} — ответ за {latency} мс{ip}. Нажмите, чтобы перепроверить.", {
          via,
          country: state.country ? t(", выход: {country}", { country: state.country }) : "",
          latency: state.latencyMs,
          ip: state.ip ? `, IP ${state.ip}` : "",
        })}
      >
        <CheckCircle2 size={10} />
        {state.country ?? t("ок")}
      </button>
    );
  }
  if (state.kind === "geo") {
    return (
      <button
        type="button"
        onClick={retry}
        className={cn(base, "bg-[var(--danger-soft)] text-[var(--danger)]")}
        title={t("Провайдер отвечает региональной блокировкой {via}{country} — нужен прокси другой страны. Нажмите, чтобы перепроверить.", {
          via,
          country: state.country ? t(", выход: {country}", { country: state.country }) : "",
        })}
      >
        <AlertCircle size={10} />
        {t("гео-блок")}
      </button>
    );
  }
  if (state.kind === "unreachable") {
    return (
      <button
        type="button"
        onClick={retry}
        className={cn(base, "bg-[var(--danger-soft)] text-[var(--danger)]")}
        title={t("Хост провайдера недоступен {via}. Нажмите, чтобы перепроверить.", { via })}
      >
        <AlertCircle size={10} />
        {t("недоступен")}
      </button>
    );
  }
  return (
    <button
      type="button"
      onClick={retry}
      className={cn(base, "text-[var(--fg-subtle)]")}
      title={state.message}
    >
      <AlertCircle size={10} />
      {t("нет пути")}
    </button>
  );
};

interface SystemProxyPanelProps {
  proxyUrl: string;
}

export const SystemProxyPanel: React.FC<SystemProxyPanelProps> = ({ proxyUrl }) => {
  const { t } = useI18n();
  const [state, setState] = useState<SystemProxyState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [ok, setOk] = useState<string | null>(null);

  useEffect(() => {
    invoke<SystemProxyState>("get_system_proxy_state")
      .then(setState)
      .catch((e) => setError(String(e)));
  }, []);

  const run = async (command: "apply_system_proxy" | "restore_system_proxy") => {
    setBusy(true);
    setError(null);
    setOk(null);
    try {
      const next =
        command === "apply_system_proxy"
          ? await invoke<SystemProxyState>(command, { proxyUrl })
          : await invoke<SystemProxyState>(command);
      setState(next);
      setOk(
        command === "apply_system_proxy"
          ? t("Системный прокси включён")
          : t("Исходные настройки прокси восстановлены"),
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const supported = state?.supported ?? true;
  if (!supported) {
    return (
      <p className="text-[11px] text-[var(--fg-subtle)]">
        {t("Системный прокси доступен только в Windows.")}
      </p>
    );
  }

  return (
    <div>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 items-start gap-2.5">
          <MonitorCog className="mt-0.5 size-3.5 shrink-0 text-[var(--fg-muted)]" />
          <div className="min-w-0">
            <div className="text-[12px] font-medium text-[var(--fg)]">
              {t("Системный прокси Windows")}
            </div>
            <div className="text-[11px] text-[var(--fg-subtle)]">
              {state?.enabled
                ? state.appliedByUs
                  ? t("Включён AI Proxy: {server}", { server: state.server ?? "—" })
                  : t("Уже включён другой программой: {server}", { server: state.server ?? "—" })
                : t("Выключен")}
            </div>
          </div>
        </div>
        <div className="flex items-center gap-1.5">
          {state?.appliedByUs ? (
            <Button variant="secondary" size="xs" onClick={() => run("restore_system_proxy")} disabled={busy}>
              {busy && <Loader2 className="size-3.5 animate-spin" />}
              <span>{t("Вернуть как было")}</span>
            </Button>
          ) : (
            <Button
              variant="secondary"
              size="xs"
              onClick={() => run("apply_system_proxy")}
              disabled={busy || !proxyUrl.trim()}
              title={!proxyUrl.trim() ? t("Сначала укажите глобальный прокси выше") : undefined}
            >
              {busy && <Loader2 className="size-3.5 animate-spin" />}
              <span>{t("Включить для системы")}</span>
            </Button>
          )}
        </div>
      </div>
      <p className="mt-1.5 text-[11px] leading-relaxed text-[var(--fg-subtle)]">
        {t(
          "Два канала сразу: системный прокси Windows для GUI-приложений и переменные окружения пользователя для CLI-инструментов (Node, Python, Go). Переменные подхватываются только новыми процессами — перезапустите терминалы и приложения. При выходе из AI-Proxy исходные настройки возвращаются.",
        )}
      </p>
      {ok && (
        <div className="mt-2 flex items-start gap-2 rounded-md border border-[var(--success)]/30 bg-[var(--success-soft)] px-3 py-2 text-xs text-[var(--success)]">
          <CheckCircle2 size={14} className="mt-px shrink-0" />
          <span>{ok}</span>
        </div>
      )}
      {error && (
        <div className="mt-2 flex items-start gap-2 rounded-md border border-[var(--danger)]/30 bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
          <AlertCircle size={14} className="mt-px shrink-0" />
          <span>{error}</span>
        </div>
      )}
    </div>
  );
};
