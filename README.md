# RustDesk AI Remote

**Let an AI agent drive any machine that runs RustDesk.** Nothing to install on the target: a
headless build of the RustDesk client connects with the real RustDesk protocol (password or
consent login, direct or relay, self-hosted or public server), and a small gateway turns the
session into screenshots and input for the agent.

## Based on RustDesk

This is **not** the RustDesk project and not a GitHub fork of it. The tree is a copy of
[rustdesk/rustdesk](https://github.com/rustdesk/rustdesk) at tag `1.5.5`, plus a small number of
our own commits on top (the `headless-client` binary and its WebSocket bridge). Everything
under `src/`, `libs/`, `flutter/` and the rest is upstream code, unmodified by us.

- Upstream project: **[rustdesk/rustdesk](https://github.com/rustdesk/rustdesk)**. Go there for
  the desktop app, the server, builds and support.
- The upstream README, as shipped with the 1.5.5 source: [`RUSTDESK_README.md`](RUSTDESK_README.md).
  It describes how to build the RustDesk app itself. Nothing in it is needed to use this project.
- Our changes are listed in [`docs/RUST_HEADLESS_CLIENT.md`](docs/RUST_HEADLESS_CLIENT.md):
  `src/bin/headless.rs`, `src/headless.rs`, `src/ws_bridge.rs` and a few lines in the `Cargo.toml`
  files. To follow a new upstream release we cherry-pick those commits onto the new tag.
- Not affiliated with or endorsed by RustDesk. Same licence as upstream (AGPL-3.0).

Two pieces, both Rust:

```
AI agent / script
   │  MCP (stdio or Streamable HTTP /mcp)  or  HTTP REST + bearer/agent token
   ▼
rd-mcp  ── session manager: per-agent ACLs, auto-reconnect, image compression,
   │       QA session recording, lease, encrypted device store
   │  WebSocket JSON on 127.0.0.1:<port>
   ▼
headless-client  ── a modified RustDesk 1.5.5 client: no window, frames/clipboard/files
   │  RustDesk protocol (E2E encrypted)
   ▼
target machine (the normal RustDesk install; Windows, Linux, Android, ...)
```

| Piece | Where in this repo | What it is |
|---|---|---|
| `rd-mcp` | [`gateway/`](gateway/) | MCP server and HTTP control API. Connect, screenshot, mouse and keyboard input, close. Ships with `rd-mcp-devices` (device store with sealed passwords) |
| `headless-client` | repository root | Upstream [RustDesk](https://github.com/rustdesk/rustdesk) tag `1.5.5` plus our headless client (`src/bin/headless.rs`, `src/headless.rs`, `src/ws_bridge.rs`). It is a full upstream tree, so this repository is that tree; upstream's own README is kept as [`RUSTDESK_README.md`](RUSTDESK_README.md) |

Linux only for the gateway and the client. The target can be any platform RustDesk supports.

## Quick start

### 1. Install the release (Homebrew, tarball, or self-update)

**Homebrew (macOS & Linux):**

```bash
brew tap hongkongkiwi-ai-lab/rustdesk-ai-remote
brew install rd-mcp
# or build latest main:
brew install --HEAD hongkongkiwi-ai-lab/rustdesk-ai-remote/rd-mcp
```

**Release tarball + built-in self-update:**

```bash
tar -xzf rd-mcp-<version>-<target>.tar.gz -C /tmp/rd-mcp-release
/tmp/rd-mcp-release/install.sh                    # -> $HOME/.local/opt/rd-mcp (or $RDMCP_PREFIX)
~/.local/opt/rd-mcp/rd-mcp --doctor                # health check
~/.local/opt/rd-mcp/rd-mcp --self-update           # check & install latest release (SHA-256 verified)
```

To bake a custom fork or mirror into `--self-update` at compile time, set `RDMCP_UPDATE_REPO=owner/repo` (or `RDMCP_UPDATE_BASE_URL=https://...`) when running `cargo build --release` in `gateway/` (defaults to `hongkongkiwi-ai-lab/rustdesk-ai-remote`). Runtime overrides: `--update-repo`, `--update-url`, `--self-update-check`, `--self-update-version`.

Or build from source (see below). `headless-client` must sit next to `rd-mcp`.

### 2. Add a device

```bash
~/.local/opt/rd-mcp/rd-mcp-devices add my-laptop --id <RustDesk ID> --password-stdin
```

The password is sealed with XChaCha20-Poly1305 and never appears in argv, logs or the session view.

### 3. Register it with your MCP host

```bash
~/.local/opt/rd-mcp/rd-mcp --mcp-config             # JSON snippet for the MCP host
~/.local/opt/rd-mcp/rd-mcp --mcp                    # MCP server on stdio
```

Tools: `connect`, `list_sessions`, `session_status`, `screenshot`, `input`, `close_session`,
`kill_all`, `reconnect`, `clipboard`, `file_transfer`, `recording`, `list_devices`,
`switch_display`, `terminal`, `system_action`, `wait_for_screen_change`.

### 4. Streamable HTTP MCP, Docker, and Apple Containers

Run both the REST API and Streamable HTTP MCP (`/mcp`) on one listener:

```bash
export RDAI_TOKEN="$(openssl rand -hex 32)"
./rd-mcp --http --mcp-http --listen 127.0.0.1:8090
./rd-mcp --mcp-config --mcp-http --listen 127.0.0.1:8090   # client JSON snippet
```

**Docker (multi-arch `linux/amd64` + `linux/arm64`):**

```bash
# Build locally or pull ghcr.io/hongkongkiwi-ai-lab/rustdesk-ai-remote:latest
docker build -f Containerfile -t rd-mcp:latest .
RDAI_TOKEN="$(openssl rand -hex 32)" docker compose -f docker/docker-compose.yml up -d
```

**Apple Containers (macOS 26+ Apple Silicon, native `linux/arm64`):**

```bash
./docker/apple-container.sh build              # or: --prebuilt dist/linux-arm64
RDAI_TOKEN="$(openssl rand -hex 32)" ./docker/apple-container.sh start --config docker/rd-mcp.example.toml
./docker/apple-container.sh devices            # manage encrypted device store inside container
./docker/apple-container.sh status
```

### Enhancements in this fork

- **Streamable HTTP MCP (`--mcp-http`) & Built-in TLS**: Native `rmcp` Streamable HTTP transport at `/mcp`, optional native Rustls HTTPS (`--tls-cert` + `--tls-key`), unauthenticated `/healthz`, Prometheus `/metrics`, and real-time SSE `/events`.
- **Multi-arch OCI containers (Docker & Apple Containers)**: [`Containerfile`](Containerfile), [`docker/Dockerfile.prebuilt`](docker/Dockerfile.prebuilt), [`docker/docker-compose.yml`](docker/docker-compose.yml), [`docker/apple-container.sh`](docker/apple-container.sh), and GitHub Actions workflow [`.github/workflows/rd-mcp-release.yml`](.github/workflows/rd-mcp-release.yml) publishing `linux/amd64` + `linux/arm64` precompiled tarballs and GHCR images.
- **Per-agent device permissions, guardrails & RustDesk Pro/API auth**: `[[agents]]` RBAC (`token_env`/`token_sha256`, `--mcp --agent <name>`), glob device allowlists, read-only mode, `allow_terminal`/`allow_system_actions`, `max_sessions`, `max_inputs_per_minute` rate limiting, `blocked_hotkeys`, `approval_webhook` human-in-the-loop gate, and optional `--rustdesk-api-url` (`/api/currentUser` auth + `/api/ab` address book sync). See [`docker/rd-mcp.example.toml`](docker/rd-mcp.example.toml).
- **Automatic reconnection, state verification & restart persistence**: `--auto-reconnect` with exponential backoff, target verification, screen/platform change detection, on-demand `reconnect`, and `--sessions-state-file` persisting non-secret session metadata across restarts.
- **Full RustDesk protocol coverage**: Multi-codec capture (VP9, VP8, AV1, H.264, H.265), multi-monitor `switch_display`, native `ConnType::TERMINAL` PTY (`terminal`), `system_action` (`lock_screen`, `ctrl_alt_del`, `restart`, Wake-on-LAN `wol`), direct-IP targets (`ip[:port]`), OS-account login + 2FA TOTP (`--auth-json-stdin`), text + PNG image `clipboard`, and `file_transfer`.
- **Agent vision & QA evidence**: `screenshot` resizing/cropping/grayscale/WebP/JPEG quality, compound `input` + `screenshot_after_ms`, `wait_for_screen_change` visual diff polling, and `recording` (`manifest.json`, secret-redacted `events.jsonl`, `frames/`, periodic `--record-interval-ms` timelapse, `report.html`, optional `session.mp4`).

Or use the HTTP API:

```bash
export RDAI_TOKEN="$(openssl rand -hex 32)"        # required; the gateway refuses to start without it
./rd-mcp --listen 127.0.0.1:8090

curl -s -H "Authorization: Bearer $RDAI_TOKEN" -H 'Content-Type: application/json' \
  localhost:8090/sessions -d '{"device":"my-laptop"}'
curl -s -H "Authorization: Bearer $RDAI_TOKEN" localhost:8090/sessions/<id>/screenshot -d '{"format":"jpeg"}'
```

Everything else (flags, config file, API, lease rules, tests) is in [`gateway/README.md`](gateway/README.md).

## Build from source

Both need a Rust toolchain. They are separate packages and build separately.

**Gateway**

```bash
cargo build --release          # in gateway/: rd-mcp and rd-mcp-devices
cargo test -j 6                # unit + integration tests, no real target needed
gateway/scripts/build-release.sh --client /path/to/headless-client   # release tarball
```

**Headless client** (in the clone root)

```bash
git clone https://github.com/spele1100/rustdesk-ai-remote.git
cd rustdesk-ai-remote
git submodule update --init libs/hbb_common
VCPKG_ROOT=/path/to/vcpkg cargo build --release --bin headless-client --features headless -j 6
# binary: target/release/headless-client
```

Details, the WebSocket API and what has been verified live: [`docs/RUST_HEADLESS_CLIENT.md`](docs/RUST_HEADLESS_CLIENT.md).

## Input commands

`mousemove`, `mousedown`, `mouseup`, `click`, `rightclick`, `doubleclick`, `drag`, `scroll`,
`keydown`, `keyup`, `keypress`, `key`, `type`, `hotkey`, `nav` (Android Back / Home / Recents),
and `release_all` for when a run stops halfway with buttons or modifiers still held.

## Status

Working software, used daily by its author against real machines over a self-hosted
RustDesk server: desktop targets (Windows, Linux) and Android devices, including taps,
swipes and the navigation keys. Rough edges are listed under "Known limitations" in
[`gateway/README.md`](gateway/README.md#known-limitations).

Not affiliated with or endorsed by RustDesk.

## History

The first version (April 2026) was a proof of concept with its own agent on the target and a
Node.js controller. It is archived in
[`spele1100/rustdesk-ai-remote-legacy`](https://github.com/spele1100/rustdesk-ai-remote-legacy).

## License

GNU Affero General Public License, version 3 only (`AGPL-3.0-only`), for `rd-mcp` and for
`headless-client` (a modified RustDesk). The full text is in [`LICENSE`](LICENSE).
