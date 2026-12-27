# RustDesk AI Remote (`rd-mcp`)

[![CI & Release](https://github.com/hongkongkiwi-ai-lab/rustdesk-ai-remote/actions/workflows/rd-mcp-release.yml/badge.svg)](https://github.com/hongkongkiwi-ai-lab/rustdesk-ai-remote/actions/workflows/rd-mcp-release.yml)
[![Homebrew Tap](https://img.shields.io/badge/homebrew-hongkongkiwi--ai--lab%2Ftap-orange)](https://github.com/hongkongkiwi-ai-lab/homebrew-tap)
[![Container](https://img.shields.io/badge/OCI-Docker%20%7C%20Apple%20Containers-blue)](Containerfile)
[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-green.svg)](LICENSE)

**Native Rust MCP server and headless RustDesk client for autonomous AI remote desktop control.**
Nothing extra to install on the target machine: a headless RustDesk 1.5.5 client connects with the real E2E-encrypted RustDesk protocol (Windows, Linux, macOS, Android), while `rd-mcp` exposes a secure MCP (stdio & Streamable HTTP) and REST control gateway.

Forked from [`spele1100/rustdesk-ai-remote`](https://github.com/spele1100/rustdesk-ai-remote) and extended for autonomous multi-agent, VPS, Docker, and Apple Containers deployments.

---

## Architecture

```
AI Agent / MCP Host (Claude, Pi, Grokbot, scripts)
   │  MCP over stdio (--mcp)
   │  MCP over Streamable HTTP (--mcp-http -> /mcp)
   │  HTTP REST API + SSE /events + Prometheus /metrics
   │  Auth: Bearer token (RDAI_TOKEN | [[agents]] RBAC | RustDesk Pro /api/currentUser)
   │  Optional native Rustls TLS (--tls-cert / --tls-key)
   ▼
rd-mcp (gateway/)
   ├── Per-agent ACLs, rate limiting, blocked hotkeys, approval webhook
   ├── Automatic reconnection with exponential backoff & state verification
   ├── Screenshot resizing, cropping, grayscale, WebP/JPEG compression & visual diff wait
   ├── QA session recording (JSONL audit trail, frames, timelapse, HTML report, MP4)
   ├── Encrypted SQLite device store (XChaCha20-Poly1305) & cross-restart session state
   │
   │  WebSocket JSON on 127.0.0.1:<port> (one isolated child per session)
   ▼
headless-client (src/bin/headless.rs)
   ├── Multi-codec frame capture (VP9, VP8, AV1, H.264, H.265) & multi-monitor switching
   ├── Mouse, keyboard, hotkeys, Android navigation, text + PNG clipboard
   ├── Native file transfer (ConnType::FILE_TRANSFER) & PTY terminal (ConnType::TERMINAL)
   ├── Direct IP, permanent password (--password-stdin), OS login + 2FA TOTP (--auth-json-stdin)
   │
   │  RustDesk Protocol (E2E encrypted, direct or self-hosted/public relay)
   ▼
Target Machine (stock RustDesk install — Windows, Linux, macOS, Android)
```

---

## Quick Start

### Option 1: Homebrew (macOS & Linux)

```bash
brew tap hongkongkiwi-ai-lab/tap
brew install rd-mcp
```

Or build the latest `main` branch:

```bash
brew install --HEAD hongkongkiwi-ai-lab/tap/rd-mcp
```

> **Note on macOS:** `rd-mcp` and `rd-mcp-devices` run natively on macOS. Because `headless-client` targets Linux, run the full stack inside an **Apple Container** or **Docker** on macOS (see Options 2 & 3 below).

### Option 2: Apple Containers (macOS 26+ Apple Silicon, native `linux/arm64`)

```bash
# Build native linux/arm64 OCI image (or pull ghcr.io/hongkongkiwi-ai-lab/rustdesk-ai-remote:latest)
./docker/apple-container.sh build

# Copy and edit the example config if using per-agent ACLs or a self-hosted server
cp docker/rd-mcp.example.toml rd-mcp.toml

# Start detached container (exposes REST + Streamable HTTP MCP on 127.0.0.1:8090)
export RDAI_TOKEN="$(openssl rand -hex 32)"
./docker/apple-container.sh start --config rd-mcp.toml

# Manage encrypted devices inside the container
./docker/apple-container.sh devices
./docker/apple-container.sh status
```

### Option 3: Docker & Docker Compose (Linux & macOS, `linux/amd64` + `linux/arm64`)

```bash
export RDAI_TOKEN="$(openssl rand -hex 32)"
docker compose -f docker/docker-compose.yml up -d
curl -s http://127.0.0.1:8090/healthz
```

Build locally from source:

```bash
docker build -f Containerfile -t rd-mcp:latest .
# Or package precompiled binaries quickly:
docker build -f docker/Dockerfile.prebuilt --build-arg BIN_DIR=dist/linux-amd64 -t rd-mcp:latest .
```

### Option 4: Precompiled Release Tarball + Built-in Self-Update

Download the tarball for your platform from [GitHub Releases](https://github.com/hongkongkiwi-ai-lab/rustdesk-ai-remote/releases):

```bash
tar -xzf rd-mcp-<version>-<target>.tar.gz -C /tmp/rd-mcp-release
/tmp/rd-mcp-release/install.sh          # installs to ~/.local/opt/rd-mcp (or $RDMCP_PREFIX)
~/.local/opt/rd-mcp/rd-mcp --doctor
~/.local/opt/rd-mcp/rd-mcp --self-update
```

---

## Registering with an MCP Host

### Stdio MCP (`--mcp`)

```bash
rd-mcp --mcp-config                     # prints ready-to-paste JSON snippet
rd-mcp --mcp                            # runs MCP on stdio
rd-mcp --mcp --config rd-mcp.toml --agent qa-bot   # enforce a specific [[agents]] policy
```

### Streamable HTTP MCP (`--mcp-http`)

```bash
export RDAI_TOKEN="$(openssl rand -hex 32)"   # or MCP_API_KEY / --api-key
rd-mcp --http --mcp-http --host 127.0.0.1 --port 8090
# Equivalent with --listen:
rd-mcp --http --mcp-http --listen 127.0.0.1:8090
rd-mcp --mcp-config --mcp-http --listen 127.0.0.1:8090
```

Both `/health` and `/healthz` return unauthenticated liveness JSON (`{"status":"ok","version":"..."}`), and Streamable HTTP MCP is served at `/mcp` (configurable via `--mcp-path`).

Produces:

```json
{
  "mcpServers": {
    "rd-mcp": {
      "url": "http://127.0.0.1:8090/mcp",
      "headers": {
        "Authorization": "Bearer ${RDAI_TOKEN}"
      }
    }
  }
}
```

---

## MCP Tools Reference (21 Tools)

| Tool | Purpose | Key Arguments |
|---|---|---|
| `connect` | Start a session (named device, RustDesk ID, or direct `ip[:port]`) | `device` \| `target_id`, `password?`, `os_username?`, `os_password?`, `totp?`, `server?`, `key?`, `wait_s?`, `auto_reconnect?`, `max_reconnect_attempts?`, `record?`, `record_interval_ms?` |
| `list_sessions` | List sessions visible to caller with lease, reconnect & recording status | — |
| `session_status` | Detailed view for one session including recent compact action history (does not renew idle lease) | `id` |
| `session_history` | Search & paginate content-free action history for a session | `id`, `query?`, `before?`, `limit?` |
| `screenshot` | Capture screen with optional resizing, cropping, grayscale, ETag skip, grid & OCR Set-of-Marks overlay | `id`, `max_width?`, `max_height?`, `format?` (`jpeg`\|`png`\|`webp`), `quality?` (`1..=100`), `crop?`, `grayscale?`, `if_changed_since?`, `grid?`, `grid_cols?`, `grid_rows?`, `ocr_marks?` |
| `find_text` | Run OCR + fuzzy label ranker on the current screen (optional crop) | `id`, `query`, `crop?`, `limit?` |
| `click_text` | Locate visible text via OCR (with optional decision-model disambiguation) and click it | `id`, `query`, `button?`, `crop?`, `wait_settle_ms?`, `return_screenshot?`, `if_frame_gen?` |
| `click_mark` | Click a numbered OCR mark (`ocr_marks=true`) or grid cell (`grid=true`, e.g. `B4`) | `id`, `mark?` \| `cell?`, `button?`, `allow_stale?`, `wait_settle_ms?`, `return_screenshot?`, `if_frame_gen?` |
| `input` | Forward single or batched mouse/keyboard/hotkey/drag/`drag_path`/`tripleclick`/`middleclick`/scroll/`nav`/`release_all` | `id`, `command?` \| `commands?`, `coord_space?` (`native`\|`screenshot`\|`normalized`\|`thousandths`), `delay_ms?`, `wait_settle_ms?`, `settle_preset?`, `settle_between_batch?`, `return_screenshot?`, `paste_threshold?`, `shift_enter_newlines?`, `if_frame_gen?`, `block_on_loop_stop?` |
| `wait_for_screen_change` | Poll until screen visually changes or settles (`mode="change"`\|`"settle"`) and return image | `id`, `mode?`, `timeout_s?`, `poll_ms?`, `min_diff_percent?`, `max_cell_threshold?`, `max_width?`, `format?`, `quality?` |
| `wait_for_condition` | Poll OCR text until the configured `[decision_model]` judges a natural-language condition true | `id`, `condition`, `timeout_s?`, `poll_ms?`, `crop?`, `return_screenshot?` |
| `switch_display` | Switch active monitor on multi-monitor peers | `id`, `display` (0-based) |
| `clipboard` | Read or write remote text and PNG (`image_base64`) clipboard | `id`, `action` (`get`\|`set`), `text?`, `image_base64?` |
| `file_transfer` | Manage remote files (`ConnType::FILE_TRANSFER`, size-capped) | `id`, `action` (`list`\|`download`\|`upload`\|`mkdir`\|`remove`), `remote_path`, `content_base64?`, `include_hidden?` |
| `terminal` | Run shell commands or interactive PTY (`ConnType::TERMINAL`) | `id`, `action` (`exec`\|`open`\|`write`\|`read`\|`close`), `command?`, `data?`, `rows?`, `cols?`, `timeout_ms?` |
| `system_action` | Remote power/system actions & Wake-on-LAN | `id?`, `action` (`lock_screen`\|`ctrl_alt_del`\|`restart`\|`wol`), `mac?`, `broadcast?` |
| `recording` | Control QA evidence recording (JSONL, frames, timelapse, HTML report) | `id`, `action` (`start`\|`stop`\|`status`), `interval_ms?` |
| `reconnect` | Reconnect a session with a fresh client & verify target/screen state | `id` |
| `list_devices` | List named devices from local store & RustDesk Pro address book (no secrets) | — |
| `close_session` | `release_all`, finalize recording, terminate client | `id` |
| `kill_all` | Close all sessions permitted for caller | — |

---

## HTTP REST & Observability Endpoints

All endpoints except `/healthz` (and `/metrics` when `--metrics-public` is set) require `Authorization: Bearer <token>`.

| Method | Path | Description |
|---|---|---|
| `GET` | `/health`, `/healthz` | Unauthenticated liveness probe (`{"status":"ok","version":"..."}`) |
| `GET` | `/metrics` | Prometheus 0.0.4 metrics (active sessions, inputs, screenshots, reconnects, denials) |
| `GET` | `/events` | Real-time SSE stream of session lifecycle & state-change events (scoped by agent) |
| `ANY` | `/mcp` | Streamable HTTP MCP transport (enabled by `--mcp-http` / `mcp_http = true`) |
| `GET` | `/devices` | List permitted devices (local store + RustDesk Pro address book) |
| `POST` | `/sessions` | Create session |
| `GET` | `/sessions` | List caller's sessions |
| `GET` / `DELETE` | `/sessions/{id}` | Inspect or close session |
| `GET` | `/sessions/{id}/history` | Search & paginate content-free action history (`query`, `before`, `limit`) |
| `POST` | `/sessions/{id}/screenshot` | Capture/crop/resize/compress screenshot (`if_changed_since`, `grid`, `ocr_marks`) |
| `POST` | `/sessions/{id}/find_text` | OCR + fuzzy text search on current screen |
| `POST` | `/sessions/{id}/click_text` | OCR-grounded text click (with optional decision-model disambiguation) |
| `POST` | `/sessions/{id}/click_mark` | Click numbered OCR mark or grid cell |
| `POST` | `/sessions/{id}/input` | Send single or batched input command (`coord_space`, `wait_settle_ms`, `if_frame_gen`) |
| `POST` | `/sessions/{id}/input/batch` | Alias for batched input commands |
| `POST` | `/sessions/{id}/wait_screen_change` | Wait for visual change or settle (`mode: "change" \| "settle"`) |
| `POST` | `/sessions/{id}/wait_condition` | Poll OCR until `[decision_model]` judges natural-language condition true |
| `POST` | `/sessions/{id}/display` | Switch active display (`{"display": 1}`) |
| `GET` / `POST` | `/sessions/{id}/clipboard` | Get or set text/PNG clipboard |
| `POST` | `/sessions/{id}/files` | File transfer (`list`, `download`, `upload`, `mkdir`, `remove`) |
| `POST` | `/sessions/{id}/terminal` | Native PTY terminal (`exec`, `open`, `write`, `read`, `close`) |
| `POST` | `/sessions/{id}/system` | Remote system action (`lock_screen`, `ctrl_alt_del`, `restart`, `wol`) |
| `POST` | `/sessions/{id}/reconnect` | Manual reconnect + state verification |
| `GET` / `POST` | `/sessions/{id}/recording[/{start,stop}]` | QA evidence recording lifecycle |
| `POST` | `/wol` | Send Wake-on-LAN magic packet without an active session |
| `POST` | `/kill` | Close all sessions permitted for caller |

---

## Security, Per-Agent RBAC & RustDesk Auth

### Encrypted Device Store

Manage named devices locally with `rd-mcp-devices` (TUI or CLI). Passwords are sealed with XChaCha20-Poly1305 (`devices.db` + `devices.key` `0600`) and piped to `headless-client` on stdin — never in argv, logs, or API responses.

```bash
rd-mcp-devices                                 # interactive TUI
printf '%s\n' "$PW" | rd-mcp-devices add --name win-qa-01 --target-id 123456789 --server hbbs.example.com --password-stdin
```

### Per-Agent Permissions & Guardrails

Define `[[agents]]` in `rd-mcp.toml` (see [`docker/rd-mcp.example.toml`](docker/rd-mcp.example.toml)):

- **Tokens**: `token_env = "QA_BOT_TOKEN"` or `token_sha256 = "<64-hex>"` (never plaintext in TOML).
- **Device scoping**: glob allowlist `devices = ["win-qa-*", "android-?"]`, `allow_ad_hoc = false`.
- **Capabilities**: `allow_input`, `allow_clipboard`, `allow_file_transfer`, `allow_terminal`, `allow_system_actions`, `allow_kill_all`.
- **Guardrails**: `max_sessions`, `max_inputs_per_minute` (`429`), `blocked_hotkeys = ["ctrl+alt+delete", "alt+f4"]` (`403`), and `approval_webhook` (HTTP POST gate requiring `{"approved": true}`).
- **Session isolation**: Agents can only view, control, or terminate their own sessions.

### RustDesk Server Pro / `rustdesk-api` Auth

Set `--rustdesk-api-url https://rustdesk.example.com` (or `rustdesk_api_url` in `rd-mcp.toml`):
- Incoming `Authorization: Bearer <access_token>` tokens are validated via `/api/currentUser` (cached 60 s).
- The caller's `/api/ab` address book peers appear in `list_devices` and `connect`, and `access_token` is forwarded to `headless-client` over `--auth-json-stdin`.

### Built-in TLS

Serve HTTPS directly without a reverse proxy:

```bash
rd-mcp --http --mcp-http --host 0.0.0.0 --port 8443 --tls-cert /etc/rd-mcp/cert.pem --tls-key /etc/rd-mcp/key.pem
```

### Outbound Proxy Support

All outbound HTTP requests from `rd-mcp` (approval webhooks, RustDesk Server Pro API, decision-model downloads/endpoints, and `--self-update`) support unified HTTP, HTTPS, and SOCKS (`http://`, `https://`, `socks5://`, `socks5h://`, `socks4://`, `socks4a://`) proxy configuration.

**Precedence:**
1. Explicit CLI flags: `--proxy <URL>` and `--no-proxy <LIST>` (highest priority; overrides all proxy environment variables).
2. `MCP_PROXY` environment variable (overrides standard proxy env vars).
3. Standard environment variables (case-insensitive, uppercase checked before lowercase): `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `SOCKS_PROXY`, and `NO_PROXY`.

```bash
# Via CLI flags (works with --mcp, --http --mcp-http, --self-update, etc.)
rd-mcp --mcp --proxy socks5h://127.0.0.1:1080 --no-proxy localhost,127.0.0.1

# Via environment variables
export MCP_PROXY="http://user:pass@proxy.example.com:8080"
export NO_PROXY="localhost,127.0.0.1,.internal"
rd-mcp --http --mcp-http --host 127.0.0.1 --port 8090
```

- **Override warning:** When both `--proxy` and any proxy environment variable are set, or both `--no-proxy` and `NO_PROXY`/`no_proxy` are set, `rd-mcp` prints a warning to `stderr` (never `stdout`, preserving stdio MCP JSON-RPC framing) listing the overridden variable names.
- **Credential redaction:** Embedded `user:pass@` credentials in proxy URLs are always redacted to `***@` in warnings and error messages.
- **Self-signed proxy TLS:** Set `MCP_PROXY_INSECURE=1` only if you must accept invalid TLS certificates on a corporate MITM proxy.

---

## QA Evidence Recording

Enable per session (`record: true`, `record_interval_ms: 2000`), globally (`--record-all --record-interval-ms 2000`), or on demand via `recording`:

```
<recordings_dir>/s1-2026-12-21T14-30-00-000Z/
├── manifest.json     # session metadata, counts, duration, artifact paths (no secrets)
├── events.jsonl      # timestamped audit log (typed text & clipboard payloads redacted to lengths)
├── frames/
│   ├── 0001.jpg
│   └── 0002.jpg
├── report.html       # self-contained dark-mode QA timeline report
└── session.mp4       # optional H.264 video when --record-video is enabled and ffmpeg is present
```

---

## Self-Update & Custom Forks

`rd-mcp --self-update` downloads the matching platform tarball, verifies its digest against the release's `SHA256SUMS`, and atomically replaces `rd-mcp`, `rd-mcp-devices`, and `headless-client`:

```bash
rd-mcp --self-update --self-update-check             # check only
rd-mcp --self-update                                 # install latest release
rd-mcp --self-update --self-update-version v0.2.0    # pin specific tag
rd-mcp --self-update --update-url https://mirror.example.com
```

When building your own fork, bake your repository or release mirror into the binary at compile time via [`gateway/build.rs`](gateway/build.rs):

```bash
cd gateway
RDMCP_UPDATE_REPO="my-org/rustdesk-ai-remote" cargo build --release
# or custom mirror:
RDMCP_UPDATE_BASE_URL="https://releases.internal.example.com/rd-mcp" cargo build --release
```

---

## Build from Source

```bash
# Gateway (Linux & macOS)
cd gateway
cargo build --release --locked
cargo test --locked

# Headless client (Linux; requires libs/hbb_common submodule + vcpkg codecs)
git submodule update --init libs/hbb_common
VCPKG_ROOT=/path/to/vcpkg cargo build --release --bin headless-client --features headless
```

Detailed gateway documentation: [`gateway/README.md`](gateway/README.md).
Headless client protocol details: [`docs/RUST_HEADLESS_CLIENT.md`](docs/RUST_HEADLESS_CLIENT.md).

---

## Workflows, Releasing & Syncing Upstream

| Workflow | Trigger | What it does |
|---|---|---|
| [`.github/workflows/rd-mcp-release.yml`](.github/workflows/rd-mcp-release.yml) | Push/PR to `main`, tags `v*`, manual dispatch | Runs gateway tests on Linux & macOS; on `v*` tags builds Linux (`amd64`, `arm64`) + macOS (`arm64`, `x86_64`) tarballs, publishes `SHA256SUMS` + GitHub Release, pushes multi-arch GHCR OCI image (`ghcr.io/hongkongkiwi-ai-lab/rustdesk-ai-remote`), and notifies the Homebrew tap |
| [`.github/workflows/sync-upstream.yml`](.github/workflows/sync-upstream.yml) | Manual dispatch or weekly Monday cron | Checks [`spele1100/rustdesk-ai-remote`](https://github.com/spele1100/rustdesk-ai-remote) for new commits and merges into `main` (or opens a `sync/upstream-*` PR on conflicts or when `open_pr_only: true`) |

### Cutting a release

```bash
# 1. Bump version in gateway/Cargo.toml (and Cargo.lock)
# 2. Commit and tag:
git tag v0.2.0
git push origin main v0.2.0
```

Tagging `v0.2.0` automatically:
1. Builds precompiled tarballs for Linux (`x86_64`, `aarch64`) and macOS (`aarch64`, `x86_64`) with `SHA256SUMS`.
2. Publishes the GitHub Release and multi-arch GHCR container (`linux/amd64` + `linux/arm64`).
3. Updates [`hongkongkiwi-ai-lab/homebrew-tap`](https://github.com/hongkongkiwi-ai-lab/homebrew-tap) immediately via `repository_dispatch` (add a fine-grained PAT with `contents: write` on the tap repo as secret `HOMEBREW_TAP_TOKEN` for instant updates; otherwise the tap's daily scheduled workflow picks up the release automatically with zero extra secrets).

---

## Upstream Attribution & License

- Forked from [`spele1100/rustdesk-ai-remote`](https://github.com/spele1100/rustdesk-ai-remote), which builds `headless-client` on top of [`rustdesk/rustdesk`](https://github.com/rustdesk/rustdesk) tag `1.5.5` (upstream README preserved in [`RUSTDESK_README.md`](RUSTDESK_README.md)).
- Not affiliated with or endorsed by RustDesk.
- Licensed under **GNU Affero General Public License v3.0 only (`AGPL-3.0-only`)** — see [`LICENSE`](LICENSE).
