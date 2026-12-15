# rd-mcp

**MCP server for RustDesk remote desktop.** `rd-mcp` lets an AI agent (or a script) open RustDesk
remote-desktop sessions on this machine and drive them: connect, screenshot, mouse and keyboard
input, close. It is an MCP server on stdio (`--mcp`) and optionally a small bearer-token HTTP
control API (`--http`).

It works with a **headless build of RustDesk 1.5.5** (binary `headless-client`, shipped next to
`rd-mcp`): `rd-mcp` starts one client process per session and talks to it over loopback. Linux only.
Nothing is displayed locally; the screenshots go to the agent.

| File | Responsibility |
|---|---|
| `src/main.rs` | flags + `--config` file, `--mcp-config`, `--doctor`, logging, re-attach to running clients, tokio runtime, bind + serve, prints `LISTENING <addr>` |
| `src/cli.rs` | `--mcp-config` snippet and the `--doctor` health check |
| `src/config.rs` | `Config` (CLI flags over an optional TOML file over built-in defaults), target-id and server validation, the client command template and its expansion, the default client lookup |
| `scripts/build-release.sh` | release build + tarball (see "Release packaging") |
| `scripts/install.sh` | the installer shipped in the tarball |
| `tests/cli.rs` | black-box tests: `--mcp-config`, `--doctor`, the default client lookup |

## Install (release tarball)

```bash
tar -xzf rd-mcp-<version>-x86_64-unknown-linux-gnu.tar.gz -C /tmp/rd-mcp-release
/tmp/rd-mcp-release/install.sh                 # -> $HOME/.local/opt/rd-mcp (or $RDMCP_PREFIX)
~/.local/opt/rd-mcp/rd-mcp-devices               # manage the devices (terminal UI)
/tmp/rd-mcp-release/install.sh --bin-dir ~/.local/bin --upgrade
```

`install.sh` is POSIX sh, non-interactive, no prompts and no sudo. It installs `rd-mcp`,
`rd-mcp-devices` and `headless-client` into `$RDMCP_PREFIX` if set, else `$HOME/.local/opt/rd-mcp`,
after checking the files against `SHA256SUMS`. `--bin-dir <dir>` adds a `rd-mcp` symlink there; if the directory is
not writable it prints a notice and continues. An existing installation is not overwritten unless
`--upgrade` is given (exit 1). The client binary must stay next to `rd-mcp`: without
`--client-command`, `rd-mcp` runs `headless-client` from its own directory.

Then check it and register it with your MCP host:

```bash
~/.local/opt/rd-mcp/rd-mcp --doctor                      # health check, exit 0 when all is OK
~/.local/opt/rd-mcp/rd-mcp --mcp-config                  # JSON snippet for the MCP host config
```

```bash
# From source. The headless client is a separate build (see "Attribution"); rd-mcp alone cannot run it.
cd gateway && cargo build --release
scripts/build-release.sh --client /path/to/headless-client [--out dist] [--skip-build]
```

## Quick start

```bash
./rd-mcp --mcp-config                      # paste the output into your MCP host config
./rd-mcp --doctor
./rd-mcp --mcp                             # MCP server on stdio
```

The tool set: `connect`, `list_sessions`, `session_status`, `screenshot`, `input`, `close_session`,
`kill_all` (details under "MCP mode"). Without `--client-command` and without a config file the
client is `headless-client` in the same directory as `rd-mcp`.

## Details for maintainers

The headless client (Rust, in the root of this repository, see `../docs/RUST_HEADLESS_CLIENT.md`)
is built from a modified RustDesk 1.5.5. `rd-mcp` is a session manager with a lease, served either
as MCP tools over stdio (`--mcp`) or as the HTTP control API (`--http`). The optional OpenAI shell
(R4) is not part of it.

The gateway runs **one client process per session** on the same host. Each client exposes its
WebSocket JSON API on its own loopback port; the gateway is the only client of that port and turns
it into authenticated HTTP for an agent or a person — or, in `--mcp` mode, into MCP tools for the
MCP client that launched it.

```
agent ──HTTP+Bearer──▶ rd-mcp ──WS 127.0.0.1:<port>──▶ headless-client #1 ──RustDesk──▶ target A
   (127.0.0.1:8090)         │
                           ├──WS 127.0.0.1:<port>──▶ headless-client #2 ──RustDesk──▶ target B
                           └── ... (one child per session)
```

## Layout

| File | Responsibility |
|---|---|
| `src/main.rs` | flags + `--config` file, logging, re-attach to running clients, tokio runtime, bind + serve, prints `LISTENING <addr>` |
| `src/config.rs` | `Config` (CLI flags over an optional TOML file over built-in defaults), target-id and server validation, the client command template and its expansion |
| `src/devices.rs` | the device store: remote devices by name in one SQLite file, passwords sealed with XChaCha20-Poly1305 under a master key file (see "Device store") |
| `src/lease.rs` | lease arithmetic (sliding idle window, hard cap from creation); pure, unit-tested |
| `src/timeutil.rs` | unix ms and RFC 3339 formatting without a date crate |
| `src/session.rs` | the session record and its JSON view (never contains the password) |
| `src/client.rs` | WebSocket client side towards one child: connect, one request → one reply, timeouts |
| `src/manager.rs` | session map, child spawning, re-attach to clients left running by an earlier gateway, one supervisor task per session (owns process + socket), terminate, lease reaper |
| `src/error.rs` | `ApiError` (status + JSON body) |
| `src/http.rs` | axum router, bearer-token middleware, endpoints, input/screenshot body checks (the input allow-list and the screenshot argument check are shared with the MCP mode) |
| `src/mcp.rs` | `--mcp` mode: MCP server on stdio (`rmcp`), the seven tools as thin wrappers over the manager |
| `src/devices_tui/` | `rd-mcp-devices`: the terminal UI over the device store (`ui.rs`, `form.rs`) and its non-interactive subcommands (`cli.rs`) |
| `src/bin/rd-mcp-devices.rs` | entry point of `rd-mcp-devices` (terminal setup and teardown only) |
| `src/bin/mock_headless_client.rs` | **test double** for the client (WS server speaking the contract); not a product component |
| `tests/integration.rs`, `tests/common/mod.rs` | black-box tests: real gateway binary + mock client over loopback |
| `tests/mcp.rs` | black-box tests of `--mcp`: the real gateway binary over its stdin/stdout + mock client |
| `tests/devices_cli.rs` | black-box tests of the `rd-mcp-devices` subcommands, against a store in a temp directory |

## Build and run

Build anywhere with a Rust toolchain (it is a standalone package, not a member of the fork's
workspace):

```bash
cd gateway
cargo build --release          # target/release/rd-mcp and target/release/rd-mcp-devices
cargo test -j 6                # unit + integration tests, no real target, no real client
```

Run:

```bash
export RDAI_TOKEN="$(openssl rand -hex 32)"        # required in HTTP mode; the gateway refuses to start without it
RUST_LOG=info ./target/release/rd-mcp \
  --listen 127.0.0.1:8090
  # --client-command is optional when headless-client sits next to the rd-mcp binary:
  # --client-command '/opt/rd-mcp/headless-client --id {target_id} [-s {server}] [-k {key}] --ws-port {ws_port} --ws-bind {ws_bind}'
  # (no {password} in the template: the password goes to the client on stdin, see "Password handling")
  --ws-port-range 18080-18179
```

### Config file

The server address and server key are device-level settings, not secrets: they may live on disk.
`--config <path>` reads a TOML file with the defaults for the flags below. Every key is optional.

```toml
# rd-mcp.toml (e.g. /etc/rd-mcp/rd-mcp.toml) — every key is optional. Top-level keys come first, then [server].
idle_lease_s = 600
hard_cap_s = 3600
ws_port_range = "18080-18179"
client_command = "/opt/rd-mcp/headless-client --id {target_id} [-s {server}] [-k {key}] --ws-port {ws_port} --ws-bind {ws_bind}"
bind = "127.0.0.1:8090"
devices_db = "~/.config/rd-mcp/devices.db"      # not expanded: use an absolute path; relative = to the working directory
devices_key = "/etc/rd-mcp/devices.key"

[server]
host = "hbbs.example.com"           # RustDesk rendezvous server: `host` (= `host:21116`) or `host:port`
key = ""                          # server key; "" or omitted = none
```

| File key | Flag it sets | Notes |
|---|---|---|
| `[server] host` | `--default-server` | used when `POST /sessions` has no `server` **and no `device`** (a device brings its own server; empty there = RustDesk's public server) |
| `[server] key` | `--default-key` | used when `POST /sessions` has no `key` |
| `idle_lease_s`, `hard_cap_s` | `--idle-lease-ms`, `--hard-cap-ms` | seconds in the file, milliseconds on the CLI |
| `ws_port_range` | `--ws-port-range` | |
| `client_command` | `--client-command` | omitted: `headless-client` next to the `rd-mcp` binary |
| `bind` | `--listen` | |
| `devices_db` | `--devices-db` | top level. Omitted: `~/.config/rd-mcp/devices.db` (see "Device store") |
| `devices_key` | `--devices-key` | top level. Omitted: `~/.config/rd-mcp/devices.key`. Path is taken as given (no `~` expansion) |

- **Precedence: CLI flag > config file > built-in default.** A flag given on the command line is
  never replaced by the file.
- **If `--config` is given and the file is missing, not valid TOML, has an unknown key (a typo, or
  a key in the wrong table) or an invalid value, the gateway refuses to start** (exit code 2, the
  reason on stderr).
- The bearer token is **not** in the file: it stays environment-only (`RDAI_TOKEN` or `--token`).
- The per-peer **password** is never in the file. It is given per session in `POST /sessions`
  (never on disk) or kept encrypted in the device store (see "Device store"); either way it is
  handed to the client process on its stdin (see "Password handling").
- A `client_command` that mentions `{password}` is refused (exit code 2, the reason on stderr;
  `--doctor` reports it instead and exits 1).

### Flags

| Flag | Default | Meaning |
|---|---|---|
| `--http` | — | Serve the HTTP control API. This is the default; the flag only makes it explicit |
| `--mcp-config` | — | Print the MCP host config snippet (JSON, stdout) and exit 0: `{"mcpServers":{"rd-mcp":{"command":"<absolute path of this rd-mcp>","args":["--mcp"]}}}`, with `--config <path>` added to `args` when given. Nothing else on stdout |
| `--doctor` | — | Health check and exit: version; the client binary in use (path, whether it exists and is executable); the client command does not mention `{password}`. Exit 0 when all OK, 1 otherwise. Starts no session and contacts no server |
| `--mcp` | — | Serve the MCP tools on stdio instead (see "MCP mode"). `--mcp` and `--http` together: the gateway refuses to start (exit code 2) |
| `--config` | none | TOML file with defaults for the flags below (see above). Missing or unparsable → the gateway refuses to start |
| `--listen` | `127.0.0.1:8090` | HTTP bind address (unused in `--mcp` mode). Port `0` picks a free port and the gateway prints `LISTENING <addr>` on stdout |
| `--token` (env `RDAI_TOKEN`) | — | Bearer token. Empty or unset → exit code 2 in HTTP mode; not needed and not checked in `--mcp` mode |
| `--client-command` | none | Command template for one client process. Unset: `headless-client` in the same directory as the running `rd-mcp` |
| `--default-server` | none | Rendezvous server (`host` = `host:21116`, or `host:port`) for a session opened **without a device** and without `server`; without either the request is a 400. Not used for a device whose stored server is empty: that device runs on RustDesk's public server |
| `--default-key` | none | Server key when `POST /sessions` has no `key`. A device-level setting, not a secret |
| `--ws-port-range` | `18080-18179` | Loopback ports for the clients' WebSocket APIs (`START-END`, inclusive) |
| `--idle-lease-ms` | `600000` | Idle lease (10 min). `0` disables |
| `--hard-cap-ms` | `3600000` | Hard cap from session creation (60 min). `0` disables |
| `--poll-connecting-ms` | `500` | `status` poll interval while `connecting` / `awaiting_accept` |
| `--poll-connected-ms` | `2000` | `status` poll interval while `connected` |
| `--devices-db` | `~/.config/rd-mcp/devices.db` | SQLite file of the device store. Created on first use, together with the master key when the store is still empty |
| `--devices-key` | `~/.config/rd-mcp/devices.key` | Master key file of the device store (32 random bytes, mode `0600`). Never commit, never regenerate over an existing store |

### Client command template

When neither `--client-command` nor `client_command` in the config file is given, the template is
`<dir of the rd-mcp executable>/headless-client --id {target_id} [-s {server}] [-k {key}] --ws-port {ws_port} --ws-bind {ws_bind}`.
`rd-mcp --doctor` shows the resolved path. (Tokens are split on whitespace, so a default path that
contains a space does not work: use `--client-command` from a path without spaces.) Earlier builds
looked up a bare `headless-client` through `PATH` instead.

Tokens are split on whitespace. Placeholders: `{target_id}` `{server}` `{key}` `{ws_port}`
`{ws_bind}` `{gateway_pid}`. A token that is exactly a placeholder is replaced by the whole value
even if it contains spaces. `{server}` and `{key}` are the optional values: a `[...]` group is
included only when every optional value inside it is present (`[-k {key}]` is dropped when no key
is given, `[-s {server}]` when the session has no server). **A session has no server when its
device's stored server is empty**: the client then gets no `-s` at all and uses RustDesk's public
rendezvous server, exactly as a stock RustDesk client with no custom server configured (the
gateway does not know or hard-code that server's address or key: it follows the client). For such
a session a custom template must keep `{server}` inside a `[...]` group; with a bare `-s {server}`
the request is refused with a `500` that says to bracket it, rather than passing an empty value.
Earlier builds used the default `-s {server} [-k {key}]`: a custom template copied from them
needs the brackets to work with public-server devices. A template that mentions `{password}`
is a configuration error (see "Password handling"). `{ws_bind}` is always `127.0.0.1` and
`{ws_port}` is taken from `--ws-port-range`; the gateway is the only client of that port.

The child's stdout is discarded. Its **stderr is forwarded to the gateway's log**: every line the
client prints becomes one `debug` line tagged with the session id
(`… DEBUG client stderr session=s1 line=[headless] Forwarding message to peer: …`), so `RUST_LOG=rd_mcp=debug` shows the client's
wire log (each mouse/key event it sends, as `RUST_LOG=info` does for the client on its own). Lines
are logged as they complete; a very verbose client cannot delay input forwarding, and the
forwarding ends with the child process. The gateway logs only what the client writes, never the
child's argv or environment. The client's log names the *source* of the password, never the
password.

### Password handling

The password is the only secret, and a command line is public: any user on the host can read it
with `ps` or `/proc/<pid>/cmdline`. So it never becomes part of the client's argv:

- When a session is created with a password, `rd-mcp` starts the client with `--password-stdin`
  (added to the expanded template unless the template already has it), writes `<password>\n` to
  the child's stdin and closes that pipe. The client reads the line and logs in with it. Without a
  password (consent mode) the flag is not added and the child's stdin is `/dev/null`.
- The password is never in argv, in an environment variable, in the config file, in a log, or in
  any API output. On disk it exists only inside the device store, encrypted (see "Device store").
- `--client-command` / `client_command` must not mention `{password}`: `rd-mcp` refuses to start
  (exit code 2) and names the fix. `--doctor` prints it as a failing check (exit 1).
- `headless-client -P <password>` still works for manual use, but is discouraged for exactly this
  reason. `-P` and `--password-stdin` together are refused by the client.

## Device store (encrypted passwords)

A table of remote devices by **name**, kept by the gateway, so that an agent opens a session with
`{"device": "office-pc"}` and never sees a password: the gateway looks the device up, decrypts the
password and hands it to the client on stdin, as for a password given in a request.

**Files** (both created on first use — the first request that names a device — never before):

| File | Default | Flag / config key | Content |
|---|---|---|---|
| database | `~/.config/rd-mcp/devices.db` | `--devices-db` / `devices_db` | SQLite. One table `devices(id, name UNIQUE, target_id, server, key, password_enc BLOB, created_at, updated_at)` |
| master key | `~/.config/rd-mcp/devices.key` | `--devices-key` / `devices_key` | 32 random bytes, mode `0600` |

Paths are taken as given (`~` is not expanded; a relative path is relative to the working
directory). Both files are in the repository's `.gitignore` under their default names.

**Encryption.** Each password is sealed with XChaCha20-Poly1305 under the master key and a fresh
random 24-byte nonce; the stored blob is `nonce ‖ ciphertext`. The device name is the associated
data, so a sealed password cannot be copied onto another device's row (it simply fails to decrypt).
`target_id`, `server`, `key` (the rendezvous server key) and the timestamps are stored in the
clear: they are not secrets.

**Server.** A device's server is `host:port`. A server given without a port (`host`, `[::1]`) is
stored and passed as `host:21116` / `[::1]:21116` — 21116 is RustDesk's rendezvous port, the port
a stock client uses for a bare host name. **An empty server is allowed and means "use the stock
RustDesk public rendezvous server"**, with its stock public key: the gateway starts the client
without any server argument, exactly as a stock RustDesk client runs when no custom server is
configured, so whatever RustDesk's public servers are at the time is what is used (nothing is
hard-coded in the gateway). A key given for the device, or in the request, is still passed as
`-k`; `--default-key` is not: it belongs with `--default-server`, and a stock client on the
public server uses the stock public key. In the
TUI list such a device shows `public`; in `rd-mcp-devices list` its server column is empty.

**Master key rules.** If the key file is missing and the store is empty (or new), a key is
generated and written with mode `0600`. If the key file is missing while the store has devices,
the gateway refuses with a `500` and does **not** generate a new key (it could not decrypt the
existing passwords; restore the key file from backup). A key file that is readable by group or
others is not refused: it is created `0600`, `--doctor` warns about a wider mode.

**Using it.** `POST /sessions` and the MCP `connect` tool take `device` instead of `target_id` +
`password`:

- `target_id`, `server`, `key` and the password come from the store. The request may still give
  `server` and `key` to override the device's; it must **not** give `target_id` or `password`
  (`400`, rather than silently ignoring one of the two).
- **Which server is used** (`host` in a request means `host:21116`): the request's `server`, else
  the device's stored server, else — only for a session without a device — `--default-server`.
  A device whose stored server is empty therefore uses RustDesk's public server and **not**
  `--default-server`; to send such a device elsewhere, give `server` in the request. An empty
  `server` in a request counts as not given.
- An unknown name is `404` (MCP: a failed tool result); a store that cannot be used is `500`.
- The session view and the MCP views carry `device` (the name or `null`) and never the password.
- A gateway that never names a device never touches the files.
- `--doctor` reports both paths, whether the files exist, the key file's mode and the number of
  devices — nothing encrypted, and it creates nothing.

**Managing devices: `rd-mcp-devices`.** There is no HTTP endpoint and no MCP tool to add, change
or remove devices (an agent that works through the gateway cannot edit the store). `rd-mcp-devices`,
built with `rd-mcp` from the same package, does it on the machine that holds the files. It takes
the same `--devices-db` / `--devices-key` flags as `rd-mcp` and the same defaults
(`~/.config/rd-mcp/devices.db`, `~/.config/rd-mcp/devices.key`). It does **not** read `--config`:
a gateway that gets its store paths from a config file needs them passed to `rd-mcp-devices` as
the two flags.

Without a subcommand it is a **terminal UI**:

| Key | Action |
|---|---|
| `↑` / `↓` (or `k` / `j`), `Home` / `End`, `PgUp` / `PgDn` | move in the list |
| `a` | add a device (form) |
| `e` | edit the device under the cursor (form) |
| `d`, then `y` | delete the device under the cursor and its stored password (any other key cancels) |
| `q` or `Esc` (also `Ctrl+C`) | quit, exit code 0 |

- The list shows name, target ID, server (`public` for a device on RustDesk's public server), key,
  created and updated. The password column is a
  fixed marker (`••••••`): **a stored password is never shown, not even while it is replaced**.
- In the form: `Tab` / `Backtab` (or `↑` / `↓`) move between the fields, typing appends,
  `Backspace` erases the last character, `Ctrl+U` clears the field, `Enter` saves, `Esc` cancels
  without saving. The **password field is hidden while it is typed** (one `*` per character).
- On edit the password field starts empty: **leave it empty to keep the current password**. The
  name cannot change (it is bound into the encrypted password): remove the device and add it again.
- The target ID must be digits only. The **server is optional**: empty means RustDesk's public
  server; otherwise `host[:port]` (no port = 21116). On edit, emptying the server field switches
  the device to the public server.
  A problem is shown inside
  the TUI and nothing is written: an empty name, a duplicate name, a bad target ID or server, an
  empty password on add, or a store error (key file missing while the store has devices,
  unreadable database). The TUI never writes to stdout and never panics on a store error, and the
  terminal is always restored (raw mode off, alternate screen left).
- If the store cannot be opened at startup, `rd-mcp-devices` prints the reason to stderr and
  exits 1 without drawing anything.

For scripts (and tests) the same binary has four subcommands. None of them ever prints a password:

| Command | Does |
|---|---|
| `rd-mcp-devices list` | one device per line on stdout, by name: `name<TAB>target_id<TAB>server` (tab-separated: a name may hold spaces). The server column is **empty** for a device on RustDesk's public server (the line ends with two tabs) |
| `rd-mcp-devices add --name N --target-id ID [--server S] [--key K] --password-stdin` | adds a device; the password is read from stdin (exactly one line). There is no `--password` option: a command line is public. A duplicate name is an error. `--server` is optional: without it the device uses RustDesk's public server; `S` is `host[:port]`, a bare `host` is stored as `host:21116` |
| `rd-mcp-devices remove --name N` | deletes the device; an unknown name is an error |
| `rd-mcp-devices path` | prints the files in use: `db <path>` and `key <path>` |

A failing subcommand prints the reason to stderr, nothing to stdout, and exits 1 (2 for a usage
error). `add` and `remove` apply the store's own rules for the target ID and the server (a server
with a `:` but no port after it, or a non-numeric port, is refused).

The full flow, from adding a device to an agent opening a session by name:

```bash
~/.local/opt/rd-mcp/rd-mcp-devices                      # TUI: press a, fill the form, Enter, then q

# or from a script (read -s does not echo; the password never appears in argv):
read -rs RDPW && printf '%s\n' "$RDPW" | ~/.local/opt/rd-mcp/rd-mcp-devices \
  add --name office-pc --target-id 123456789 --server rd.example.com:21116 --key <server-key> --password-stdin
unset RDPW
~/.local/opt/rd-mcp/rd-mcp-devices list                  # office-pc<TAB>123456789<TAB>rd.example.com:21116
~/.local/opt/rd-mcp/rd-mcp-devices path                  # db and key files in use

# then exactly as for any device of the store: the gateway decrypts the password itself
curl -s -X POST http://127.0.0.1:8090/sessions -H "Authorization: Bearer $RDAI_TOKEN" \
  -H 'Content-Type: application/json' -d '{"device":"office-pc"}'
```

`POST /sessions {"device":"…"}` (and the MCP `connect` tool with `device`) is unchanged. Devices
can also be written through the library (`rd_mcp::devices::Store::open(db, key)` then `insert` /
`update` / `delete` / `list`), which is what the tests do.

**What this does and does not protect.** It prevents a leaked database file or backup (on its own)
from exposing passwords: without `devices.key` the rows hold only ciphertext, and the name is bound
into each ciphertext. It keeps passwords out of requests, logs, session views and the client's
argv: an agent that works with device names never handles one. It does **not** protect against
anyone with root, or with the gateway's own user, on that machine — that user can read both files
and decrypt everything, exactly as the gateway does. Back up the key file **separately** from the
database: the two together are every password in the clear. And the key is deliberately **not
bound to the machine** (no TPM, no host key), so a rebuilt machine that loses `devices.key` loses
every stored password and they have to be entered again; copying only `devices.db` is useless.

## API

All endpoints are JSON and require `Authorization: Bearer <RDAI_TOKEN>`; anything else is `401`.
Bodies are a single JSON object.

| Method | Path | Body | Result |
|---|---|---|---|
| `POST` | `/sessions` | `{target_id, password?, key?, server?}` or `{device, key?, server?}` — `server` is `host` (= `host:21116`) or `host:port`; with `device` it overrides the device's server | `201` session view (state `connecting`). Always creates a new session |
| `GET` | `/sessions` | — | `{"sessions":[view,…]}` |
| `GET` | `/sessions/{id}` | — | session view |
| `DELETE` | `/sessions/{id}` | — | `200` final session view, then the entry is gone |
| `POST` | `/sessions/{id}/screenshot` | `{max_width?, format?}` (`jpeg`\|`png`) or empty | the client's `screenshot` reply as-is |
| `POST` | `/sessions/{id}/input` | one client command, e.g. `{"type":"click","x":10,"y":20}` (`alt`/`ctrl`/`shift`/`command` optional, default `false`) | the client's reply as-is (`{"type":"ok"}`) |
| `POST` | `/kill` | — | `{"killed": n}` |

`target_id` is a RustDesk ID without spaces: 1–32 ASCII letters/digits (no spaces, no other
characters). Input accepts only the client's input command types (`mousemove mousedown mouseup
click rightclick doubleclick drag scroll keydown keyup keypress type hotkey key touchmove nav`) plus
`release_all`; `status`, `screenshot`, `screensize`, `peerinfo` and unknown types are `400`. The
gateway checks the type only and forwards the body unchanged; the client validates the fields
and its error text comes back as the reply.

**Key and mouse fields** (the same for the HTTP endpoint and the MCP `input` tool):

| Commands | `key` accepts |
|---|---|
| `keydown`, `keyup`, `keypress` | a key **name** (`enter`, `tab`, `escape`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `space`, `up`/`down`/`left`/`right` (also `arrowup` …), `f1`–`f12`, `numpad0`–`numpad9`, `capslock`, `numlock`, `printscreen`, `pause`, `control`, `rctrl`, …), a single character (`"a"`, `"5"`), or a numeric key **code** (`"13"`, the original form, kept for compatibility) |
| `key` | a key name or a single character, as above (pressed and released, no modifiers) |
| `hotkey` | `key`: a key name, a single character, or any other name of the client's key table (`apps`, `help`, `lockscreen`, …); `modifiers`: any of `ctrl alt shift meta rctrl ralt rshift rwin` |

A name neither form knows sends nothing: `keydown`, `keyup`, `keypress` and `key` log
`[headless] Unknown key`/`Unknown ControlKey` and answer `ok`.

`click`, `rightclick` and `doubleclick` take `x`, `y` and the optional `alt`, `ctrl`, `shift`,
`command` (booleans, default `false`), so `{"type":"click","x":10,"y":20}` is a complete
command and `{"type":"click","x":10,"y":20,"ctrl":true}` is a Ctrl+click.

**Android navigation** — `{"type":"nav","action":"back"}` with `action` one of `back`, `home`,
`recent`:

| `action` | Sends | Notes |
|---|---|---|
| `back` | right-button up | |
| `home` | wheel down + up | — |
| `recent` | wheel down, 1500 ms, wheel up | the `ok` reply arrives about 1500 ms **before** the final wheel-up event |

`nav` takes no coordinates and is **Android only**. On other platforms the same events would be a
bare right-up, a middle click or a long middle press, so send `nav` to Android devices only.
Unknown `action` values are refused by the client (`Invalid`). The gateway checks the `type` only
and forwards the body unchanged.

### Session view

```json
{
  "id": "s1",
  "target_id": "123456789",
  "server": "hbbs.example.com:21116",
  "key": "…",
  "device": null,
  "pid": 48213,
  "created_at": "2026-12-10T02:00:00.123Z",
  "state": "connected",
  "status": {"type":"status","state":"connected","target_id":"123456789","server":"…","direct":false,
             "peer_platform":"Windows","screen":[1920,1080],"last_frame_age_ms":127,
             "login_error":null,"disconnect_reason":null},
  "status_error": null,
  "disconnect_reason": null,
  "disconnected_at": null,
  "last_action": "click",
  "last_action_at": "2026-12-10T02:01:02.000Z",
  "expired": null,
  "idle_expires_in_s": 598.9,
  "hard_expires_in_s": 3540.2
}
```

`state` is `connecting | awaiting_accept | connected | disconnected`. `status` is the client's
latest `status` reply verbatim (`null` until the first successful poll); `status_error` says why the
last poll failed. `last_action` is the **type** of the last input command the client answered (never
its arguments — typed text could be a password typed on the remote machine). `expired` is `"idle"`
or `"hard"` once the lease ended the session. `device` is the name in the device store the
session was opened from (`null` otherwise); it is the only trace of a device in a view — there is
no `password` field, ever. `server` is the server the client was started with, `host:port`; an
**empty string means the client got no server argument and runs on RustDesk's public server**
(the device it was opened from has an empty server).

### Examples

```bash
H='Authorization: Bearer '$RDAI_TOKEN
curl -s -H "$H" -H 'Content-Type: application/json' localhost:8090/sessions \
     -d '{"target_id":"123456789","server":"hbbs.example.com:21116","password":"…"}'
curl -s -H "$H" localhost:8090/sessions/s1
curl -s -H "$H" -H 'Content-Type: application/json' localhost:8090/sessions/s1/screenshot -d '{"max_width":1280}'
curl -s -H "$H" -H 'Content-Type: application/json' localhost:8090/sessions/s1/input -d '{"type":"click","x":400,"y":300}'
curl -s -H "$H" -H 'Content-Type: application/json' localhost:8090/sessions/s1/input -d '{"type":"click","x":400,"y":300,"shift":true}'
curl -s -H "$H" -H 'Content-Type: application/json' localhost:8090/sessions/s1/input -d '{"type":"keypress","key":"enter"}'
curl -s -H "$H" -X DELETE localhost:8090/sessions/s1
curl -s -H "$H" -X POST localhost:8090/kill
```

### Errors

| Status | When |
|---|---|
| `400` | invalid JSON, bad `target_id` / `server`, non-input command type, missing server (no `server` in the body, no `device`, no `--default-server` and no `[server] host` in the config file) |
| `401` | missing or wrong bearer token (on every endpoint) |
| `404` | unknown session id; unknown `device` name |
| `400` | `device` combined with `target_id` or `password`; neither `target_id` nor `device` |
| `409` | input/screenshot on a session that is not connected (or already expired): `{"error", "state", "status_error", "disconnect_reason", "expired", "client_login_error", "client_disconnect_reason"}` |
| `500` | the client process could not be launched (the message never contains the command line); the device store cannot be used (master key missing while devices exist, wrong key, unreadable or corrupt file) — the message never contains a password or key material |
| `503` | no free port left in `--ws-port-range` |
| `409` | the client did not answer (socket closed, timeout): same body as above, `error` says why |

The client's own error replies (e.g. `{"type":"error","message":"No active session"}`) are returned
as-is with `200`: the gateway does not interpret them.

## MCP mode

`rd-mcp --mcp` runs the same session manager as an **MCP server on stdio** (newline-delimited
JSON-RPC 2.0, protocol revision negotiated with the client; the highest this build serves is the
one the `rmcp` SDK holds as latest, `2025-11-25`, and it answers a client asking for `2026-07-28`
with that one). The process stays in the foreground. **stdout carries protocol frames only** — no
`LISTENING` line — and every log goes to stderr. `--config`, `--client-command`, `--ws-port-range`,
the lease settings and the polling intervals apply exactly as in HTTP mode.

There is no listener and no token: whoever holds the process's stdin is the client. Register the
server in the MCP client: `rd-mcp --mcp-config` prints a ready-made snippet (only the `command`
path and `--mcp`, plus `--config` when given). A fuller entry, for example:

```json
{
  "mcpServers": {
    "rd-mcp": {
      "command": "/home/user/.local/opt/rd-mcp/rd-mcp",
      "args": [
        "--mcp",
        "--config", "/etc/rd-mcp/rd-mcp.toml",
        "--ws-port-range", "18080-18179"
      ]
    }
  }
}
```

The client-command template and the defaults for `server`/`key` are best kept in the `--config`
file (the password never is; it is a per-call argument of `connect`). Without a file:

```json
"args": ["--mcp", "--default-server", "hbbs.example.com:21116",
         "--client-command", "/opt/rd-mcp/headless-client --id {target_id} [-s {server}] [-k {key}] --ws-port {ws_port} --ws-bind {ws_bind}"]
```

### Tools

Tool results carry a text block with the JSON result and the same JSON as `structuredContent`.
A failed call is a tool result with `isError: true` and one text line: the reason, then the
session's state and other facts (`session is not connected; state=connecting`,
`session s9 not found`). The only protocol-level errors are malformed arguments.

| Tool | Arguments | Result |
|---|---|---|
| `connect` | `{target_id, password?, key?, server?, wait_s?}` or `{device, key?, server?, wait_s?}` — `device` and `target_id`/`password` are mutually exclusive; `server` is `host` (= `host:21116`) or `host:port`; a device with an empty stored server gets no server argument (RustDesk's public server) and its `session_status` view shows `"server": ""` | `{"id","state"}` — a new session. Without `wait_s` it returns at once with `state: "connecting"`; with it, the gateway polls the session (status reads, which do not renew the lease) until it is no longer `connecting`/`awaiting_accept` or `wait_s` seconds have passed |
| `list_sessions` | — | `{"sessions":[view,…]}` — every session: id, target_id, state, lease fields, `disconnect_reason`, … (see below) |
| `session_status` | `{id}` | one session view. Does not renew the lease |
| `screenshot` | `{id, max_width?, format?}` (`jpeg`\|`png`) | an **image** content block (base64, `image/jpeg` or `image/png` as the client reports) plus a text block `width=<w> height=<h> age_ms=<ms>` |
| `input` | `{id, command}` — `command` is one client command object, same allow-list as `POST /sessions/{id}/input` | the client's reply, e.g. `{"type":"ok"}`. Sent exactly once: never queued, never replayed |
| `close_session` | `{id}` | the final session view (`state: "disconnected"`, `disconnect_reason: "closed by close_session"`); the entry is gone afterwards |
| `kill_all` | — | `{"killed": n}` |

The **session view** in MCP results is the HTTP one (see "Session view") **without `key`**, and
with a `key` the client echoes in its `status` removed as well: no password or key appears in any
tool result, log line or error text. `last_action` is the command **type** only. (With
`RUST_LOG=rd_mcp=debug` the gateway log also carries the client's own stderr lines, see "Password
handling".)

Example calls (`tools/call` params):

```json
{"name":"connect","arguments":{"target_id":"123456789","password":"…","wait_s":30}}
{"name":"list_sessions"}
{"name":"session_status","arguments":{"id":"s1"}}
{"name":"screenshot","arguments":{"id":"s1","max_width":1280,"format":"jpeg"}}
{"name":"input","arguments":{"id":"s1","command":{"type":"click","x":400,"y":300}}}
{"name":"input","arguments":{"id":"s1","command":{"type":"click","x":400,"y":300,"ctrl":true}}}
{"name":"input","arguments":{"id":"s1","command":{"type":"keydown","key":"control"}}}
{"name":"input","arguments":{"id":"s1","command":{"type":"keypress","key":"f5"}}}
{"name":"input","arguments":{"id":"s1","command":{"type":"type","text":"hello"}}
{"name":"close_session","arguments":{"id":"s1"}}
{"name":"kill_all"}
```

Input schemas (`tools/list`):

```json
{"name":"connect","inputSchema":{"type":"object","required":["target_id"],"properties":{
  "target_id":{"type":"string"},"password":{"type":["string","null"]},"key":{"type":["string","null"]},
  "server":{"type":["string","null"]},"wait_s":{"type":["integer","null"],"minimum":0}}}}
{"name":"list_sessions","inputSchema":{"type":"object","properties":{}}}
{"name":"session_status","inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}}}
{"name":"screenshot","inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string"},
  "max_width":{"type":["integer","null"],"minimum":0},"format":{"type":["string","null"]}}}}
{"name":"input","inputSchema":{"type":"object","required":["id","command"],"properties":{"id":{"type":"string"},"command":{}}}}
{"name":"close_session","inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}}}
{"name":"kill_all","inputSchema":{"type":"object","properties":{}}}
```

### Rules in MCP mode

- **Same session rules as HTTP.** Lease (idle 600 s / hard cap 3600 s by default): a successful
  `input` or `screenshot` renews, `connect` starts it, `session_status` / `list_sessions` and the
  polling inside `connect` do not. Input and screenshot on a session that is not `connected` are
  tool errors carrying the state and the reason; nothing waits for a connection.
- **`screenshot` and "No frame yet".** If the client answers `{"type":"error","message":"No frame
  yet"}` the call is repeated up to 2 times with a 1 s pause, then the error text is returned as a
  tool error. No other client error is retried.
- **Calls run concurrently.** The SDK handles requests as they arrive, not one after another: a
  `close_session` sent while an `input` is still in flight can overtake it. Send tool calls one
  at a time (await each result), which is what MCP clients do by default.
- **Shutdown.** When the MCP client closes the gateway's stdin (or exits), the gateway ends
  **every** session — if connected, `release_all` (best effort), then the client process is
  terminated, at most 3 s for all of them together — and exits with code 0. This includes sessions
  it **re-attached** at startup (clients left running by an earlier gateway): a `--mcp` gateway
  probes `--ws-port-range` at start like an HTTP one, so an adopted client is terminated when that
  MCP client disconnects. Past the 3 s bound the gateway waits up to 5 s more for the
  terminations it already ordered, then exits; a client process that outlives that is left running
  and gets adopted by the next gateway.
- **Killed, not closed.** On `SIGKILL` (or any signal the gateway does not handle) nothing can
  run: the client processes survive and are re-attached by the next gateway start.

### MCP limitations

- **Password channel.** `connect`'s password reaches the client process on its stdin
  (`--password-stdin`), never on its command line; see "Password handling".
- No resources, no prompts, no notifications from the server side, no Streamable HTTP MCP
  transport (the HTTP mode is the plain JSON API above).
- One MCP client per gateway process; sessions are not persisted, so they exist only as long as
  that process.

## State, lease and disconnect rules

- **State** comes from polling the client's `status` over its WebSocket (500 ms while connecting,
  2 s once connected) and from watching the child process. The client's `state` is authoritative;
  the gateway never invents `connected`.
- **Lease**: only a successful `screenshot` or `input` call renews the idle window (the client's
  reply counts, an `error` reply too), and so does creating the session. **`GET /sessions/{id}` and
  `GET /sessions` do not renew**: a session that nobody acts on expires, and the caller opens a new
  one (re-opening the session is better than keeping it alive by polling). Polling does not.
  Defaults: idle 600 s, hard cap 3600 s from creation. When a lease ends, the reaper ends the
  session: if connected, `release_all` (best effort, 1 s timeout) then terminate the process;
  otherwise just terminate. The entry is marked `expired` and stays queryable with
  `state: disconnected` and `disconnect_reason: "lease expired: idle"` /
  `"lease expired: hard cap"` until `DELETE` or `/kill`.
- **Several sessions per target are allowed.** `POST /sessions` never returns an existing session:
  each call starts a new client process. There is no get-or-create and no de-duplication.
- **Disconnect**: when the child exits or the client reports `disconnected`, the gateway records
  `disconnect_reason`, `disconnected_at`, `last_action` and `last_action_at`, stops polling, and
  keeps the entry queryable until it is deleted or its lease expires.
- **Never replay**: an input or screenshot call is sent exactly once. If the socket breaks or the
  reply times out the call fails (HTTP `409` carrying the client's state and the reason), the socket
  is dropped so a late reply is discarded, and nothing is queued or retried. A session that is not
  `connected` gets `409` for input and screenshot; nothing waits for a connection.
- **`DELETE`**: if connected, `release_all` (best effort), then terminate; the entry is removed.
- **`/kill`**: same as `DELETE` for every session at once, without waiting for leases.
- **Re-attach after a gateway restart.** A client is an independent process that keeps running
  when the gateway dies. On startup, before it serves the API, the gateway probes every port of
  `--ws-port-range` (it is not bound to those itself): one `status` request with a short timeout,
  and a port that answers with a `status` frame carrying a `target_id` is **adopted** as a session:
  new gateway session id, its own supervisor task from then on, same lease / `409` / never-replay
  rules as a spawned session, queryable, usable (`input`, `screenshot`) and deletable (`DELETE`,
  `/kill`, expired lease → the process is terminated). Clients that are already `disconnected` are
  adopted too (still queryable and deletable). Closed ports and anything that does not answer like
  a client are skipped silently (logged at debug level only). Differences from a spawned session:
  - **no password is retained** (it was never known to this gateway process): an adopted session is
    **never reconnected**; when it ends, create a new session;
  - **`key` is `null`** in the session view for the same reason;
  - **the hard cap starts at attach time**, because the original creation time is unknown;
  - the process is identified through `/proc` (the listener of the port), and signalled only while
    its pid still has the start time seen at attach, so a reused pid is never killed. When it cannot
    be identified, the session is adopted as a record only (`pid: null`): it is never terminated by
    the gateway. Linux only.
- **Secrets**: the password is the only secret. It is passed to the child process on its stdin
  (`--password-stdin`), never through argv or the environment, and it is never logged, never
  stored in the session record, and never appears in any API output or error message. The server address and server
  key are device-level settings: they may be in the config file and they do appear in the session
  view (`server`, `key`; an empty `server` = RustDesk's public server). A per-session
  `server`/`key` in `POST /sessions` overrides the device's or the default; omitting both uses
  the device's, or the default when there is no device.

## Tests

`cargo test` runs everything on loopback, with no real client binary and no remote target:

- CLI tests (`tests/cli.rs`, a copy of the real `rd-mcp` in a temp directory, the mock copied next
  to it as `headless-client`): `--version`; `--mcp-config` prints exactly one JSON document with
  the absolute path of the running executable (also when started through a relative path) and
  `--config` in `args`; `--doctor` fails without the client binary and passes with it; a configured
  `--client-command` wins; a gateway started without `--client-command` launches the binary next
  to it; `--doctor` with a template naming `{password}` exits non-zero with the reason;
- unit tests: `--mcp-config` JSON shape, the default client path, `--doctor` output; lease arithmetic, command-template expansion, id/server validation, input whitelist,
  screenshot body, token comparison, time formatting, config-file parsing and CLI-over-file
  precedence, MCP: key removal and error text; the device store (round trip, wrong key, a
  ciphertext moved to another name fails, key file created `0600`, missing key with existing
  devices is an error, unique name, fresh nonce per write) and its config keys/flags;
- MCP tests (`tests/mcp.rs`, real `rd-mcp --mcp` binary over stdin/stdout + mock client, no
  token): `initialize` and the exact tool list with schemas; `connect` → `list_sessions` →
  `session_status`; screenshot image content, MIME type, bad format; input passthrough + `last_action`
  (type only) and the allow-list; `connect` without/with `wait_s`; input/screenshot on a
  not-connected and on a disconnected session (state and reason in the error text); "No frame yet"
  retried twice then reported; `close_session` terminates the mock after `release_all`; `kill_all`;
  closing stdin terminates all children and the gateway exits 0; `--mcp --http` refuses to start;
  `--config` applies in MCP mode; no password/key in any result or log; the child's stderr
  lines reach the log with the session id, a 800-line burst delays other work, a long line is cut,
  the password (stdin, also planted in argv and env of the test child) is in no log line;
  input bodies (short and explicit click, named/numeric key) are forwarded unchanged;
- integration tests (real `rd-mcp` binary + `mock_headless_client`): create → states progress
  to `connected`; screenshot passthrough and lease renewal by `screenshot`; input passthrough + `last_action`;
  input/screenshot rejected when not connected; idle lease expiry → `release_all` then terminate;
  calls keep the idle lease alive; hard cap expiry; child crash → `disconnected` with reason and
  no replay; socket dropped mid-call is not replayed; client-reported disconnect; `DELETE` sends
  `release_all` then terminates; `POST /kill`; missing/wrong token → 401 and refusal to start
  without a token; bad requests; password absent from logs and output (key present in the view);
  launch failure without secrets; gateway death ends the mock children; `GET` does not renew the
  idle lease (it expires while `GET` is polled); re-attach: a mock started before the gateway is
  adopted (new id, supervised, `DELETE` terminates it), a `disconnected` one is adopted and kept
  queryable/deletable, an adopted one is ended by its lease, ports with non-client listeners are
  ignored; config file: values applied, CLI flags win, missing/bad file refuses to start;
  per-session `server`/`key` reach the client; password on stdin: the child's argv has
  `--password-stdin` and no `-P`/password, its environment has no password, the mock reports it
  read exactly `<password>\n`; consent mode adds no flag; a template naming `{password}` is
  refused at start (flag and config file, HTTP and MCP mode); device store: a session by device
  name reaches the client with the stored target/server/key and the password on stdin, `device` +
  `password`/`target_id` → 400, unknown device → 404, `server`/`key` override, missing or wrong
  master key → 500 without secrets and without a new key, the files are created on first use only,
  config-file keys, no password in any serialised view, `.gitignore` covers the store files
  (`RD_MCP_REPO_ROOT` names the repository root when the crate is built outside it);
- MCP tests of the device store: `connect` by `device`, the same rules, the `device` field and
  no password in any result;
- CLI tests of `--doctor` on the device store: paths and existence without creating anything,
  device count, key mode warning, missing key reported as a failure;
- unit tests of `rd-mcp-devices` (ratatui's `TestBackend`, a store in a temp directory): the list
  renders name, target ID, server and the password marker and never the password; the password
  field renders `*` and not what was typed; the footer hints on every screen; add / edit / delete
  by keys (validation errors shown in the form, cancel without saving, keep-current-password on
  edit); form validation on its own; the subcommands' logic, including that `add` has no
  `--password` option;
- CLI tests of `rd-mcp-devices` (`tests/devices_cli.rs`, the real binary with `--devices-db` /
  `--devices-key` in a temp directory and the password on stdin): `add` → `list` shows the row and
  no password, and the library reads the password back from the encrypted store; a duplicate name
  fails; `remove` works and fails on an unknown name; `path`; a store that cannot be opened is an
  error, not a panic, and never creates a new key over existing ciphertext;

The mock is driven through environment variables it inherits from the gateway:
`MOCK_STATE_FILE` (a state name, `state+drop` to close the sockets once, or `exit` to exit with
code 3), `MOCK_LOG_FILE` (one line per command type received) and `MOCK_NO_FRAME_FIRST` (that many
`screenshot` requests answered with `No frame yet`). `--parent-pid {gateway_pid}`
makes it exit when the gateway goes away. The mock's `status` reply carries the `-s` and `-k` it
was started with (the real client echoes only `server`), so tests can check what reached the client.
With `--password-stdin` the mock reads stdin to EOF before binding, keeps nothing of it and
reports `stdin_bytes`, plus `stdin_ok` when `MOCK_EXPECTED_STDIN_FILE` names a file holding the
dummy bytes a test expects.

## Release packaging

`scripts/build-release.sh --client <path-to-headless-client> [--out <dir>] [--skip-build]` (or
`HEADLESS_CLIENT=<path>`) runs `cargo build --release --locked` and packs
`dist/rd-mcp-<version>-x86_64-unknown-linux-gnu.tar.gz` with, flat in the archive root: `rd-mcp`,
`rd-mcp-devices`, `headless-client` (copied from the given path — this script does **not** build
the client), `install.sh`, `README.md`, `LICENSE`, `SHA256SUMS`. It prints the output path and the sha256 of the
tarball. The tarball carries the AGPL licence text; anyone who distributes it offers the
corresponding source (see "License").

## License

`rd-mcp` is free software, licensed under the **GNU Affero General Public License, version 3 only**
(`AGPL-3.0-only`). The full text is in [`LICENSE`](LICENSE) at the repository root (and in every
release tarball). You may use, study, share and modify it under the terms of that licence; if you
run a modified version to offer a service over a network, section 13 requires you to offer its
source to the users of that service.

The release tarball bundles `headless-client`, which has the same licence (see "Attribution").

## Attribution

- `rd-mcp` bundles and works with a **headless build of [RustDesk](https://github.com/rustdesk/rustdesk)
  1.5.5**, Copyright RustDesk contributors, licensed under the GNU Affero General Public License
  version 3 (`AGPL-3.0`).
- That client is a **modified version** of RustDesk 1.5.5, not the original. Its modified source is
  published in the same repository and branch as `rd-mcp` (the repository root).
- RustDesk is a project of its contributors: **Not affiliated with or endorsed by RustDesk.**
  "RustDesk" is used here only to name the software this tool works with. No RustDesk logos are used.

## Known limitations

- **Password via stdin needs a client that has `--password-stdin`.** `rd-mcp` passes the password
  on the child's stdin, so the `headless-client` it starts must understand `--password-stdin`
  (built from this repository as of 2026-12-11 or later). An older client binary fails to start
  the session (unknown argument) instead of logging in. The key stays in argv (not a secret).
- **The device store is managed on the gateway's machine only** (`rd-mcp-devices`, a terminal UI
  and four subcommands): there is no HTTP endpoint and no MCP tool to add or remove devices, so
  an agent cannot edit the store; see "Device store".
- **No auto-reconnect.** When the client disconnects (target sleeps, network drops) the session
  ends and stays `disconnected`; the caller must create a new session. Reconnect with a fresh
  state is the first follow-up, together with never replaying an in-flight action across it.
- **MCP is stdio-only** (`--mcp`): one MCP client per process, tool calls run
  concurrently, and there is no Streamable HTTP MCP transport. No OpenAI-compatible shell (R4).
- **Single host.** All client processes run next to the gateway; no TLS, no web UI, no persistence
  of sessions to disk (a session's history and its password are lost when the gateway restarts;
  a still-running client is re-attached at the next start, see above, a `disconnected` leftover
  has to be `DELETE`d or is ended by its lease).
- **Linux only for re-attach.** Finding and signalling a client process the gateway did not spawn
  uses `/proc` (`/proc/net/tcp`, `/proc/<pid>/stat`, `/proc/<pid>/fd`) and `kill(2)`.
- **Client quirks passed through**: while the remote user is being asked to accept, the current
  client reports `connecting` with `login_error:"Wrong Password"` instead of `awaiting_accept`;
  the gateway shows the client's state and `login_error` as they are.
- Ports in `--ws-port-range` are checked for availability but not reserved; a crash loop of
  clients can exhaust the range (then `POST /sessions` answers `503`).
- Startup time of the re-attach probe: closed loopback ports are refused at once; every open port
  in the range that is not a client costs up to 0.5 s (connect/handshake timeout) + 0.5 s (reply
  timeout). With the default 100-port range this only matters when something else listens in it.
