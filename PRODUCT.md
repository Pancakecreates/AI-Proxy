# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

A developer (Russian- and English-speaking interface) who works primarily on Windows and runs several AI coding CLIs at once: Claude Code, Codex, OpenCode, Antigravity/Gemini, Grok Build, Copilot, Devin, and others. Their job is to route every agent through one endpoint, see where requests go and what they cost, and sign in to provider accounts without manual setup.

## Product Purpose

A local proxy gateway and control panel: it accepts API requests from AI CLIs and compatible clients over the Anthropic Messages, OpenAI Chat Completions, and OpenAI Responses protocols, routes them to the selected model/account (including Flex auto-routing and third-party APIs), logs every request (model, effort, tokens, latency, status), and calculates spend — actual charges and the estimated API equivalent separately. It also manages CLI installation, account sign-in, and provider quotas.

## Positioning

One local gateway for every agent CLI at once — with logs, quotas, and spend in one place; neighboring products either only proxy or only show statistics.

## Operating Context

- Tauri 2 desktop app (Rust + React 19 + Tailwind 4) for Windows, macOS, and Linux; the frontend renders in a webview.
- Runs in the background next to the terminal and IDE; the user checks logs, quotas, and spend periodically.
- Screens: Overview, Chat, Models, Accounts & CLI, Usage, Logs, Settings.
- CLI account sign-in uses a real terminal window with interactive login where required, or an in-app browser/device flow for supported providers.
- Managed runtimes, ACP agents, account profiles, and caches live under the app data directory (`%APPDATA%/AI-Proxy` on Windows); legacy OpenBot data is migrated once.

## Capabilities and Constraints

- Light and dark themes with an Auto option — all treated as equal.
- Accent colors: Orange (default), Green, Blue, Gray — names localized in Russian and English.
- Local data: SQLite database, settings, and an `aipx_…` API token generated on first launch.
- Ready-to-paste gateway configs for Claude Code, Codex CLI, and OpenCode, with a **Create file** action that merges into the existing config.
- Third-party OpenAI- and Anthropic-compatible APIs can be added by base URL and key alongside local CLI backends.
- Do not invent exact spend: estimated amounts are marked with `~`.

## Brand Commitments

- Product name: AI Proxy.
- Orange is the signature accent, used with restraint.
- No all-caps headings, no monospace/terminal type as the primary UI font.
- Provider icons are real logos, not letter placeholders.

## Evidence on Hand

- Real provider logos: `desktop/public/brands/*.svg` (gilbarbara/logos, CC0; credits in `desktop/public/brands/icons-credits.json`).
- NSIS installer branding: `desktop/src-tauri/icons/nsis-*.bmp`.

## Product Principles

- Honest numbers: the actual model and real charges are shown separately from estimates.
- A tool, not a showcase: density and readability matter more than effects.
- One glance, one answer: status, spend, and problems are readable without scrolling.
