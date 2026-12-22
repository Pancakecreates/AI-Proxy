# Rune facade coverage inventory

`desktop/src-tauri/src/facade.rs` is the window-free bridge used by the Rune UI. This inventory records the deliberate coverage boundary after the UI parity remediation.

## Exposed through `Facade`

| Area | Operations |
| --- | --- |
| Proxy lifecycle | `runtime_status`, `start_proxy`, `stop_proxy`, `restart_proxy`, `shutdown` |
| Backend catalog | `list_models`, `warm_up_backends`, `warm_up_backend` |
| Settings | `settings`, `save_settings`, `regenerate_api_key`, `autostart_enabled`, `set_autostart` |
| Gateways | `write_gateway_config`, `router_proxy_status` |
| Chat | `list_chats`, `create_chat`, `update_chat_meta`, `delete_chat`, `get_chat_messages`, `send_chat_message` (with stream callback), `stop_chat_generation` |
| Accounts and runtimes | `detect_runtimes`, `accounts_and_quotas`, `download_provider_runtime`, `add_provider_account`, `login_provider_account`, `remove_or_logout_account`, `regenerate_machine_ids` |
| ACP | `get_acp_registry`, `install_acp_registry_binary`, `custom_acp_login_start`, `custom_acp_auth_status`, `custom_acp_logout` |
| External providers | `test_external_provider` |
| Network | `test_proxy_connection`, `system_proxy_state`, `apply_system_proxy`, `restore_system_proxy` |
| Logs and usage | `query_request_logs`, `query_app_logs`, `clear_logs`, `usage_summary` |
| Updates | `check_for_updates`, `get_update_download_state`, `download_update_headless`, `install_downloaded_update_headless` |

## Intentional differences from the Tauri host

- Tauri events are replaced by polling via `Latest` and state refreshes; `send_chat_message` accepts an explicit stream callback because the facade has no event bus.
- OS autostart registration is performed by the Rune UI through `Facade::autostart_enabled` / `Facade::set_autostart`; Tauri's dialog/opener/emitter plugins are not available.
- Custom ACP device login opens the verification URL in the system browser only when a Tauri `AppHandle` exists; Rune shows the URL and code with copy/open actions and polls `custom_acp_auth_status`.
- System proxy controls are Windows-only, matching `sysproxy.rs` on other platforms.
- Window/tray presence is owned by the Rune shell (`rune_app`), not the facade.
