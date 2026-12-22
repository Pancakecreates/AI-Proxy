# Rune UI audit — evidence-backed findings

Date: 2026-12-21  
Branch: `release/v1.0.0-beta.2`  
Scope: comparison of the production React/Tauri desktop UI (`desktop/src`) with the new Rust/Rune UI (`desktop/src-tauri/src/rune_app`). No product source was changed during the audit.

## Method

- Inspected all Rune page implementations and the corresponding React views.
- Captured 1440×900 and 920×620 screenshots for the Rune demo scenes and 1264×625 screenshots for the React UI.
- Exported Rune element and accessibility trees for all demo scenes.
- Exercised text input scripting against the Rune debug binary.
- Compared tray implementations and Rune tray/window APIs.
- Compared public backend operations exposed through Tauri commands with the window-independent `Facade` used by Rune.

## Executive summary

The Rune UI is not yet a parity replacement for the React/Tauri UI. Visually it already has a coherent shell, sidebar, cards, light/dark themes and several polished overview/gateway pieces. Functionally, however, it is a large regression:

1. The Windows tray no longer uses the application icon or the custom application menu.
2. Search inputs in Models and Logs are read-only because they are not bound with `on_edit`.
3. Closing the main window always hides it because the app is unconditionally `keep_running`; the `minimize_to_tray` preference is not implemented, and tray Quit does not perform the facade shutdown path.
4. Accounts is essentially read-only; most provider/account management operations are missing from the Rune `Facade` surface.
5. Test chat lost model/protocol/effort/system-prompt controls, streaming, thinking display and cancellation.
6. Settings exposes only a small subset of the persisted settings and even contains a language selector that does not localize the UI.
7. Several refresh buttons only reload cached state instead of warming backends as their labels promise.

These are release blockers if Rune is intended to replace the existing desktop UI in `v1.0.0-beta.2`.

## Severity scale

- **Blocker** — user-facing regression that breaks a core workflow or violates an existing product behavior.
- **High** — important missing functionality or misleading behavior.
- **Medium** — visible defect, accessibility problem or incomplete interaction.
- **Low** — polish/copy/layout inconsistency.

## Findings

### 1. Tray icon and tray menu are a hard regression

**Severity: Blocker**

Evidence:

- Rune procedurally generates a 32×32 copper/orange rounded-square bitmap in `desktop/src-tauri/src/rune_app/main.rs:105-150` and passes it to `TraySpec` at `main.rs:189`.
- The production Tauri app uses the canonical bundled asset `desktop/src-tauri/icons/32x32.png` at `desktop/src-tauri/src/lib.rs:406`.
- The generated bitmap is visually unrelated to the shipped mark: a large orange rounded square with a white arrow-like glyph, while the canonical asset is the small dark application mark.
- On Windows the production UI opens a custom rounded, themed popup window (`index.html?view=tray`) implemented by `desktop/src/TrayMenu.tsx` and created in `desktop/src-tauri/src/lib.rs:388-445`.
- Rune instead registers only a native OS menu in `main.rs:191-198` with `open`, `toggle-proxy`, `restart-proxy`, and `quit`.

Lost popup functionality:

- live proxy state and model count;
- Anthropic/OpenAI port state;
- proper switch-style proxy toggle;
- restart action shown contextually;
- update check, download progress, ready-to-install action and errors;
- application theme/accent/language;
- positioned, auto-hiding, rounded application-owned popup.

Rune capability note: this is implementable. `rune::tray` emits `MenuOpened` even when the native menu is empty, `Tray::rect()` returns the Windows/macOS icon rectangle, and Rune supports secondary shared windows through `App::shared_window`/`SharedWindowSpec`. Rune's own tray docs explicitly mention `set_highlighted` for apps that open their own popover. The launcher example also demonstrates borderless transparent windows and closing on focus loss.

### 2. Main-window close behavior ignores user settings and Quit is not graceful

**Severity: Blocker**

Evidence:

- Rune always uses `.keep_running()` in `desktop/src-tauri/src/rune_app/main.rs:179`.
- Rune's API documentation states that with `keep_running`, closing the window keeps the app and event loop alive until `AppHandle::quit` or `Tx::quit`.
- The custom close button in `pages.rs` calls only `tx.close_window()`.
- The persisted setting `AppSettings::minimize_to_tray` exists in `desktop/src-tauri/src/types.rs`, and the Tauri implementation honors it in `src/lib.rs:554-568`.
- Rune has no settings UI or close handler for that preference. The close button therefore always leaves the application running in the tray instead of offering close-to-exit behavior.
- The tray `quit` action calls `tray_app.quit()` directly in `main.rs:210`; it does not call `Facade::shutdown()` or the backend stop path. Tauri explicitly stops the proxy before exiting (`src/lib.rs:495-501` and the close path).

User impact: users cannot choose normal close-to-exit behavior, and quitting from the tray risks skipping the existing cleanup path.

### 3. Models and Logs search inputs are read-only

**Severity: Blocker**

Evidence from the exported accessibility trees:

- `models-search` has role `multiline-text-input`, state `read-only`, and only `click`/`scroll-into-view` actions.
- `logs-search` has the same read-only state and lacks editing actions.
- `chat-input`, by contrast, exposes `focus`, `set-value`, `replace-selected-text`, and `set-text-selection`; typing into it succeeded in the scripted probe.

Source cause:

- `desktop/src-tauri/src/rune_app/models.rs:65-76` creates `text_input(&s.model_search, ...)` but never calls `.on_edit(...)`.
- `desktop/src-tauri/src/rune_app/logs.rs:111-124` adds `.on_submit(...)` but likewise never calls `.on_edit(...)`.

User impact: two prominent filter fields look editable but cannot be typed into.

### 4. One-line inputs use the multiline text-input role

**Severity: Medium**

Evidence:

- `host-input`, `anthropic-port-input`, and `openai-port-input` expose role `multiline-text-input` in the accessibility tree even though they are fixed-height one-line fields.
- `logs-search` and `models-search` also use the multiline role.
- Rune examples use `.single_line()` for single-line search fields.

The settings fields are at least bound and editable, but the wrong role/behavior is exposed to accessibility tools and can give incorrect keyboard semantics.

### 5. Backend warm-up actions are misleading or missing

**Severity: High**

Evidence:

- The Tauri backend exposes `warm_up_backends` and `warm_up_backend` in `desktop/src-tauri/src/commands.rs:252` and `commands.rs:266`.
- React Overview invokes those commands when the user clicks “Обновить модели” or a per-backend refresh button.
- Rune Overview's “Обновить бэкенды” merely calls `request_status` and `request_models` (`src/rune_app/pages.rs`, `overview_full`), which re-reads current state and does not warm up providers.
- The per-backend refresh buttons use the same global refresh path.
- `Facade` has no warm-up methods.

User impact: the UI claims to refresh/warm backends but may not actually start providers or fetch fresh model catalogs.

### 6. Settings is a small subset of the existing settings surface

**Severity: Blocker for parity**

Rune settings currently includes only:

- host and two ports;
- enable Anthropic/OpenAI;
- router-proxy enabled toggle and read-only upstream display;
- OS autostart, proxy autostart, update checks, beta channel;
- theme, accent, language;
- API-key regeneration;
- update panel.

Important React settings missing in Rune include:

- interface density;
- minimize-to-tray;
- show thinking in test chat;
- auto-title model;
- manual API-key editing;
- Claude Desktop aliases;
- working directory picker;
- permission mode;
- default effort and speed;
- model timeout, session count, idle TTL;
- tool display mode;
- OpenCode and Kilo filters;
- Devin process model;
- XAI key;
- Flex visibility;
- debug logging;
- model-id mapping editor;
- global upstream proxy editing/testing;
- per-provider and per-account proxy overrides;
- machine-id substitution controls;
- router proxy port/rules/all-traffic behavior;
- external provider configuration and testing;
- Windows system proxy state/apply/restore.

The persisted `AppSettings` structure already contains these fields (`desktop/src-tauri/src/types.rs:435-650`), so this is a UI/facade integration gap rather than missing data model support.

### 7. Language selector is effectively non-functional

**Severity: High**

Evidence:

- Rune settings has a language segmented control and persists `draft.language` (`src/rune_app/settings.rs:28-31`, `223-231`).
- All Rune UI strings are hardcoded Russian literals across the page modules.
- React uses the `useI18n()`/`t()` system and supports Russian and English.
- The React tray popup also uses the same i18n provider.

User impact: selecting English or Auto does not actually localize the Rune interface.

### 8. Accounts page is read-only and drops core account operations

**Severity: Blocker**

Rune Accounts currently displays detected runtimes, signed-in state and quota bars, plus a refresh button (`src/rune_app/accounts.rs`). It does not expose the React/Tauri operations for:

- adding provider accounts;
- login/logout/remove account flows;
- regenerating machine IDs;
- downloading provider runtimes;
- reading the ACP registry;
- installing ACP registry binaries;
- custom ACP login start/status/logout;
- managing custom ACP agents;
- copying device-flow URLs/codes;
- testing external providers.

Relevant Tauri commands exist, for example `download_provider_runtime` (`commands.rs:694`), `get_acp_registry` (`705`), `install_acp_registry_binary` (`713`), `add_provider_account` (`1280`), `login_provider_account` (`1362`), `remove_or_logout_account` (`1684`), `regenerate_machine_ids` (`1757`), and `test_external_provider` (`2242`). They do not have equivalent `Facade` methods.

### 9. Test chat lost most of its product functionality

**Severity: Blocker**

React Chat supports:

- searchable model selector;
- effort selector filtered by model capabilities;
- Anthropic/OpenAI protocol selector;
- per-chat system prompt editor;
- streaming text and thinking chunks;
- stop generation;
- per-chat metadata updates;
- measured/estimated usage source, latency, cost, token counts;
- thinking collapse controlled by settings;
- full-height conversation layout with composer anchored at the bottom.

Rune Chat currently:

- hardcodes new chats to the first model or `gpt-5.2-codex`, protocol `openai`, empty effort and empty system prompt (`src/rune_app/state.rs:741-754`);
- sends through `Facade::send_chat_message(chat_id, content)` with no model/effort/protocol/system-prompt parameters;
- has no streaming display, thinking display or stop button;
- has no `update_chat_meta` or `stop_chat_generation` facade methods, although Tauri exposes them at `commands.rs:1837` and `2078`;
- renders as content-sized panels inside a page scroll, leaving a large dead area at 920×620 instead of using the available viewport;
- does not anchor the composer to the bottom.

### 10. Models page lost management actions and filters

**Severity: High**

Missing compared with React Models:

- provider/backend filter;
- copy buttons for OpenAI/Codex qualified IDs and Claude gateway IDs;
- per-model enable/disable switches backed by `disabled_models`;
- “Test” action that opens chat with the selected model;
- model descriptions and supported-effort chips;
- a working search input (see finding 3).

### 11. Logs page lost filtering, details and live updates

**Severity: High**

Missing or broken compared with React Logs:

- request search is read-only;
- app-log level selector is absent;
- rows are not expandable into request details;
- live `request-log`/`app-log` event behavior is absent;
- only manual refresh repopulates logs; the five-second Rune periodic task refreshes status only;
- details such as request id, cache reads, measured/estimated usage, account inference and prompt preview are not surfaced equivalently.

### 12. Usage page is reduced to fixed 30-day tables

**Severity: Medium**

Missing compared with React Usage:

- 7/30/90-day range selector;
- reload by selected range;
- visual bar chart for tokens by day;
- account breakdown;
- several scan-oriented summary affordances.

Rune currently calls `usage_summary(Some(30))` unconditionally in `src/rune_app/state.rs`.

### 13. API-key regeneration is less safe and less discoverable

**Severity: Medium**

Evidence:

- React Overview has a per-gateway regeneration affordance with a two-click inline confirmation (“Нажмите ещё раз: старый токен перестанет работать”) in `desktop/src/OverviewView.tsx:202-258`.
- Rune has no per-gateway regeneration control.
- Rune Settings exposes “Перегенерировать” and invokes it immediately in one click (`src/rune_app/settings.rs`, security panel).

User impact: a destructive credential rotation is easier to trigger accidentally and harder to discover where users previously saw it.

### 14. Update presentation has small correctness and clarity issues

**Severity: Low/Medium**

Evidence:

- `update_panel` renders `Текущая версия {APP_VERSION} · {info.current_version}` in `src/rune_app/common.rs`. In production both values come from the same package version, so this can duplicate the same version twice.
- The same update panel is placed on both Overview and Settings, unlike the React information architecture.
- The titlebar update-ready button visually says only “Перезапустить” although its accessible label is “Перезапустить и обновить”; visually it can be confused with proxy restart.

### 15. Layout and responsive issues

**Severity: Medium**

Evidence from screenshots and element trees:

- `overview-stats/stat-tokens/#2` has an unwrapped text overflow warning in the exported tree.
- At wide sizes, four stat cells are laid out by `auto_fill_columns(230.0)`; the grid can reserve five columns, leaving a visible empty fifth column in the light theme.
- Gateway code snippets are clipped inside fixed-width cards with no obvious horizontal scrolling or wrapping strategy at narrow widths.
- Test chat does not use viewport height effectively.
- Several rows truncate model/account/path text very aggressively with fixed character counts rather than responsive layout.

### 16. Accessibility and keyboard interaction concerns

**Severity: Medium**

Evidence and impact:

- Search inputs expose read-only state (finding 3).
- One-line inputs expose a multiline role (finding 4).
- Chat list rows are focusable/clickable containers and contain a separately focusable delete button. Nested interactive elements create ambiguous focus order and hit-target behavior. They should be sibling controls or use a row action region with clear semantics.
- Many visual texts are hidden from accessibility and parent labels are used instead; that is acceptable in principle, but the audit did not verify every label against the visible text.
- Focus indication is visible, but keyboard behavior could not be fully validated because core inputs are broken and several controls are missing.

### 17. Backend/facade API surface is incomplete

**Severity: High architectural finding**

The Rune UI uses `Facade` (`desktop/src-tauri/src/facade.rs`) rather than Tauri commands. The facade currently covers basic status, proxy start/stop/restart, settings, models list, logs, usage, accounts snapshot, simple chat CRUD/send, updates, autostart and gateway writes.

Missing command-equivalent capabilities include at least:

- backend warm-up;
- provider runtime download;
- ACP registry and binary install;
- provider account add/login/remove/logout;
- custom ACP login/status/logout;
- machine-id regeneration;
- external-provider testing;
- proxy connection testing;
- system proxy state/apply/restore;
- chat metadata update and generation stop;
- main/tray window operations appropriate for desktop shell behavior.

This is the root architectural reason the Rune UI is thinner than the React UI.

## Positive observations

- The Rune shell is visually coherent and close to the product style: titlebar, sidebar, cards, statuses, accent themes and light/dark rendering are credible.
- The settings inputs that are bound (`host`, ports) do expose editing actions.
- The gateway cards already implement copy actions and write-config actions.
- Rune has a useful headless inspection/scripting workflow, and existing unit tests already exercise some navigation/settings behavior.
- Rune multi-window and tray APIs are sufficient for a proper custom tray popup; the current regression is not a platform limitation.

## Release recommendation

Do not ship the Rune UI as the default replacement for the React/Tauri UI until at least the Blocker items are fixed and verified. If the Rune binary must ship in this branch, keep it explicitly experimental and keep the Tauri UI as the production path.
