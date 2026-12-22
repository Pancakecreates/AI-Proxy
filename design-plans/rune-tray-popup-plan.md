# Custom Rune tray popup implementation plan

This document is a self-contained design for restoring the Windows tray behavior of the production React/Tauri app in the Rust/Rune UI.

## Current production behavior to preserve

The React/Tauri build uses two different surfaces:

1. Left-clicking the tray icon opens and focuses the main window.
2. Right-clicking the tray icon opens a custom frameless popup window near the tray icon.

The custom popup is implemented by `desktop/src/TrayMenu.tsx` and `desktop/src-tauri/src/lib.rs`. It:

- uses the application theme, accent and language;
- has rounded corners and no native frame;
- measures its content and resizes before display;
- positions itself near the tray click and inside the monitor work area;
- hides when it loses focus or when Escape is pressed;
- shows proxy status, model count and Anthropic/OpenAI ports;
- opens the main window;
- checks, downloads and installs updates with progress;
- toggles and restarts the proxy;
- quits the application.

The current Rune build instead uses a procedurally generated orange icon and the operating system's native menu. That is the regression to remove.

## Rune capabilities confirmed

The pinned Rune revision (`311cae7`) already provides the required primitives:

- `TrayEvent::Activate { token }` for primary click.
- `TrayEvent::MenuOpened` before a context menu opens. On Windows this event is emitted even when the configured native menu is empty, so an app can use it as the trigger for its own popup.
- `Tray::rect() -> Option<[x, y, width, height]>` on Windows and macOS, in physical desktop pixels.
- `Tray::set_highlighted(bool)` for platforms that support popover-style tray state.
- `App::shared_window(SharedWindowSpec)` for a secondary window sharing the main app state.
- `Cx::window_key()` / `Tx::window_key()` for distinguishing windows.
- `WindowOptions::default().visible(false).borderless(true).transparent(true).resizable(false)` plus positioning and always-on-top options.
- `WindowHandle::{open,show,focus,set_position,close}`.
- `.on_focus(|_, focused, tx| if !focused { tx.close_window() })` for auto-hide behavior; Rune's launcher example uses this pattern.
- `Tx::quit` plus `App::on_quit_cleanup` for bounded graceful shutdown work during application exit.
- `WindowHandle::with_raw_handle` / platform window hooks if exact DWM rounding or Windows foreground rules need a platform-specific adjustment.

No Rune framework fork is required for the first implementation.

## Proposed architecture

### Window layout

Use two windows sharing the same `State`:

1. `main` — existing primary application window.
2. `tray-popup` — secondary shared window rendering a compact tray popup view.

`pages::view` can remain the main-window view. Add a separate `tray_popup::view` function registered in the secondary `SharedWindowSpec`. Inside shared state, keep tray-popup transient data in a small struct, for example:

```rust
pub struct TrayPopupState {
    pub open: bool,
    pub anchor: Option<[i32; 4]>,
    pub update_phase: TrayUpdatePhase,
}
```

Do not duplicate persistent application state. The popup reads the same `settings`, `status`, `update_info`, `update_download` and busy flags as the main window.

### Tray creation

- Decode the canonical `desktop/src-tauri/icons/32x32.png` into `TrayIcon` instead of using `tray_icon_rgba()` procedural pixels.
- On Windows, create the tray with an empty native menu so the OS menu does not appear.
- Handle events as follows:
  - `TrayEvent::Activate` → open/focus the main window.
  - `TrayEvent::MenuOpened` → refresh status/update state, then open the custom popup.
  - Keep a native-menu fallback only for platforms or failure modes where the custom popup cannot be positioned.

Because the callback is installed before `Tray::new` returns, use the existing `Arc<Mutex<Option<Tray>>>` slot pattern so the callback can later query `Tray::rect()` and update highlight state.

### Popup positioning

Implement a pure helper so it can be unit-tested:

```rust
fn popup_position(
    tray_rect: [i32; 4],
    popup_size: (i32, i32),
    work_area: [i32; 4],
) -> (i32, i32)
```

Rules:

- Prefer horizontally centered under/over the tray icon.
- On a bottom taskbar, place above the icon with a small gap.
- On a top taskbar, place below the icon.
- Clamp x/y inside the work area with a small margin.
- If tray rect is unavailable, use a bottom-right fallback within the primary work area.

The initial implementation can use the primary monitor/work area if per-monitor lookup is not yet exposed. A follow-up should use the monitor containing the tray rectangle.

### Open/close lifecycle

On `MenuOpened`:

1. Request fresh runtime status and update download state.
2. Query `Tray::rect()`.
3. Compute popup position.
4. Call `tray_popup_handle.set_position(position)`.
5. Call `open()`, `show()` and `focus()` as required by Rune's window lifecycle.
6. Set tray highlighted where supported.

On focus loss, Escape or after an action that closes the popup:

1. Close the popup window.
2. Clear tray highlight.
3. Reset transient result messages that should not persist, matching `TrayMenu.tsx` behavior.

For actions:

- Open window: close popup, then focus main.
- Toggle/restart: start the action, close popup.
- Quit: close popup and run the shared graceful shutdown path.
- Update check/download: keep popup open while progress updates, because the user benefits from visible progress.
- Install update: run the existing install path and then graceful process exit/restart behavior.

### Popup content

Mirror the production popup closely:

Header:

- application mark and `AI Proxy`;
- status pill: starting / running with model count / stopped.

Endpoint row:

- Anthropic state and port;
- OpenAI state and port.

Main actions:

- Open window;
- Check updates / checking / downloading percent;
- update-ready action;
- proxy switch;
- Restart proxy when running;
- Quit.

Visual behavior:

- use current theme and accent tokens;
- width around 264 logical px;
- compact 12px text;
- rounded outer surface;
- no native titlebar;
- keyboard-focusable buttons and switch semantics;
- visible focus ring;
- accessible labels matching visible text.

### Shutdown integration

Before implementing the popup, add a single graceful quit path:

```rust
fn quit_gracefully(s: &mut State, tx: &mut Tx)
```

It should:

1. prevent duplicate shutdown execution;
2. request `Tx::quit`/`AppHandle::quit` rather than terminating the process directly;
3. stop proxy/backend workers through the facade-owned cleanup path, using `App::on_quit_cleanup` where asynchronous or blocking cleanup must be bounded;
4. keep the update-install exit path explicit so the Windows update helper can replace binaries.

Use this path for tray Quit, main-window close-to-exit and update installation. Do not call a bare `AppHandle::quit` from tray actions without the cleanup hook.

## Implementation steps

1. **Canonical icon**
   - Remove procedural icon generation.
   - Decode `icons/32x32.png` once at startup.
   - Verify the exported tray pixels match the canonical alpha and colors.

2. **Graceful quit primitive**
   - Add shared shutdown state and use it for all quit paths.
   - Add unit tests for idempotency if the facade abstraction allows it.

3. **Secondary window skeleton**
   - Register `tray-popup` with `SharedWindowSpec`.
   - Start hidden, borderless, transparent and non-resizable.
   - Render a static themed popup.
   - Verify screenshot/tree keys in a headless or scripted window run.

4. **Tray event integration**
   - Set native menu empty on Windows.
   - Wire `Activate` to main-window open/focus.
   - Wire `MenuOpened` to popup open.
   - Use `Tray::rect()` and the tested positioning helper.
   - Close on focus loss and Escape.

5. **Functional rows**
   - Implement open, proxy toggle, restart and quit through existing state actions.
   - Surface busy/error state without blocking unrelated controls.

6. **Update rows**
   - Reuse `check_updates`, download and install state actions.
   - Show checking, downloading percent, ready-to-install, up-to-date and error states.
   - Keep transient none/error messages only while popup remains open, matching the production popup.

7. **Platform behavior**
   - Windows: custom popup is the primary target.
   - macOS: use the same popup if `Tray::rect()` and focus behavior verify cleanly; otherwise keep a documented native-menu fallback.
   - Linux: keep native menu unless tray rectangle support appears, because `Tray::rect()` currently returns `None` for StatusNotifierItem hosts.

8. **Windows shell polish**
   - Verify rounded corners and border rendering. If Rune's transparent borderless window already rounds cleanly, do not add DWM code.
   - If a native frame or square corners appear, use `WindowHandle::with_raw_handle` plus the same DWM attributes used by the Tauri implementation.
   - Verify foreground activation rules on Windows; use Rune's activation token/focus path first.

## Test plan

### Unit tests

- `popup_position` cases:
  - bottom taskbar near right edge;
  - top taskbar;
  - left/right clamping;
  - tiny work area;
  - missing/invalid rectangle fallback.
- Tray menu model:
  - Windows custom mode has no native menu items;
  - fallback mode has Open/Toggle/Restart/Quit.
- State actions:
  - toggle uses start when stopped and stop when running;
  - quit shutdown is idempotent;
  - transient update result resets when popup closes.

### Scripted/headless UI tests

Expose stable keys:

- `tray-open-window`
- `tray-check-updates`
- `tray-install-update`
- `tray-proxy-toggle`
- `tray-restart-proxy`
- `tray-quit`

Assert:

- all keys exist in the popup accessibility tree;
- buttons are focusable and labeled;
- status and port text render;
- Escape/focus-loss close behavior is represented in window state;
- no native-menu-only actions are required for core operation.

### Manual Windows verification

1. Left-click tray icon: main window opens/focuses.
2. Right-click tray icon: custom popup appears next to the actual icon, not a native menu.
3. Click outside: popup disappears.
4. Escape: popup disappears.
5. Toggle proxy on/off from popup.
6. Restart proxy from popup.
7. Check updates; observe progress and ready/error state.
8. Change theme/accent/language in main settings and reopen popup; popup reflects them.
9. Close main window with minimize-to-tray enabled/disabled and verify correct behavior.
10. Quit from tray and verify proxy/backend child processes are cleaned up.

## Risks and mitigations

- **Native menu appears before custom popup**: mitigated by using an empty menu on Windows; `MenuOpened` still fires.
- **Popup focus cannot be taken due to Windows foreground rules**: use Rune activation/focus primitives first; only then consider a scoped Win32 foreground workaround.
- **Tray rect unavailable on Linux**: keep native-menu fallback; do not block Windows parity on Linux popup support.
- **Shared-window state coupling**: keep popup transient state small and read canonical data from existing `State`; do not duplicate settings/status.
- **Shutdown races**: centralize shutdown and make it idempotent before wiring Quit into the popup.
