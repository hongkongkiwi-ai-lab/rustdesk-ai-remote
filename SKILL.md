---
name: rustdesk-ai-remote
description: Control remote desktops over the RustDesk E2E-encrypted protocol using the local `rd-mcp` gateway, `headless-client`, and `rd-mcp-devices` CLI/TUI. Use when an agent needs to connect to RustDesk targets, capture screenshots, run OCR or decision-model clicks, send input, transfer files, or run remote terminal commands.
license: AGPL-3.0-only
---

# rustdesk-ai-remote (`rd-mcp`)

Native Rust MCP server and headless RustDesk client for AI remote desktop control. Supports stdio MCP, Streamable HTTP MCP, Unix socket MCP, and a bearer-authenticated REST API with per-agent ACLs, encrypted device storage, OCR, and QA session recording.

## Installation

### Homebrew (macOS / Linux)

```sh
brew tap hongkongkiwi-ai-lab/tap
brew install rd-mcp
```

### Prebuilt Release Tarball

```sh
curl -fsSL https://github.com/hongkongkiwi-ai-lab/rustdesk-ai-remote/releases/latest/download/rd-mcp-<target>.tar.gz | tar -xz -C /tmp/rd-mcp-release
/tmp/rd-mcp-release/install.sh   # installs rd-mcp, rd-mcp-devices, and headless-client
rd-mcp --doctor
```

Upgrade an existing release install with `rd-mcp --self-update` (check only with `--self-update-check`).

### Container (Docker / Apple Container)

```sh
export RDAI_TOKEN="$(openssl rand -hex 32)"
docker compose -f docker/docker-compose.yml up -d
curl -s http://127.0.0.1:8090/healthz
```

## CLI Usage

### Gateway (`rd-mcp`)

```sh
# Health check (verifies headless-client, device store, and config)
rd-mcp --doctor

# Print ready-to-paste MCP client config snippet
rd-mcp --mcp-config                                  # stdio (generic)
rd-mcp --mcp-config --mcp-config-client claude       # generic | claude | codex | gemini | opencode
rd-mcp --mcp-config --mcp-http --listen 127.0.0.1:8090

# Run MCP over stdio
rd-mcp --mcp [--config rd-mcp.toml] [--agent qa-bot]

# Run Streamable HTTP MCP (+ optional REST API)
export RDAI_TOKEN="$(openssl rand -hex 32)"
rd-mcp --mcp-http --host 127.0.0.1 --port 8090
rd-mcp --http --mcp-http --listen 127.0.0.1:8090 --config rd-mcp.toml

# Run over a local Unix domain socket and relay stdio clients to it
rd-mcp --mcp-socket /tmp/rd-mcp.sock
rd-mcp --mcp-stdio /tmp/rd-mcp.sock
```

Key flags:
- **Transport & Auth:** `--mcp`, `--http`, `--mcp-http`, `--mcp-path <PATH>` (default `/mcp`), `--listen <ADDR>` (default `127.0.0.1:8090`), `--host <HOST>`, `--port <PORT>`, `--token` / `--api-key <SECRET>`, `--tls-cert <PEM>`, `--tls-key <PEM>`, `--allowed-hosts <LIST>`
- **Proxy:** `--proxy <URL>`, `--no-proxy <LIST>`
- **Devices & RustDesk:** `--config <TOML>`, `--agent <NAME>`, `--devices-db <PATH>`, `--devices-key <PATH>`, `--default-server <HOST[:PORT]>`, `--default-key <KEY>`, `--rustdesk-api-url <URL>`, `--client-command <TEMPLATE>`
- **Reliability & Recording:** `--auto-reconnect`, `--max-reconnect-attempts <N>`, `--record-all`, `--record-video`, `--recordings-dir <DIR>`, `--metrics-public`, `--approval-webhook <URL>`
- **Decision Models:** `--list-decision-models`, `--download-decision-model <ID>`, `--decision-model-provider <typesafe|local|openai>`, `--decision-model-name <ID>`

### Device Store (`rd-mcp-devices`)

```sh
rd-mcp-devices                  # interactive TUI
rd-mcp-devices path             # show SQLite DB and key file paths
rd-mcp-devices list             # list saved devices (no passwords shown)
printf '%s\n' "$PW" | rd-mcp-devices add --name win-qa-01 --target-id 123456789 --server hbbs.example.com --password-stdin
rd-mcp-devices remove win-qa-01
```

## Environment Variables

| Variable | Purpose |
|---|---|
| `RDAI_TOKEN` | Bearer token for HTTP / Streamable HTTP MCP (also read via `--token` / `--api-key`) |
| `MCP_API_KEY` | Fallback bearer token when `RDAI_TOKEN` is unset |
| `MCP_PROXY`, `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `SOCKS_PROXY` | Outbound proxy URL (overridden by `--proxy`) |
| `NO_PROXY` | Comma-separated proxy bypass list (overridden by `--no-proxy`) |
| `RUST_LOG` | Log filter for stderr tracing output |

## MCP Setup

### Stdio

```json
{
  "mcpServers": {
    "rd-mcp": {
      "command": "rd-mcp",
      "args": ["--mcp"]
    }
  }
}
```

### Streamable HTTP

Start `rd-mcp --mcp-http --listen 127.0.0.1:8090` with `RDAI_TOKEN` set, then configure your MCP client to connect to `http://127.0.0.1:8090/mcp` with header `Authorization: Bearer ${RDAI_TOKEN}`. Health endpoints: `GET /health` and `GET /healthz`.

## MCP Tools (21)

- **Sessions & Devices:** `connect`, `list_sessions`, `session_status`, `session_history`, `reconnect`, `list_devices`, `close_session`, `kill_all`
- **Screen & Vision:** `screenshot`, `find_text`, `click_text`, `click_mark`, `wait_for_change`, `wait_for_condition`, `switch_display`
- **Input & Clipboard:** `input`, `clipboard`
- **Files, Terminal & System:** `file_transfer`, `terminal`, `system_action`, `wake_on_lan`
