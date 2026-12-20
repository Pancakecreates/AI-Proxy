# AI Proxy

Local gateway that exposes **Anthropic Messages API** (`/v1/messages`, `/v1/models`, `/v1/messages/count_tokens`) and **OpenAI / Codex API** (`/v1/chat/completions`, `/v1/responses`, `/openai/v1/models`) on top of local AI CLIs and third-party OpenAI- or Anthropic-compatible APIs.

Includes both a **Node.js CLI proxy** and a **cross-platform Tauri Desktop app (AI Proxy)** for Windows, macOS, and Linux.

## Supported Backends

The desktop app detects installed CLIs in its managed data directory (`%APPDATA%/AI-Proxy` on Windows, the platform config directory elsewhere) and on your system `PATH`; legacy OpenBot installs are migrated automatically. The Node.js CLI uses the legacy OpenBot runtime directory and `PATH`.

| Backend | Prefix | Protocol |
| --- | --- | --- |
| Cognition Devin CLI | *(default)* | ACP |
| Google Antigravity (multi-account) | `agy-<id>.` | ACP |
| Claude Code | `claude.` | ACP (`@agentclientprotocol/claude-agent-acp`) |
| OpenCode (`go-free`, `all`, or `custom`) | `oc-go.` / `oc-free.` / `oc.` | ACP |
| xAI Grok Build CLI | `grok.` | ACP |
| OpenAI Codex CLI | `codex.` | `codex app-server` |
| GitHub Copilot CLI | `copilot.` | ACP |
| Cline CLI | `cline.` | ACP |
| Mistral Vibe CLI | `mistral.` | ACP |
| Kimi CLI | `kimi.` | ACP |
| Hermes CLI | `hermes.` | ACP |
| Custom ACP Agents | `acp-<id>.` | ACP |
| Third-party APIs (OpenAI / Anthropic-compatible) | `ext-<provider>.<model>` | HTTP |

The desktop app also provides a virtual **Flex** model (`ai-proxy-flex`) that routes each turn to an enabled model by task effort, speed, context size, and remaining quotas.

## Desktop App (AI Proxy)

Download prebuilt installers from the [Releases](https://github.com/Pancakecreates/AI-Proxy/releases) page:
- Windows: `*-setup.exe` / `.msi`
- macOS (Universal): `.dmg`
- Linux: `.AppImage` / `.deb`

Desktop features:
- **Dual HTTP listeners**: Anthropic gateway on `:8787` and OpenAI/Codex gateway on `:8788` (configurable; both protocols also work together on the main port).
- **Ready-made gateway configs**: the Overview screen previews and copies configs for Claude Code (`~/.claude/settings.json`), Codex CLI (`~/.codex/config.toml`), and OpenCode (`~/.config/opencode/opencode.jsonc`). **Create file** merges the config into the existing file without discarding other settings.
- **Third-party APIs**: add any OpenAI- or Anthropic-compatible provider by base URL and API key (for example OpenRouter, Together, or a local server). Models come from `/models` or can be entered manually.
- **Accounts & CLI management**: sign in and add isolated accounts in-app, inspect live quotas where the provider reports them (Antigravity, Codex, Claude, Grok, Copilot, Kimi, Devin), install missing CLI runtimes and registry ACP agents, and configure Custom ACP agents.
- **Built-in SQLite history**: local test chat with reasoning blocks, full request/error logs, requested vs. actual model, effort, token breakdown, and measured vs. estimated cost analytics.
- **Proxy routing**: global HTTP/SOCKS5 proxy with per-provider and per-account overrides, plus an optional local domain-ruled forward proxy and Windows system proxy integration.
- **System integration**: light/dark/auto themes, accent colors, custom frameless window controls, minimize-to-tray with a quick status/update popup, OS autostart, and a GitHub Releases update checker (stable or beta channel) with in-app download and restart-to-update.

## Dual Gateway Usage & Request Formats

You can connect both Anthropic clients and OpenAI / Codex clients at the same time.

### 1. Anthropic Messages API (`http://127.0.0.1:8787`)

Use for **Claude Desktop** (Developer Mode -> Third-Party Inference -> Gateway), **Claude Code**, or Anthropic SDKs. The desktop app generates an `aipx_…` API token on first launch (shown on the Overview screen); in CLI mode the token is optional and any value is accepted when `PROXY_API_KEY` is unset.

```json
{
  "env": {
    "ANTHROPIC_BASE_URL": "http://127.0.0.1:8787",
    "ANTHROPIC_AUTH_TOKEN": "aipx_your_token"
  }
}
```

Endpoints:
- `GET /v1/models` (auto-generates `claude-fable-acp-...` gateway aliases for Claude Desktop, includes model capabilities and max effort; pass `?raw=1` for raw qualified IDs)
- `POST /v1/messages` (streaming SSE with `thinking` blocks + non-streaming JSON)
- `POST /v1/messages/count_tokens`

```bash
curl http://127.0.0.1:8787/v1/messages \
  -H "content-type: application/json" \
  -H "x-api-key: aipx_your_token" \
  -d '{
    "model": "codex.gpt-5.4",
    "max_tokens": 1024,
    "output_config": { "effort": "high" },
    "messages": [{ "role": "user", "content": "Hello" }]
  }'
```

### 2. OpenAI & Codex API (`http://127.0.0.1:8788/v1` or `http://127.0.0.1:8787/openai/v1`)

Port `8788` (or `/openai/v1/*` on port `8787`) speaks standard OpenAI format directly and uses native model IDs such as `codex.gpt-5.4` or `agy-primary.gemini-4-hydrogen`.

**Chat Completions** (`POST /v1/chat/completions`):

```bash
curl http://127.0.0.1:8788/v1/chat/completions \
  -H "content-type: application/json" \
  -H "authorization: Bearer aipx_your_token" \
  -d '{
    "model": "grok.grok-4.7",
    "reasoning_effort": "high",
    "stream": true,
    "messages": [
      { "role": "system", "content": "You are concise." },
      { "role": "user", "content": "Explain epoll vs kqueue." }
    ]
  }'
```

**Responses API / Codex CLI** (`POST /v1/responses`):

```bash
curl http://127.0.0.1:8788/v1/responses \
  -H "content-type: application/json" \
  -H "authorization: Bearer aipx_your_token" \
  -d '{
    "model": "codex.gpt-5.4",
    "instructions": "You are a coding assistant.",
    "reasoning": { "effort": "medium" },
    "input": "Write a tiny HTTP health check in Rust."
  }'
```

**Codex CLI configuration** (`~/.codex/config.toml`, written by **Create file** on the Overview screen):

```toml
model_provider = "aiproxy"

[model_providers.aiproxy]
name = "AI Proxy"
base_url = "http://127.0.0.1:8788/v1"
wire_api = "responses"
model_catalog_url = "http://127.0.0.1:8788/codex-catalog.json"

[model_providers.aiproxy.auth]
command = "cmd.exe"
args = ["/c", "echo aipx_your_token"]
```

The desktop app serves `/codex-catalog.json` so Codex gets the live model list, context windows, modalities, and reasoning levels.

**OpenCode configuration** (`~/.config/opencode/opencode.jsonc`, merged into `providers.aiproxy` with a timestamped backup):

```json
{
  "providers": {
    "aiproxy": {
      "name": "AI Proxy (local)",
      "package": "@opencode/ai/providers/openai-compatible",
      "settings": {
        "baseURL": "http://127.0.0.1:8788/v1",
        "apiKey": "aipx_your_token"
      },
      "discovery": { "format": "openrouter" }
    }
  }
}
```

## CLI Quick Start

Requirements: Node.js >= 20 and at least one authenticated local AI CLI.

```bash
git clone https://github.com/Pancakecreates/AI-Proxy.git
cd AI-Proxy
npm install
cp .env.example .env
npm run build
npm start
```

### CLI Options & Environment Variables

| Variable / Flag | Default | Description |
| --- | --- | --- |
| `PORT` / `--port` | `8787` | Main HTTP listen port |
| `OPENAI_PORT` / `--openai-port` | unset | Optional second listener dedicated to OpenAI format (e.g. `8788`) |
| `HOST` / `--host` | `127.0.0.1` | Bind address |
| `PROXY_API_KEY` / `--api-key` | unset | Optional `x-api-key` / `Authorization: Bearer ...` secret |
| `DEVIN_CWD` / `--cwd` | User home | Working directory for agent sessions |
| `DEVIN_MODE` / `--mode` | `bypass` | Permission mode: `bypass`, `accept-edits`, `smart`, `ask`, `plan` |
| `DEVIN_MODEL` / `--model` | `swe-2-1-medium` | Fallback model ID |
| `DEVIN_THOUGHT_LEVEL` / `--thought-level` | unset | Default effort: `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max` |
| `DEVIN_SPEED` / `--speed` | unset | Default speed: `standard`, `fast`, `ultrafast` |
| `DEVIN_SHOW_TOOLS` / `--show-tools` | `thinking` | Tool display: `thinking`, `text`, `none` |
| `DEVIN_PROCESS_MODEL` / `--process-model` | `in-process` | Devin process model: `in-process`, `daemon` |
| `ENABLE_ANTHROPIC` / `ENABLE_OPENAI` | `true` | Toggle Anthropic or OpenAI protocol handlers |
| `ENABLE_DEVIN`, `ENABLE_ANTIGRAVITY`, `ENABLE_OPENCODE`, `ENABLE_GROK`, `ENABLE_CODEX` | auto | Enable/disable core backends |
| `OPENCODE_FILTER` / `--opencode-filter` | `go-free` | OpenCode model set: `go-free`, `all`, `custom` |
| `OPENCODE_PROVIDERS` / `--opencode-providers` | unset | Comma-separated provider prefixes for the `custom` OpenCode filter |
| `ENABLE_COPILOT`, `ENABLE_CURSOR`, `ENABLE_CLINE`, `ENABLE_MISTRAL`, `ENABLE_KIMI`, `ENABLE_HERMES` | auto | Enable/disable additional ACP backends (`--no-copilot`, etc.) |
| `CUSTOM_ACP_AGENTS` / `--custom-acp` | `[]` | JSON array of custom ACP definitions (`{id,name,command,args,env,cwd,authMethodId,enabled}`) |

## Building from Source

```bash
# Node.js CLI
npm run typecheck
npm run build
npm test

# Desktop App (requires Rust >= 1.77 and Node >= 20)
cd desktop
npm install
npm run tauri build
```

## License

[Business Source License 1.1](LICENSE) (BUSL-1.1) — free for personal and
other non-commercial use, including production use. Commercial use requires
a separate commercial license agreement with the licensor.

Each release converts to the MIT License three years after its first public
release. Versions up to and including 0.7.6 were published under the MIT
License and remain available under it.
