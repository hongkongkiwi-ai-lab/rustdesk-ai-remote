//! MCP stdio mode (`rd-mcp --mcp`): the session manager's operations as MCP tools.
//!
//! Thin wrappers over `Manager`, called in-process: no loopback HTTP is involved. Everything the
//! tools return is built from the session views, without the server key, so no password or key
//! reaches the MCP client, the logs or an error text.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{CallToolResult, ContentBlock, ImageContent};
use rmcp::schemars::{self, JsonSchema};
use rmcp::service::serve_server;
use rmcp::transport::stdio;
use rmcp::{tool, tool_handler, tool_router};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::http::{INPUT_TIMEOUT, SCREENSHOT_TIMEOUT, input_command, screenshot_command};
use crate::manager::{CreateBody, Manager};

/// The client's reply when it has not decoded a frame yet.
const NO_FRAME: &str = "No frame yet";
/// Retries after the first failed attempt, with a pause before each.
const NO_FRAME_RETRIES: u32 = 2;
const NO_FRAME_PAUSE: Duration = Duration::from_secs(1);
/// How often `connect` with `wait_s` looks at the session.
const WAIT_POLL: Duration = Duration::from_millis(100);
/// Upper bound on ending all sessions when the MCP client goes away.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

pub struct Gateway {
    manager: Arc<Manager>,
    tool_router: ToolRouter<Self>,
}

/// `connect` arguments. No `Debug` on purpose: it carries secrets.
#[derive(Deserialize, JsonSchema)]
struct ConnectArgs {
    /// Name of a device in the gateway's device store (its target, server, key and encrypted
    /// password are used). Mutually exclusive with `target_id` and `password`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<String>,
    /// RustDesk ID of the target, without spaces (omit when `device` is given)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_id: Option<String>,
    /// Remote password. Omit for consent mode
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    /// Server key; omit to use the gateway's default
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    /// Rendezvous server `host` (= `host:21116`) or `host:port`; omit to use the device's server (empty there = RustDesk's public server) or the gateway's default
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    /// Wait up to this many seconds for the session to be `connected` (default: return at once)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait_s: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
struct SessionArgs {
    /// Session id returned by `connect`
    id: String,
}

#[derive(Deserialize, JsonSchema)]
struct ScreenshotArgs {
    /// Session id returned by `connect`
    id: String,
    /// Downscale to this width; omit for the original size
    max_width: Option<u64>,
    /// `jpeg` (default) or `png`
    format: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct InputArgs {
    /// Session id returned by `connect`
    id: String,
    /// One client command object, e.g. {"type":"click","x":10,"y":20}
    command: Value,
}

impl Gateway {
    pub fn new(manager: Arc<Manager>) -> Self {
        Gateway { manager, tool_router: Self::tool_router() }
    }

    /// Serve MCP on stdin/stdout until the client disconnects, then end every session.
    pub async fn run(self) -> Result<(), String> {
        let manager = self.manager.clone();
        let service = serve_server(self, stdio()).await.map_err(|e| format!("MCP server: {e}"))?;
        let reason = service.waiting().await.map_err(|e| format!("MCP server task: {e}"))?;
        tracing::info!(?reason, "MCP client went away: ending all sessions");
        // Best effort: the supervisors were told to terminate; past the bound the process exits anyway.
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, manager.close_all("MCP client disconnected")).await.is_err() {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        Ok(())
    }
}

#[tool_router]
impl Gateway {
    /// Start a session to a remote target.
    #[tool(description = "Start a session to a remote target")]
    async fn connect(&self, Parameters(a): Parameters<ConnectArgs>) -> CallToolResult {
        outcome(self.do_connect(a).await.map(ok))
    }

    /// List every session.
    #[tool(description = "List every session with its state, lease and disconnect reason")]
    async fn list_sessions(&self) -> CallToolResult {
        let mut v = self.manager.list(Instant::now()).await;
        public(&mut v);
        ok(v)
    }

    /// One session's view.
    #[tool(description = "One session's view: state, screen, last action and reasons")]
    async fn session_status(&self, Parameters(a): Parameters<SessionArgs>) -> CallToolResult {
        outcome(self.do_status(&a.id).await.map(ok))
    }

    /// Capture the current screen of a session.
    #[tool(description = "Capture the current screen of a session as an image. The session must be connected")]
    async fn screenshot(&self, Parameters(a): Parameters<ScreenshotArgs>) -> CallToolResult {
        outcome(self.do_screenshot(a).await)
    }

    /// Send one input command to a session.
    #[tool(description = "Send one input command to a session and return the client's reply. The session must be connected")]
    async fn input(&self, Parameters(a): Parameters<InputArgs>) -> CallToolResult {
        outcome(self.do_input(a).await.map(ok))
    }

    /// Close one session.
    #[tool(description = "Close one session: release all keys and buttons, then end it")]
    async fn close_session(&self, Parameters(a): Parameters<SessionArgs>) -> CallToolResult {
        outcome(self.do_close(&a.id).await.map(ok))
    }

    /// Close every session.
    #[tool(description = "Close every session at once")]
    async fn kill_all(&self) -> CallToolResult {
        let killed = self.manager.close_all("closed by kill_all").await;
        tracing::info!(killed, "kill_all: all sessions closed");
        ok(json!({ "killed": killed }))
    }
}

impl Gateway {
    /// `connect`: create the session, then (with `wait_s`) poll its status until it is no longer
    /// `connecting` / `awaiting_accept` or the wait runs out. Polling does not renew the lease.
    async fn do_connect(&self, a: ConnectArgs) -> Result<Value, ApiError> {
        let body = CreateBody { target_id: a.target_id, password: a.password, key: a.key, server: a.server, device: a.device };
        let mut view = self.manager.create(body, Instant::now()).await?;
        let id = view["id"].as_str().unwrap_or_default().to_string();
        if let Some(s) = a.wait_s {
            let deadline = Instant::now() + Duration::from_secs(s);
            while matches!(view["state"].as_str(), Some("connecting" | "awaiting_accept")) {
                if Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(WAIT_POLL).await;
                view = self.manager.status(&id, Instant::now()).await?;
            }
        }
        Ok(json!({ "id": id, "state": view["state"] }))
}

async fn do_status(&self, id: &str) -> Result<Value, ApiError> {
    let mut view = self.manager.status(id, Instant::now()).await?;
    public(&mut view);
    Ok(view)
}

async fn do_close(&self, id: &str) -> Result<Value, ApiError> {
    let mut view = self.manager.close(id, Instant::now(), "closed by close_session").await?;
    public(&mut view);
    Ok(view)
}

/// `screenshot`: one command, repeated only while the client answers "No frame yet".
async fn do_screenshot(&self, a: ScreenshotArgs) -> Result<CallToolResult, ApiError> {
    let mut body = json!({});
    if let Some(w) = a.max_width {
        body["max_width"] = json!(w);
    }
    if let Some(f) = a.format {
        body["format"] = json!(f);
    }
    let cmd = screenshot_command(&body)?;
    let mut reply = None;
    for attempt in 0..=NO_FRAME_RETRIES {
        let r = self.manager.forward(&a.id, cmd.clone(), SCREENSHOT_TIMEOUT, None, Instant::now()).await?;
        if r.get("type").and_then(Value::as_str) != Some("error") {
            reply = Some(r);
            break;
        }
        let message = r["message"].as_str().unwrap_or("client error").to_string();
        if !message.contains(NO_FRAME) || attempt == NO_FRAME_RETRIES {
            return Err(ApiError::upstream(format!("screenshot failed: {message}")));
        }
        tokio::time::sleep(NO_FRAME_PAUSE).await;
    }
    let r = reply.ok_or_else(|| ApiError::internal("screenshot failed: no reply"))?;
    let data = r["data"]
        .as_str()
        .filter(|d| !d.is_empty())
        .ok_or_else(|| ApiError::internal("screenshot failed: the client sent no image data"))?;
    let mime = match r["format"].as_str() {
        Some("png") => "image/png",
        Some("jpeg") | None => "image/jpeg",
        Some(other) => return Err(ApiError::upstream(format!("screenshot failed: unsupported format {other}"))),
    };
    let text = format!("width={} height={} age_ms={}", r["width"], r["height"], r["age_ms"]);
    Ok(CallToolResult::success(vec![
        ContentBlock::Image(ImageContent::new(data, mime)),
        ContentBlock::text(text),
    ]))
}

async fn do_input(&self, a: InputArgs) -> Result<Value, ApiError> {
    let (cmd, kind) = input_command(&a.command)?;
    let value = self.manager.forward(&a.id, cmd, INPUT_TIMEOUT, Some(&kind), Instant::now()).await?;
    // Never log the command itself: typed text may be a password typed on the remote machine.
    tracing::debug!(session = %a.id, action = %kind, "input forwarded");
    Ok(value)
}
}

/// A JSON value as a tool result: a text block plus `structuredContent`.
fn ok(v: Value) -> CallToolResult {
    let mut result = CallToolResult::success(vec![ContentBlock::text(v.to_string())]);
    result.structured_content = Some(v);
    result
}

/// A tool body's outcome as a tool result. Every failure is a tool result with `isError: true`
/// (the MCP way to report a failed call), never a protocol-level error.
fn outcome(r: Result<CallToolResult, ApiError>) -> CallToolResult {
    match r {
        Ok(v) => v,
        Err(e) => {
            let mut failed = CallToolResult::success(vec![ContentBlock::text(error_text(e))]);
            failed.is_error = Some(true);
            failed
        }
    }
}

/// An `ApiError` as one line of text: the reason and, when there is one, the session's state.
/// The body never contains secrets, so neither does the text.
fn error_text(e: ApiError) -> String {
    let mut text = e.body.get("error").and_then(Value::as_str).unwrap_or("request failed").to_string();
    if let Some(o) = e.body.as_object() {
        for (k, v) in o {
            if k == "error" || v.is_null() {
                continue;
            }
            // Strings are printed as they are (`state=connecting`), everything else as JSON.
            match v.as_str() {
                Some(s) => text.push_str(&format!("; {k}={s}")),
                None => text.push_str(&format!("; {k}={v}")),
            }
        }
    }
    text
}

/// A session view (or a list of them) without any server key: the gateway's `key` field and a
/// `key` the client echoes in its `status` are both dropped.
fn public(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.remove("key");
            for v in o.values_mut() {
                public(v);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(public),
        _ => {}
    }
}

#[tool_handler(router = self.tool_router, name = "rd-mcp", instructions = "Each `connect` call starts one remote-desktop session. Poll it with `session_status` until `state` is `connected`, then use `screenshot` and `input`. Close it with `close_session`.")]
impl ServerHandler for Gateway {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_removed() {
        let mut v = json!({"id":"s1","key":"k","state":"connected","status":{"key":"k","screen":[1,2]}});
        public(&mut v);
        assert_eq!(v, json!({"id":"s1","state":"connected","status":{"screen":[1,2]}}));
        let mut v = json!({"sessions":[{"id":"s1","key":"k"},{"id":"s2","key":null}]});
        public(&mut v);
        assert_eq!(v, json!({"sessions":[{"id":"s1"},{"id":"s2"}]}));
    }

    #[test]
    fn error_text_has_state_and_reason() {
        let e = ApiError::conflict(json!({"error":"session is not connected","state":"connecting","disconnect_reason":null}));
        let text = error_text(e);
        assert_eq!(text, "session is not connected; state=connecting");
        let e = ApiError::conflict(json!({"error":"x","expired":"idle","client_login_error":"Wrong Password"}));
        assert_eq!(error_text(e), "x; client_login_error=Wrong Password; expired=idle");
        let e = ApiError::not_found("session s9 not found");
        assert_eq!(error_text(e), "session s9 not found");
    }
}
