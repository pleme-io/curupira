---
kind: reference
watches: mcp-server/src/cli.ts, cli/src/cli.ts
checked: 2027-01-02
seal: 4c38752296a6
---
# The two command lines

Up: [README](../README.md) · what the server offers: [API](API.md)

`curupira-mcp` is the server and what runs beside it. `curupira` sets up a React project that uses
it. `--help` of each is the full list.

## `curupira-mcp`

| Command | Does |
|---|---|
| `stdio [--config PATH]` | the server over stdio, which is how Claude Code starts it |
| `start` | the server over WebSocket and SSE: `--port`, `--host`, `--env`, `--log-level`, `--config`, `--no-websocket`, `--no-sse`, `--no-health` |
| `dev [--port N]` | the same with values for development, port 8000 |
| `status`, `health` | asks a running server at `--url`; `status --tools` and `--resources` list them |
| `doctor` | says what is wrong with the server or its connection |
| `config` | `--show`, `--init`, `--set KEY=VALUE` |
| `posture [NAME]` | shows or sets the posture: `off`, or one the site stack defines |
| `warm` | applies the posture once: `--posture`, `--force`, `--port` |
| `reconcile [--once]` | keeps the posture's tabs as they should be, every `tick_seconds` |
| `strays [HOST] [adopt, dismiss or close]` | tabs open outside the posture |
| `route QUERY…` | which profile, driver and tools handle a site or an app |

`warm`, `reconcile` and `strays` use the workspace Chrome on `CURUPIRA_WORKSPACE_CHROME_PORT`, 9222
when it is unset.

## `curupira`

| Command | Does |
|---|---|
| `init` | sets up a React project: `--template`, `--force`, `--skip-install` |
| `validate [--fix]` | checks `curupira.yml` |
| `dev`, `start` | starts the server for the project: `--port` (8080), `--host`; `dev --open`, `start --daemon` |
| `debug` | one session on a component or a page: `--component`, `--url`, `--profile`, `--snapshot` |
