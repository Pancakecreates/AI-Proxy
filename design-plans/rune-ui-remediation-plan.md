# Rune UI remediation plan

This plan closes the gap between the production React/Tauri UI (`desktop/src`) and the Rune UI (`desktop/src-tauri/src/rune_app`) found in `rune-ui-audit.md`. It is written to be executable without the audit context.

## Goal and constraints

Goal: make the Rune UI safe to ship as the default desktop UI without regressing existing Windows tray behavior, settings, provider/account management, test chat, logs, models, usage, accessibility or update flows.

Constraints:

- Keep all code, comments, docs, commits and PR text in English; Russian remains only in user-facing translations/strings.
- Do not reformat unrelated Rust code; `cargo fmt --check` already has broad pre-existing drift.
- Preserve the existing `Facade` direction: Rune must not depend on Tauri command dispatch.
- Prefer completing the existing Rune shell over adding frameworks or new architectural layers.
- The current React/Tauri UI remains the behavioral reference.

## Release gate

Until Phases 1-5 pass and the Phase 6 verification matrix is green, the Rune UI must not become the default production interface. If both binaries are shipped, label Rune as experimental/preview.

## Phase 0 — regression harness first

Add tests before changing behavior so later phases are objectively verifiable.

1. Extend the existing Rune unit tests in `desktop/src-tauri/src/rune_app/main.rs` or move them into sibling test modules as they grow.
2. Add scripted/headless checks for every interactive control key already used in the UI:
   - `models-search` accepts typed text and filters the visible list;
   - `logs-search` accepts typed text and submits/reloads request logs;
   - `host-input`, `anthropic-port-input`, `openai-port-input` are editable single-line textboxes;
   - `chat-input` accepts multiline text and has explicit Enter/Shift+Enter behavior;
   - destructive buttons expose confirmation states.
3. Add layout snapshot checks at 1440×900 and 920×620 for Overview, Chat, Models, Logs, Settings in dark and light themes.
4. Add a facade coverage checklist test or static inventory documenting which operations are intentionally unsupported.

Verification:

```sh
cd desktop/src-tauri
cargo test --lib
cargo check --all-targets
```

## Phase 1 — correctness hotfixes

These are small, isolated fixes that should land first.

### 1.1 Repair text inputs

Files: `src/rune_app/models.rs`, `src/rune_app/logs.rs`, `src/rune_app/settings.rs`, `src/rune_app/chat.rs`.

- Bind `models-search` with `.on_edit(|s| &mut s.model_search)`.
- Bind `logs-search` with `.on_edit(|s| &mut s.log_search)`.
- Mark one-line host/port/search inputs `.single_line()`.
- Keep chat multiline only if intentional; implement explicit key behavior matching React: Enter sends, Shift+Enter inserts a newline. If Rune cannot express that cleanly, use a single-line composer plus a multiline expansion affordance rather than ambiguous behavior.
- Ensure changing Models search filters immediately; ensure Logs search performs the documented submit/reload behavior.

### 1.2 Restore safe close/quit semantics

Files: `src/rune_app/main.rs`, `src/rune_app/state.rs`, `src/rune_app/pages.rs`, `src/facade.rs` if needed.

- Implement `minimize_to_tray` in Rune settings.
- On main-window close:
  - if `minimize_to_tray` is true, close/hide the window and keep the event loop running;
  - otherwise shut down proxy/backend workers and quit.
- Centralize shutdown in one function that calls the same backend cleanup path as Tauri (`stop_proxy`/facade shutdown semantics) before process exit.
- Use that function for tray Quit, close-to-quit and update installation exit paths.
- Add tests or documented manual verification for both preference values.

### 1.3 Make destructive actions explicit

- Add a two-click or dialog confirmation to API-key regeneration, matching the React Overview behavior.
- Consider restoring the regeneration affordance on gateway cards once confirmation exists.
- Add the same pattern to log clearing and chat deletion if the existing product expects it; otherwise document the deliberate difference.

### 1.4 Fix small display defects

- Render the current version once in update details instead of `APP_VERSION · current_version` duplication.
- Change the titlebar update button text to `Обновить`/`Restart to update` semantics that cannot be confused with proxy restart; keep the accessible label aligned with visible text.
- Fix stat-card columns so four cards fill the available width without an empty fifth track.
- Fix the `stat-tokens` overflow by wrapping, reducing content or using responsive abbreviation.

## Phase 2 — restore the Windows tray experience

Implement the detailed design in `rune-tray-popup-plan.md`.

Minimum acceptance criteria:

1. The tray icon uses `desktop/src-tauri/icons/32x32.png` or the exact same source asset, not procedural art.
2. On Windows, secondary click opens the custom application popup, not the native OS menu.
3. The popup is themed with the current theme/accent/language and shows:
   - application brand;
   - proxy state and model count;
   - Anthropic/OpenAI port state;
   - Open window;
   - update check/download/install state;
   - proxy toggle;
   - restart when running;
   - Quit.
4. Popup positions from `Tray::rect()`, stays inside the work area, and closes on focus loss/Escape.
5. Left click opens/focuses the main window.
6. Quit performs graceful shutdown.
7. Non-Windows fallback is deliberate: custom popup where `Tray::rect()` works, otherwise native menu.

## Phase 3 — complete the facade behind existing features

Add methods to `desktop/src-tauri/src/facade.rs` rather than duplicating logic in the UI. Group them by ownership.

### 3.1 Backend lifecycle

- `warm_up_backends(force: bool)`
- `warm_up_backend(backend_key, force: bool)`

Use them from Overview refresh buttons. Rename button copy if the intended behavior is only reload rather than warm-up.

### 3.2 Chat

- `update_chat_meta(...)`
- `stop_chat_generation(chat_id)`
- streaming or progress events appropriate for the Rune runtime, if the full React streaming UX is restored.

### 3.3 Accounts and provider management

- provider runtime download;
- ACP registry list/install;
- provider account add/login/remove/logout;
- custom ACP login start/status/logout;
- machine-id regeneration;
- external-provider test.

Keep UI state transitions explicit: idle/starting/waiting-for-user/success/error.

### 3.4 Network/proxy administration

- test proxy connection;
- system proxy state/apply/restore on Windows;
- any router-proxy status mutation helpers needed by the settings UI.

Verification: facade methods should be headless-testable without opening windows. Add focused tests around state mutation and error propagation where existing infrastructure allows.

## Phase 4 — restore page-level feature parity

### 4.1 Settings parity

Implement the full React settings surface in Rune, grouped close to the existing information architecture:

1. Appearance and behavior
   - theme, language, accent, density;
   - auto-title model;
   - autostart, proxy autostart, minimize-to-tray, show thinking, update channel toggles.
2. HTTP gateways
   - host, ports, API key editing, aliases.
3. ACP engines and models
   - cwd picker/entry, permission mode, default effort/speed, timeouts, sessions, idle TTL, tool display, OpenCode/Kilo filters, process model, XAI key, Flex, debug.
4. Model overrides
   - model-id mapping editor with validation feedback.
5. Network and proxy
   - global upstream proxy editing/testing;
   - per-provider/account overrides and machine-id substitution;
   - router proxy port/rules/all-traffic;
   - external providers;
   - Windows system proxy controls.
6. Updates
   - keep the update panel in Settings; remove or intentionally simplify the duplicate Overview panel.

Also implement real i18n before exposing the language selector as functional. At minimum, introduce a small translation lookup for existing Russian/English strings; do not leave a persisted language setting that has no visible effect.

### 4.2 Accounts parity

Restore account operations and flows:

- provider account add/login/logout/remove;
- runtime download/install;
- ACP registry/custom agents;
- device-flow URL/code copy;
- machine-id regeneration;
- quota refresh and error display;
- external-provider test feedback.

Use destructive confirmations for account removal and machine-id regeneration.

### 4.3 Test chat parity

Restore the core React workflow:

- searchable model selector;
- effort selector constrained by selected model;
- protocol selector;
- per-chat system prompt editor;
- metadata persistence;
- streaming text/thinking if technically available;
- stop generation;
- measured/estimated token/cost/latency display;
- thinking collapse respecting `show_thinking_in_chat`;
- full-height layout: scrollable message area and composer anchored at the bottom.

Do not hardcode new chats to the first model. Use the selected/default model and preserve it per chat.

### 4.4 Models parity

- working search;
- provider filter;
- copy qualified/gateway IDs;
- enable/disable models through `disabled_models`;
- Test action that opens chat preselected to that model;
- descriptions and supported effort chips.

### 4.5 Logs parity

- working search;
- level filter for application logs;
- expandable request rows with details;
- live or polling refresh behavior matching the product expectation;
- preserve virtualization for long lists.

### 4.6 Usage parity

- 7/30/90-day range selector;
- reload data for selected range;
- token-by-day visual chart;
- account breakdown;
- preserve existing backend/model/day summaries.

## Phase 5 — accessibility and responsive polish

1. Remove nested interactive chat-row behavior; make selection and delete sibling keyboard-reachable actions.
2. Verify focus order through every page and the tray popup.
3. Verify accessible names match visible labels.
4. Verify single-line/multiline roles.
5. Verify keyboard operation of selectors, toggles, segmented controls, copy buttons, expandable rows and confirmations.
6. Check contrast in both themes and all accent colors, especially muted text, danger/warning states and focus rings.
7. Resolve responsive clipping in gateway cards and code snippets at 920×620.
8. Respect reduced-motion preferences where animations are introduced.

## Phase 6 — final verification matrix

Automated:

```sh
npm test
npm run typecheck
npm --prefix desktop run build
cd desktop/src-tauri
cargo test --lib
cargo check --all-targets
```

Rune-specific:

- headless screenshots for every page in dark/light at 1440×900 and 920×620;
- scripted input tests for all text fields;
- scripted navigation and toggle tests;
- accessibility tree assertions for roles, labels and editable states;
- tray popup screenshot/tree inspection on Windows.

Manual Windows smoke test:

1. Start app, start proxy, stop proxy, restart proxy.
2. Close window with `minimize_to_tray=true` and with `false`.
3. Left/right-click tray icon; open popup; toggle proxy; restart; check update; quit.
4. Add/login/remove a test provider account where safe.
5. Create chat, choose model/effort/protocol, send prompt, stop generation, inspect tokens/cost.
6. Disable a model and verify it disappears from the proxy catalog.
7. Search logs, expand a row, clear logs.
8. Change every settings group, save, restart app and verify persistence.
9. Switch language/theme/accent/density and verify visible behavior.
10. Install no update; do not perform a real update installation unless using a controlled test build.

## Recommended commit slices

1. `fix(rune): repair editable search and input semantics`
2. `fix(rune): honor close-to-tray and graceful shutdown`
3. `fix(rune): restore canonical tray icon`
4. `feat(rune): add custom tray popup`
5. `feat(facade): expose backend warm-up and chat controls`
6. `feat(facade): expose account and network administration`
7. `feat(rune): restore settings parity`
8. `feat(rune): restore accounts and chat parity`
9. `feat(rune): restore models logs and usage parity`
10. `fix(rune): polish accessibility and responsive layouts`

Each slice should include its own tests and must leave the build green.
