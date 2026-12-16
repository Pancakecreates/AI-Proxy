import http, { type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { resolve } from "node:path";
import type { AcpClient } from "./acp-client.js";
import { estimateInputTokens, handleMessagesRequest, sendAnthropicError, type TurnRunner } from "./anthropic.js";
import { formatAnthropicModelsList, formatMultiBackendModelsList, formatOpenAIModelsList } from "./models.js";
import { handleOpenAIChatRequest, handleOpenAIResponsesRequest, sendOpenAIError } from "./openai.js";
import type { BackendRouter } from "./router.js";
import type { SessionManager } from "./sessions.js";
import type { AnthropicMessagesRequest, ProxyConfig } from "./types.js";

const MAX_BODY_BYTES = 20 * 1024 * 1024;

class HttpPayloadError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

function readJsonBody<T>(req: IncomingMessage): Promise<T> {
  return new Promise((resolvePromise, rejectPromise) => {
    const chunks: Buffer[] = [];
    let total = 0;

    req.on("data", (chunk: Buffer) => {
      if (total > MAX_BODY_BYTES) return;
      total += chunk.length;
      if (total > MAX_BODY_BYTES) {
        // Do not destroy the socket here: the handler still has to write the
        // 413, and a destroyed socket turns it into ECONNRESET on the client.
        rejectPromise(new HttpPayloadError(413, "Request body too large."));
        return;
      }
      chunks.push(chunk);
    });

    req.on("end", () => {
      if (chunks.length === 0) {
        resolvePromise({} as T);
        return;
      }
      try {
        resolvePromise(JSON.parse(Buffer.concat(chunks).toString("utf8")) as T);
      } catch {
        rejectPromise(new HttpPayloadError(400, "Invalid JSON body."));
      }
    });

    req.on("error", rejectPromise);
  });
}

function sendJson(res: ServerResponse, status: number, data: unknown): void {
  const payload = JSON.stringify(data);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
  });
  res.end(payload);
}

function isAuthorized(req: IncomingMessage, expectedKey: string | null): boolean {
  if (!expectedKey) return true;
  const xApiKey = req.headers["x-api-key"];
  if (typeof xApiKey === "string" && xApiKey.trim() === expectedKey) return true;
  const auth = req.headers.authorization;
  if (typeof auth === "string" && auth.toLowerCase().startsWith("bearer ")) {
    return auth.slice(7).trim() === expectedKey;
  }
  return false;
}

function resolveRequestCwd(req: IncomingMessage, defaultCwd: string): string {
  const headerCwd = req.headers["x-devin-cwd"] ?? req.headers["x-cwd"];
  if (typeof headerCwd === "string" && headerCwd.trim()) {
    return resolve(headerCwd.trim());
  }
  return defaultCwd;
}

export function createProxyServer(
  deps:
    | { config: ProxyConfig; router: BackendRouter; forceOpenAI?: boolean }
    | { config: ProxyConfig; acp: AcpClient; sessions: SessionManager; forceOpenAI?: boolean },
): Server {
  const { config } = deps;
  const router = "router" in deps ? deps.router : null;
  const legacyAcp = "acp" in deps ? deps.acp : null;
  const legacySessions = "sessions" in deps ? deps.sessions : null;
  const turnRunner: TurnRunner = router ?? legacySessions!;
  const forceOpenAI = Boolean(deps.forceOpenAI);

  const server = http.createServer(async (req, res) => {
    res.setHeader("Access-Control-Allow-Origin", "*");
    res.setHeader("Access-Control-Allow-Headers", "*");
    res.setHeader("Access-Control-Allow-Methods", "GET, POST, OPTIONS");

    if (req.method === "OPTIONS") {
      res.writeHead(204);
      res.end();
      return;
    }

    const url = new URL(req.url || "/", `http://${req.headers.host || "127.0.0.1"}`);
    const path = url.pathname;

    if (req.method === "GET" && (path === "/health" || path === "/")) {
      if (router) {
        const backends = router.getHealthStatuses();
        const devinBackend = backends.find((b) => b.kind === "devin");
        sendJson(res, 200, {
          ok: true,
          devinReady: devinBackend?.ready ?? router.isAnyReady,
          modelsCount: router.listModels().length,
          activeSessions: router.activeSessionCount,
          mode: config.mode,
          cwd: config.cwd,
          backends,
        });
      } else {
        sendJson(res, 200, {
          ok: true,
          devinReady: legacyAcp!.isReady,
          modelsCount: legacySessions!.catalog.models.length,
          activeSessions: legacySessions!.activeSessionCount,
          mode: config.mode,
          cwd: config.cwd,
        });
      }
      return;
    }

    if (!isAuthorized(req, config.apiKey)) {
      if (forceOpenAI || path.startsWith("/openai/") || path.includes("chat/completions") || path.includes("responses")) {
        sendOpenAIError(res, 401, "invalid_request_error", "Invalid API key.");
      } else {
        sendAnthropicError(res, 401, "authentication_error", "Invalid API key.");
      }
      return;
    }

    if (req.method === "GET" && (path === "/v1/models" || path === "/models" || path === "/openai/v1/models")) {
      try {
        const refresh = url.searchParams.get("refresh") === "1";
        const rawIds = url.searchParams.get("raw") === "1";
        const isOpenaiFormat =
          forceOpenAI || url.searchParams.get("format") === "openai" || path.startsWith("/openai/");

        if (router) {
          if (refresh || router.listModels().length === 0) {
            await router.warmUp(refresh);
          }
          const payload = isOpenaiFormat
            ? formatOpenAIModelsList(router.listModels(), config.defaultModel)
            : formatMultiBackendModelsList(router.listModels(), config.defaultModel, {
                gatewayAliases: config.gatewayAliases && !rawIds,
              });
          sendJson(res, 200, payload);
        } else {
          if (refresh || legacySessions!.catalog.models.length === 0) {
            await legacySessions!.warmUp(refresh);
          }
          const payload = isOpenaiFormat
            ? formatOpenAIModelsList(
                legacySessions!.catalog.models.map((m) => ({
                  ...m,
                  backendKey: "devin",
                  backendKind: "devin",
                  backendLabel: "Devin",
                  nativeId: m.id,
                  qualifiedId: m.id,
                })),
                config.defaultModel,
              )
            : formatAnthropicModelsList(legacySessions!.catalog.models, config.defaultModel, {
                gatewayAliases: config.gatewayAliases && !rawIds,
              });
          sendJson(res, 200, payload);
        }
      } catch (err) {
        const message = err instanceof Error ? err.message : "Failed to load models from backends.";
        sendAnthropicError(res, 502, "api_error", message);
      }
      return;
    }

    if (
      config.enableAnthropic !== false &&
      req.method === "POST" &&
      (path === "/v1/messages/count_tokens" || path === "/messages/count_tokens")
    ) {
      try {
        const body = await readJsonBody<Partial<AnthropicMessagesRequest>>(req);
        sendJson(res, 200, { input_tokens: estimateInputTokens(body) });
      } catch (err) {
        const status = err instanceof HttpPayloadError ? err.status : 400;
        const message = err instanceof Error ? err.message : "Invalid request.";
        sendAnthropicError(res, status, "invalid_request_error", message);
      }
      return;
    }

    if (config.enableAnthropic !== false && req.method === "POST" && (path === "/v1/messages" || path === "/messages")) {
      let body: AnthropicMessagesRequest;
      try {
        body = await readJsonBody<AnthropicMessagesRequest>(req);
      } catch (err) {
        const status = err instanceof HttpPayloadError ? err.status : 400;
        const message = err instanceof Error ? err.message : "Invalid request.";
        sendAnthropicError(res, status, "invalid_request_error", message);
        return;
      }

      if (config.debug) {
        console.error(
          `[http] POST ${path} model=${body?.model} stream=${Boolean(body?.stream)} msgs=${body?.messages?.length ?? 0}`,
        );
      }

      await handleMessagesRequest(req, res, body, {
        sessions: turnRunner,
        cwd: resolveRequestCwd(req, config.cwd),
      });
      return;
    }

    if (
      config.enableOpenai !== false &&
      req.method === "POST" &&
      (path === "/v1/chat/completions" || path === "/chat/completions" || path === "/openai/v1/chat/completions")
    ) {
      let body: Record<string, unknown>;
      try {
        body = await readJsonBody<Record<string, unknown>>(req);
      } catch (err) {
        const status = err instanceof HttpPayloadError ? err.status : 400;
        const message = err instanceof Error ? err.message : "Invalid request.";
        sendOpenAIError(res, status, "invalid_request_error", message);
        return;
      }

      await handleOpenAIChatRequest(req, res, body, {
        sessions: turnRunner,
        cwd: resolveRequestCwd(req, config.cwd),
        defaultModel: config.defaultModel,
      });
      return;
    }

    if (
      config.enableOpenai !== false &&
      req.method === "POST" &&
      (path === "/v1/responses" || path === "/responses" || path === "/openai/v1/responses")
    ) {
      let body: Record<string, unknown>;
      try {
        body = await readJsonBody<Record<string, unknown>>(req);
      } catch (err) {
        const status = err instanceof HttpPayloadError ? err.status : 400;
        const message = err instanceof Error ? err.message : "Invalid request.";
        sendOpenAIError(res, status, "invalid_request_error", message);
        return;
      }

      await handleOpenAIResponsesRequest(req, res, body, {
        sessions: turnRunner,
        cwd: resolveRequestCwd(req, config.cwd),
        defaultModel: config.defaultModel,
      });
      return;
    }

    sendAnthropicError(res, 404, "not_found_error", `Unsupported endpoint: ${req.method} ${path}`);
  });

  server.requestTimeout = 0;
  server.headersTimeout = 60_000;
  return server;
}
