# Rust headless client

The client layer of this project is a **Rust** headless client built from a fork of
[RustDesk](https://github.com/rustdesk/rustdesk). It connects with the real RustDesk protocol
stack (TCP hole punching, relay, server key, password or consent login), decodes VP9 and exposes
a WebSocket API for screenshots and input.

## Where the source lives

- The client lives in this repository on **`main`** (live-verified 2026-12-10) — upstream tag `1.5.5` plus our commits:
  - the three April commits cherry-picked (`a103dee87`, `e86ac7d52`, `522979abb`)
  - `e1ed27a60` `--ws-bind`, `20d8c0ba5` screenshots over WS, `d3710e85e` `status`, `b8f2dc62c` `release_all`, `c2dd5c10c` middle-button note
  - `d3c3686ab` adapt to upstream API changes, `2a015881f` fix the per-frame temp file name
  - Tag `upstream-1.5-5` marks the base.
- Branch `rustdesk-fork` (April, base `a8dc6fc63`) — the old fork, kept as fallback together with the April binary:
- Historical note — the original three commits on the April base:
  - `0805f84db` Headless client with VP9 capture + WebSocket API + keyboard mode fix (2026-04-14)
  - `17835b65d` checkpoint: mouse/click/drag/touch all working, compiles clean (2026-04-15)
  - `b6c9fd04b` feat: 120s timeout when waiting for remote user to accept connection (2026-04-18)
- Upstream base of our commits: `a8dc6fc63` (rustdesk/rustdesk, 2026-04-13). Submodule
  `libs/hbb_common` is unchanged from upstream (`618922b2a`).
- Our files: `src/bin/headless.rs`, `src/headless.rs`, `src/ws_bridge.rs`, plus edits to
  `Cargo.toml`, `src/Cargo.toml`, `src/lib.rs`, `src/main.rs`, root `main.rs`.
- The client, the `rd-mcp` gateway and the docs are all on `main` in this repository. The former
  branch `rustdesk-fork-1-5-5` on the legacy repository is history.
  To follow upstream: fetch the next tag and cherry-pick our commits onto it, as done for 1.5.5.

## Build

```bash
git clone https://github.com/spele1100/rustdesk-ai-remote.git
cd rustdesk-ai-remote
git submodule update --init libs/hbb_common
VCPKG_ROOT=/root/vcpkg cargo build --release --bin headless-client --features headless -j 6
# binary: target/release/headless-client  (~19 MB)

# `VCPKG_ROOT` is required (the magnum-opus build script looks for it; on the build host it is
# /root/vcpkg but it is not set in any shell profile). On the build host cargo lives in
# ~/.cargo/bin, which is not on the non-interactive ssh PATH. Verified build: 8m39s with rustc 1.100.0.
```

## Run

```
headless-client --id <RustDesk ID> -s <server host:21116> [-P <password>] [-k <server key>] [--ws-port 8080]
```

| Flag | Meaning |
|---|---|
| `--id` | Remote peer ID, without spaces |
| `-s, --server` | RustDesk rendezvous server (`host:port`) |
| `-P, --password` | Remote password. Omit for consent mode: the target shows an accept prompt (120 s timeout) |
| `-k, --key` | Server key (`hbbs -k` / `hbbr -k`). Empty = no key |
| `--ws-port` | WebSocket API port, default 8080 |
| `--ws-bind` | WebSocket bind address, default `127.0.0.1`; `0.0.0.0` exposes the API with no auth |

Without a password the first login attempt logs `Login error: Wrong Password`, then the accept
prompt is shown on the target.

## WebSocket API

Requests are JSON text frames tagged by `type`: `mousemove`, `mousedown`, `mouseup`, `click`,
`rightclick`, `doubleclick`, `drag`, `scroll`, `keydown`, `keyup`, `keypress`, `type`, `hotkey`, `key`,
`touchmove`, `screenshot`, `screensize`, `peerinfo`, `status`, `release_all`.

- `{"type":"screenshot","max_width":1280,"format":"jpeg"}` →
  `{"type":"screenshot","format":"jpeg","width":1280,"height":720,"age_ms":127,"data":"<base64>"}`
  (`max_width` 0/absent = original size; `format` `jpeg` default or `png`)
- `{"type":"status"}` → `{state, target_id, server, direct, peer_platform, screen, last_frame_age_ms, login_error, disconnect_reason?}`
  with `state` one of `connecting`, `awaiting_accept`, `connected`, `disconnected`
- `{"type":"release_all"}` → key-up for all modifiers and mouse-up for all buttons, then `ok`
- other commands reply `{"type":"ok"}`, or `{"type":"error","message":"No active session"}` / `{"type":"error","message":"Invalid: …"}`

The process keeps running after a failed connection or an ended session so `status` stays readable;
the parent (gateway) terminates it.

Known issue: while waiting for the remote user to accept, `status` reports `connecting` with
`login_error:"Wrong Password"` instead of `awaiting_accept` (being fixed). Input commands and
`release_all` have not yet been exercised against a live target.

## Verified

2026-12-10 01:18 HKT, binary from `2a015881f` (rustc 1.100.0), run from the build host against a
Windows target in consent mode through a self-hosted server: connected in 6 s (relay; the target is
behind Cloudflare WARP so direct is not possible), 1920x1080 VP9 frames, and screenshots over the
WebSocket: 1280x720 JPEG 110 KB in 0.27 s, 1920x1080 JPEG 191 KB, 960x540 PNG 566 KB.
The April binary (2026-04-19) connected to the same target in about 28 s on 2026-12-09.

There is no direct-IP option (connecting to `ip:21118` without a rendezvous server).

Credentials never go into git: use environment variables or a git-ignored `.env`.
