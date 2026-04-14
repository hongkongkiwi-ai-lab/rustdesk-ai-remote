//! WebSocket bridge for AI-controlled headless remote desktop.
//!
//! Accepts JSON input commands from connected WebSocket clients
//! and forwards them to the headless session.

use std::sync::{Arc, Mutex, RwLock};
use std::collections::HashMap;

use futures_util::{SinkExt, StreamExt};
use hbb_common::log;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Commands received from WebSocket clients.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "type")]
pub enum WsCommand {
    /// Move mouse to (x, y).
    #[serde(rename = "mousemove")]
    MouseMove { x: i32, y: i32 },
    /// Left click at (x, y).
    #[serde(rename = "click")]
    Click { x: i32, y: i32, alt: bool, ctrl: bool, shift: bool, command: bool },
    /// Right click at (x, y).
    #[serde(rename = "rightclick")]
    RightClick { x: i32, y: i32, alt: bool, ctrl: bool, shift: bool, command: bool },
    /// Double click at (x, y).
    #[serde(rename = "doubleclick")]
    DoubleClick { x: i32, y: i32, alt: bool, ctrl: bool, shift: bool, command: bool },
    /// Mouse down.
    #[serde(rename = "mousedown")]
    MouseDown { x: i32, y: i32, button: Option<String> },
    /// Mouse up.
    #[serde(rename = "mouseup")]
    MouseUp { x: i32, y: i32, button: Option<String> },
    /// Drag from (x1,y1) to (x2,y2).
    #[serde(rename = "drag")]
    Drag { x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: Option<u64> },
    /// Scroll.
    #[serde(rename = "scroll")]
    Scroll { x: i32, y: i32, dx: i32, dy: i32 },
    /// Key down.
    #[serde(rename = "keydown")]
    KeyDown { key: String },
    /// Key up.
    #[serde(rename = "keyup")]
    KeyUp { key: String },
    /// Key press.
    #[serde(rename = "keypress")]
    KeyPress { key: String },
    /// Type text.
    #[serde(rename = "type")]
    Type { text: String },
    /// Get screen size.
    #[serde(rename = "screensize")]
    ScreenSize,
    /// Take screenshot.
    #[serde(rename = "screenshot")]
    Screenshot,
}

/// Shared state for the WS bridge.
#[derive(Clone)]
pub struct WsBridge {
    command_tx: Arc<Mutex<Option<mpsc::UnboundedSender<WsCommand>>>>,
    screen_sizes: Arc<RwLock<HashMap<usize, (i32, i32)>>>,
}

impl WsBridge {
    pub fn new() -> Self {
        Self {
            command_tx: Arc::new(Mutex::new(None)),
            screen_sizes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn set_command_sender(&self, tx: mpsc::UnboundedSender<WsCommand>) {
        *self.command_tx.lock().unwrap() = Some(tx);
    }

    pub fn send_command(&self, cmd: WsCommand) -> bool {
        if let Some(tx) = self.command_tx.lock().unwrap().as_ref() {
            tx.send(cmd).is_ok()
        } else {
            false
        }
    }

    pub fn update_screen_size(&self, display: usize, w: i32, h: i32) {
        self.screen_sizes.write().unwrap().insert(display, (w, h));
    }

    pub fn get_screen_size(&self, display: usize) -> Option<(i32, i32)> {
        self.screen_sizes.read().unwrap().get(&display).copied()
    }
}

/// Start the WebSocket server on the given port.
pub async fn start_ws_server(bridge: WsBridge, port: u16) {
    let addr = format!("0.0.0.0:{}", port);
    log::info!("[ws_bridge] Starting WebSocket server on {}", addr);

    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            log::error!("[ws_bridge] Failed to bind: {}", e);
            return;
        }
    };

    while let Ok((stream, _addr)) = listener.accept().await {
        let bridge = bridge.clone();
        tokio::spawn(async move {
            handle_ws_client(bridge, stream).await;
        });
    }
}

async fn handle_ws_client(bridge: WsBridge, stream: tokio::net::TcpStream) {
    let ws_stream = match tokio_tungstenite::accept_async(stream).await {
        Ok(s) => s,
        Err(e) => {
            log::error!("[ws_bridge] Handshake failed: {}", e);
            return;
        }
    };
    log::info!("[ws_bridge] Client connected");
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    loop {
        tokio::select! {
            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<WsCommand>(&text) {
                            Ok(cmd) => {
                                match &cmd {
                                    WsCommand::ScreenSize => {
                                        let sizes = bridge.screen_sizes.read().unwrap().clone();
                                        let resp = serde_json::json!({
                                            "type": "screensize",
                                            "sizes": sizes.into_iter().map(|(d, (w, h))| (d, w, h)).collect::<Vec<_>>(),
                                        });
                                        if ws_tx.send(Message::Text(resp.to_string())).await.is_err() {
                                            return;
                                        }
                                    }
                                    _ => {
                                        if !bridge.send_command(cmd) {
                                            let err = serde_json::json!({"type": "error", "message": "No active session"});
                                            if ws_tx.send(Message::Text(err.to_string())).await.is_err() {
                                                return;
                                            }
                                        } else {
                                            let ok = serde_json::json!({"type": "ok"});
                                            if ws_tx.send(Message::Text(ok.to_string())).await.is_err() {
                                                return;
                                            }
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                let err = serde_json::json!({"type": "error", "message": format!("Invalid: {}", e)});
                                if ws_tx.send(Message::Text(err.to_string())).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        if ws_tx.send(Message::Pong(data)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        log::info!("[ws_bridge] Client disconnected");
                        return;
                    }
                    _ => {}
                }
            }
        }
    }
}
