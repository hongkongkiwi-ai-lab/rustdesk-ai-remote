# RustDesk AI Remote

**Let an AI agent drive any machine that runs RustDesk.** Nothing to install on the target: a
headless build of the RustDesk client connects with the real RustDesk protocol (password or
consent login, direct or relay, self-hosted or public server), and a small gateway turns the
session into screenshots and input for the agent.

Two pieces, both Rust:

```
AI agent / script
   │  MCP (stdio)  or  HTTP + bearer token (127.0.0.1)
   ▼
rd-mcp  ── session manager: one child process per session, lease, device store
   │  WebSocket JSON on 127.0.0.1:<port>
   ▼
headless-client  ── a modified RustDesk 1.5.5 client: no window, frames go to the agent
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

### 1. Install the release

```bash
tar -xzf rd-mcp-<version>-x86_64-unknown-linux-gnu.tar.gz -C /tmp/rd-mcp-release
/tmp/rd-mcp-release/install.sh                    # -> $HOME/.local/opt/rd-mcp (or $RDMCP_PREFIX)
~/.local/opt/rd-mcp/rd-mcp --doctor                # health check
```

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

Tools: `connect`, `list_sessions`, `session_status`, `screenshot`, `input`, `close_session`, `kill_all`.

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

Worked on live, daily: a Samsung tablet (Android) driven over a self-hosted RustDesk server,
including the game-style flows that need taps, swipes and navigation keys. A Windows target was
verified in consent mode. Rough edges are listed under "Known limitations" in
[`gateway/README.md`](gateway/README.md#known-limitations).

Not affiliated with or endorsed by RustDesk.

## History

The first version (April 2026) was a proof of concept with its own agent on the target and a
Node.js controller. It is archived in
[`spele1100/rustdesk-ai-remote-legacy`](https://github.com/spele1100/rustdesk-ai-remote-legacy).
The design notes for the current architecture are in [`docs/PROJECT_V2.md`](docs/PROJECT_V2.md).

## License

GNU Affero General Public License, version 3 only (`AGPL-3.0-only`), for `rd-mcp` and for
`headless-client` (a modified RustDesk). The full text is in [`LICENSE`](LICENSE).
