//! HTTP control API: bearer-token check and the JSON endpoints.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::manager::CreateBody;

/// Command types accepted by `POST /sessions/{id}/input`.
pub const INPUT_TYPES: &[&str] = &[
    "mousemove",
    "mousedown",
    "mouseup",
    "click",
    "rightclick",
    "doubleclick",
    "drag",
    "scroll",
    "keydown",
    "keyup",
    "keypress",
    "type",
    "hotkey",
    "key",
    "touchmove",
    "release_all",
    "nav",
];

/// Time the client gets to apply one input command.
pub(crate) const INPUT_TIMEOUT: Duration = Duration::from_secs(3);
/// Time the client gets to capture and send a screenshot.
pub(crate) const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(10);

pub fn router(manager: Arc<crate::manager::Manager>) -> Router {
    let token = manager.config().token.clone();
    Router::new()
        .route("/sessions", post(create).get(list))
        .route("/sessions/{id}", get(status).delete(delete_session))
        .route("/sessions/{id}/screenshot", post(screenshot))
        .route("/sessions/{id}/input", post(input))
        .route("/kill", post(kill))
        .layer(middleware::from_fn_with_state(token, auth))
        .with_state(manager)
}

/// Every request must carry `Authorization: Bearer <token>`.
async fn auth(State(token): State<String>, req: Request, next: Next) -> Response {
    let given = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    let ok = given.is_some_and(|g| constant_time_eq(g.as_bytes(), token.as_bytes()));
    if !ok {
        return ApiError::new(StatusCode::UNAUTHORIZED, "missing or invalid bearer token").into_response();
    }
    next.run(req).await
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn create(State(m): State<Arc<crate::manager::Manager>>, body: Result<Json<CreateBody>, axum::extract::rejection::JsonRejection>) -> Result<Response, ApiError> {
    let Json(body) = body.map_err(|e| ApiError::bad_request(format!("invalid JSON body: {}", e.body_text())))?;
    let v = m.create(body, Instant::now()).await?;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

async fn list(State(m): State<Arc<crate::manager::Manager>>) -> Json<Value> {
    Json(m.list(Instant::now()).await)
}

async fn status(State(m): State<Arc<crate::manager::Manager>>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    Ok(Json(m.status(&id, Instant::now()).await?))
}

async fn delete_session(State(m): State<Arc<crate::manager::Manager>>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    Ok(Json(m.delete(&id, Instant::now()).await?))
}

/// Body = `{"max_width"?: number, "format"?: "jpeg"|"png"}`; only those two keys are forwarded.
pub(crate) fn screenshot_command(body: &Value) -> Result<Value, ApiError> {
    let obj = body.as_object().ok_or_else(|| ApiError::bad_request("body must be a JSON object"))?;
    let mut cmd = json!({"type": "screenshot"});
    if let Some(w) = obj.get("max_width") {
        let w = w
            .as_u64()
            .ok_or_else(|| ApiError::bad_request("max_width must be a non-negative integer"))?;
        cmd["max_width"] = json!(w.min(u32::MAX as u64));
    }
    if let Some(f) = obj.get("format") {
        let f = f
            .as_str()
            .filter(|f| *f == "jpeg" || *f == "png")
            .ok_or_else(|| ApiError::bad_request("format must be jpeg or png"))?;
        cmd["format"] = json!(f);
    }
    Ok(cmd)
}

async fn screenshot(
    State(m): State<Arc<crate::manager::Manager>>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    // An empty body means defaults; otherwise it must be a JSON object.
    let cmd = if body.is_empty() {
        json!({"type": "screenshot"})
    } else {
        let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(format!("invalid JSON body: {e}")))?;
        screenshot_command(&v)?
    };
    Ok(Json(m.forward(&id, cmd, SCREENSHOT_TIMEOUT, None, Instant::now()).await?))
}

/// Body = one client command object; `status`, `screenshot` and unknown types are rejected.
pub(crate) fn input_command(body: &Value) -> Result<(Value, String), ApiError> {
    let obj = body.as_object().ok_or_else(|| ApiError::bad_request("body must be a JSON object"))?;
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("body must have a string \"type\""))?;
    if !INPUT_TYPES.contains(&kind) {
        return Err(ApiError::bad_request(format!(
            "\"{kind}\" is not an input command; allowed: {}",
            INPUT_TYPES.join(", ")
        )));
    }
    Ok((body.clone(), kind.to_string()))
}

async fn input(
    State(m): State<Arc<crate::manager::Manager>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let (cmd, kind) = input_command(&body)?;
    let value = m.forward(&id, cmd, INPUT_TIMEOUT, Some(&kind), Instant::now()).await?;
    // Never log the command itself: typed text may be a password typed on the remote machine.
    tracing::debug!(session = %id, action = %kind, "input forwarded");
    Ok(Json(value))
}

async fn kill(State(m): State<Arc<crate::manager::Manager>>) -> Json<Value> {
    let killed = m.kill_all().await;
    tracing::info!(killed, "kill: all sessions closed");
    Json(json!({ "killed": killed }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ConnState;

    #[test]
    fn input_whitelist() {
        // Forwarded as sent: the short click form (no modifier fields) and the explicit one both
        // reach the client unchanged. The client defaults the modifiers to false.
        for body in [
            json!({"type":"click","x":10,"y":20}),
            json!({"type":"rightclick","x":10,"y":20,"ctrl":true}),
            json!({"type":"doubleclick","x":10,"y":20,"alt":false,"ctrl":false,"shift":false,"command":true}),
            json!({"type":"keydown","key":"enter"}),
            json!({"type":"keyup","key":"13"}),
        ] {
            let (cmd, kind) = input_command(&body).unwrap();
            assert_eq!(cmd, body, "the body is not rewritten");
            assert_eq!(kind, body["type"].as_str().unwrap());
        }
        assert!(input_command(&json!({"type":"click","x":1,"y":2})).is_ok());
        assert!(input_command(&json!({"type":"release_all"})).is_ok());
        for bad in [json!({"type":"status"}), json!({"type":"screenshot"}), json!({"type":"reboot"}), json!({}), json!({"type":1}), json!([])] {
            assert!(input_command(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn screenshot_body() {
        assert_eq!(screenshot_command(&json!({})).unwrap(), json!({"type":"screenshot"}));
        assert_eq!(
            screenshot_command(&json!({"max_width":1280,"format":"png","junk":1})).unwrap(),
            json!({"type":"screenshot","max_width":1280,"format":"png"})
        );
        assert!(screenshot_command(&json!({"format":"gif"})).is_err());
        assert!(screenshot_command(&json!({"max_width":-1})).is_err());
    }

    #[test]
    fn token_comparison() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    /// Keeps `ConnState` referenced here as well so the state vocabulary is shared.
    #[test]
    fn state_vocabulary() {
        assert_eq!(ConnState::from_client("awaiting_accept").unwrap().as_str(), "awaiting_accept");
        assert!(ConnState::from_client("paused").is_none());
    }
}
