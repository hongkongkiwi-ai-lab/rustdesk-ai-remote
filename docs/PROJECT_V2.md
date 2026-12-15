# RustDesk AI Remote Control — v2 Architecture (2026-12-09)

> v1 = Tailscale 直連 + 寫死 GLM-4.6V controller（2026-04，Phase 1 PoC 完成）。
> v2 = 去 Tailscale、MCP 化、VLM 可插拔。本文件取代 PROJECT.md 嘅 architecture 部分（歷史保留）。

## v2 Goals
1. **Transport 去 Tailscale** — 行 RustDesk protocol 本身：公共 server / 自建 hbbs+hbbr / LAN，任何 RustDesk 可達嘅機都控到
2. **MCP server** — 任何 MCP host（Claude/Codex/…）即插即用，工具 = 原有 9 個 action
3. **OpenAI-compatible API** — user 任意 VLM（GPT/GLM/Gemini/local）point 過嚟就變 computer-use agent

## Architecture

```
[Target PC: RustDesk agent / 正常 RustDesk 裝機]
   ↕ RustDesk protocol（E2E 加密，ID+密碼登入）
[Server] 公共 RustDesk | 自建 hbbs+hbbr (Docker, 一鍵) | LAN direct
   ↕
[Headless client]（現有 Python 資產：VP9 decode、NaCl、input injection）
   ↕ 本地 frame/command bridge
[Compute Gateway]（與 client 同機）
   ├─ ① MCP server（stdio/HTTP）：screenshot / click / type / key / scroll / drag / wait / move / screenshot_stream
   └─ ② OpenAI-compatible /v1/chat/completions：
        request messages → 自動附最新 frame（image content block）
        → VLM 回 tool_calls → gateway 執行 → 回 tool result → loop 直到 VLM 完成
```

## Design Decisions
- **Transport 零新工程**：headless client 2026-04 已驗證 self-host server（<your-hbbs-host> hbbs 1.1.15，含 `-k ""` / key 模式）+ 公共 server 連線。去 Tailscale 純粹係 server address 設定 + 自建 server 一鍵部署腳本（hbbs+hbbr docker compose，key 固定）
- **MCP 工具面** = v1 WebSocket API 1:1 映射，唔加料
- **OpenAI 殼嘅本質**：gateway 唔做 reasoning，只做「frame 注入 + tool call 執行 + loop 控制」；model 換咩都係呢個殼。`max_iterations` 同 `stop_condition` 由 request 參數控制
- **Frame 策略**：預設每 tool call 後回新 frame（agent 判斷結果）；可選 wait-for-change（frame diff 門檻）代替盲等
- **Auth/安全（v2 必需，公共 server 模式下 agent 暴露面大咗）**：
  - MCP + API 全部要 bearer token
  - `POST /kill`（即斷 session）+ destructive action 確認 flag（`--confirm-destructive`）
  - Rate limit + session 白名單（允許邊個 ID 連入嚟）
  - 錄影/截圖留存可關（privacy mode）

## What stays / what goes
| v1 組件 | v2 |
|---|---|
| Headless client（VP9/NaCl/input） | ✅ 保留，核心資產 |
| Tailscale 直連 | ❌ 拆走（LAN 先用到） |
| Node.js controller（寫死 GLM-4.6V loop） | 🔄 換成薄 gateway（MCP + OpenAI 殼） |
| Frame differencing / OCR-first / task scripting（v1 Phase 2 plan） | ❌ 全部刪 — 現代 agentic VLM 自帶 grounding + planning + context |
| Rust protocol fork | ❌ 維持放棄決定（4-14：資源唔值） |

## Roadmap
1. **R1（transport）**：hbbs+hbbr docker compose 部署腳本 + headless client server 設定參數化（`--server/--id/--key`）— 半日
2. **R2（gateway core）**：frame/command bridge 由 client 抽出，變 standalone process — 一日
3. **R3（MCP）**：MCP server 包裝 9 tools + auth token — 一日
4. **R4（OpenAI 殼）**：/v1/chat/completions + frame 注入 + tool-call loop — 一日
5. **R5（驗證）**：真實 task benchmark（開 app/搵嘢/填表 10 條 case），量成功率同步數 — 半日

## 舊資產索引
- `headless-client/`（Python client + WS API :8080）、`agent/`（Rust ai-remote-agent）、`controller/`（舊 Node loop，v2 棄）、`PROTOCOL_SPEC.md`、`SOURCE_ANALYSIS.md`
- Skill：`skills/rustdesk-remote/`（日常 screenshot/控制入口）

## 2026-12-09 16:44 Samuel 补充
- Samuel **已有自建 RustDesk server** → R1 唔駛寫 compose 部署腳本，只剩 client 對準佢部 server（server 位址 / key / 邊啲 target registered 未問）
- 建議改序：R2 gateway core（連 auth token 一起做）→ R3 MCP → R4 OpenAI 殼 → R5 benchmark；R1 併入 R2 做 config
- 未確認：client.py 係否已支援 server `-k` key（config.py 未睇）
- 16:47 Samuel：R4 要重諗 — VLM loop 放 client side（gateway 自己 drive）定 agent side（MCP host 做 reasoning）。Chi 建議：agent side 做主（gateway 保持 dumb），R4 OpenAI 殼降級做 optional standalone auto-pilot。**未定，等 Samuel**
- 16:52 Samuel：usage pattern = 佢會喺同一個 conversation 入面連續 prompt 去控制同一部 target → **connection 必須 session-based persistent**（唔係每個 call 連一次斷一次）。State 放 gateway（session per target），MCP tools 係 stateless call 操作 session；需要 session tools（list/connect/close）+ idle timeout + auto-reconnect
- 19:14 Samuel：server 有 set key 但佢平時唔用 → **client 要 optional 處理 server key**。Chi 查證（讀 code）：**而家完全冇處理** — config.py 冇 key 欄位、client.py 冇 `--key`、`request_connection()` 嘅 PunchHoleRequest 冇 set `licence_key`；server 回 failure code 3 (LICENSE_MISMATCH) 只係譯個名就 raise。官方 fork `src/client.rs:464, 917` 有 set `licence_key`。待做：`--key` / env `RUSTDESK_SERVER_KEY`（預設空 = 現時行為）、punch hole + relay request 帶 licence_key、確認官方 client 有 key 時自己 ID 點 derive（未驗證）。⚠️ `headless-client/run.sh` 有明文 target password — key 唔可以跟呢個做法，要放 env / secret file
- 18:13 Samuel：**R4 OpenAI auto-pilot 降級做 optional — CONFIRMED** ✅
- 16:55 Samuel：要諗清楚**幾時 disconnect**。Chi 提案：lease/TTL 模式（每次 tool call 續期；預設 10 分鐘 idle 斷，上限 60 分鐘）+ agent 任務完成時 explicit close + `/kill`。理據：permanent password 下 reconnect 只係 ~1 秒，長 hold 買唔到幾多嘢，但持有 session = 持續 stream 緊 target 畫面。未決：預設 TTL、target 係 password 定 consent mode
- 16:59 Samuel：idle lease 跟 Chi 提案（**10 分鐘 idle / 60 分鐘硬上限，confirmed**）；target 可以係 permanent password **或者** consent mode（兩種都要撐）；要諗 **target 斷線** 點處理

> ⏰ 2026-12-09 Chi 起。R1–R5 未開工；Samuel 未批 PoC。

## 2026-12-09 19:40 — Repo security
- `spele1100/rustdesk-ai-remote` was a public fork of rustdesk/rustdesk holding credentials since the first commit (`headless-client/run.sh`, `test_direct.py`, `ai_control/config.ini`). GitHub refuses private on a public fork (422).
- Samuel detached the fork; Chi set it **private** (19:40 HKT, verified via API + anonymous git denied).
- ⏳ Still open: the credentials remain in history → rotate target password (and identify the 12-char `password` in `ai_control/config.ini`); history purge not done.
- Token note: `GITHUB_TOKEN` lives in `~/.bashrc` L108; `bash -lc` does not export it — `eval "$(sed -n '108p' ~/.bashrc)"` instead.
- 18:48 Samuel：想保持 fork from 上游，所以可能要整過。約束：GitHub 上游係 public → fork 一定係 public，唔可以 private。Chi 建議：standalone private repo + `upstream` remote（git 層面照樣 sync），除非佢想 contribution 返上游先需要真 fork。**未決**

> 2026-12-09 21:20 — The Python `headless-client/` was removed. The client layer is the **Rust headless client** built from the RustDesk fork (`cargo build --release --bin headless-client --features headless`); flags: `--id`, `-P/--password`, `-k/--key`, `-s/--server`, `--ws-port`. Its source is not in this repo yet.

> 2026-12-09 21:27 — v1 pieces `ai_control/` (Python loop + manage.sh) and `controller/` (Node.js loop) removed; obsolete branch `r1-server-key` (Python-only) deleted.
