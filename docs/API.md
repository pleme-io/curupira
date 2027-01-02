---
kind: reference
watches: mcp-server/src/mcp/tools/providers/, mcp-server/src/mcp/resources/, mcp-server/src/mcp/prompts/index.ts, mcp-server/src/infrastructure/container/app.container.ts#registerToolProviders, mcp-server/src/config/nexus-config.ts
checked: 2027-01-02
seal: 3e1caed686c9
---
# What the MCP server offers

Up: [README](../README.md) · the program: [CLI](CLI.md) · site profiles: [CLAUDE.md](../CLAUDE.md)

`tools/list` of a running server is the list, with each tool's parameters. This page says what
families there are. Every tool is there from the start; one that needs Chrome says so when no
Chrome is connected.

## Tools

| Family | Tools |
|---|---|
| Connect | `chrome_discover` `chrome_connect` `chrome_status` `chrome_disconnect` `chrome_launch` `chrome_kill` |
| The page | `cdp_navigate` `cdp_reload` `cdp_evaluate` `cdp_get_cookies` `cdp_set_cookie` `cdp_clear_cookies` |
| Where am I | `navigate` `reload` `back` `forward` `get_current_url` `get_history` `wait_for_navigation` |
| DOM | `dom_query_selector` `dom_click` `dom_get_text` `dom_get_attributes` `dom_set_value` `dom_wait_for_selector` |
| CSS | `css_get_computed_styles` `css_get_css_variables` `css_get_media_queries` `css_get_stylesheets` `css_get_animations` `css_inject_styles` |
| Console | `console_get_messages` `console_execute` `console_monitor` `console_clear` |
| Network | `network_enable` `network_disable` `network_get_requests` `network_mock_request` `network_throttle` `network_get_cookies` `network_clear_cookies` `network_clear_cache` |
| Storage | `get_local_storage` `set_local_storage` `get_session_storage` `get_cookies` `set_cookie` `clear_storage` `get_indexeddb_info` `get_storage_usage` |
| Debugger | `debugger_enable` `debugger_disable` `debugger_pause` `debugger_resume` `debugger_step` `debugger_set_breakpoint` `debugger_remove_breakpoint` `debugger_list_breakpoints` `debugger_set_exception_breakpoints` `debugger_get_stack_trace` `debugger_evaluate_expression` |
| Performance | `performance_get_metrics` `performance_start_timeline` `performance_stop_timeline` `performance_measure_js` `performance_memory_snapshot` `performance_get_coverage` `performance_analyze_runtime` |
| React | `react_detect_version` `react_get_component_tree` `react_find_component` `react_inspect_component` `react_inspect_hooks` `react_analyze_rerenders` `react_capture_state_snapshot` `react_profiler` |
| React's libraries | `react_router_*` `react_hook_form_*` `framer_motion_*` |
| State | `apollo_*` `zustand_*` `xstate_*` `tanstack_*` |
| Build and style | `vite_*` `panda_css_*` `framework_detect` `framework_version` `framework_devtools` |
| Live connections | `websocket_detect` `websocket_inspect` `websocket_send_message` `graphql_subscription_inspect` `realtime_connection_monitor` |
| Security | `security_scan` `validate_csp` `check_permissions` `sanitize_data` |
| Sites | `site_*`: a console or an app described as data, see [CLAUDE.md](../CLAUDE.md) |
| Pictures | off by default; `features.screenshots.enabled` brings `capture_screenshot`, `capture_element_screenshot`, `capture_viewport`, `create_pdf` and the screencast |

## Resources

| Address | Holds |
|---|---|
| `browser://status` | is Chrome connected, and what it can do |
| `dom://current` | the page's DOM |
| `network://requests`, `network://performance` | what the page asked for, and how long it took |
| `state://overview`, `state://react`, `state://apollo`, `state://xstate`, `state://zustand` | the state of the page's libraries |

## Prompts

`debug-lazy-loading` (`componentName`), `trace-graphql-error` (`operation`, `error`),
`profile-performance` (`component`, may be left out).

## Configuration

`mcp-server/config/base.yaml`, then the file of the environment (`NODE_ENV`, else `ENVIRONMENT`, else
`development`), then environment variables. `CURUPIRA_CONFIG_PATH` naming a `.yaml` or `.yml` file
takes the place of both files.

| Variable | Sets |
|---|---|
| `SERVER_HOST` `SERVER_PORT` `SERVER_ENVIRONMENT` | `server.*` |
| `LOGGING_LEVEL` `LOGGING_PRETTY` | `logging.*` |
| `TRANSPORT_WEBSOCKET_ENABLED` `TRANSPORT_HTTP_ENABLED` `TRANSPORT_SSE_ENABLED` | `transports.*` |
| `AUTH_ENABLED` `AUTH_JWT_SECRET` | `auth.*` |
| `CHROME_ENABLED` `CHROME_SERVICE_URL` `CHROME_DISCOVERY_*` | `chrome.*` |
| `RATE_LIMIT_ENABLED` `RATE_LIMIT_MAX` `CORS_ORIGINS` | limits and origins |
| `STORAGE_MINIO_*` | where large pictures go, see [minio-integration](../mcp-server/docs/minio-integration.md) |
| `FEATURES_SCREENSHOTS_ENABLED` `CURUPIRA_SITES_PER_PAGE_TOOLS` | `features.*` |
