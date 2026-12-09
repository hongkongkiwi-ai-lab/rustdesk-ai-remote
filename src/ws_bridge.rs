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

/// Detected remote platform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Platform {
    Unknown,
    Windows,
    Linux,
    macOS,
    Android,
}

impl std::fmt::Display for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown => write!(f, "unknown"),
            Self::Windows => write!(f, "windows"),
            Self::Linux => write!(f, "linux"),
            Self::macOS => write!(f, "macos"),
            Self::Android => write!(f, "android"),
        }
    }
}

impl Platform {
    pub fn from_proto(s: &str) -> Self {
        let lower = s.to_lowercase();
        if lower.contains("windows") {
            Self::Windows
        } else if lower.contains("linux") {
            Self::Linux
        } else if lower.contains("mac") {
            Self::macOS
        } else if lower.contains("android") {
            Self::Android
        } else {
            Self::Unknown
        }
    }
}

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
    /// Hotkey combination (platform-independent ControlKey).
    /// modifiers: ["ctrl", "alt", "shift", "meta", "rctrl", "ralt", "rshift", "rwin"]
    /// key: "enter", "tab", "escape", "f1"-"f12", "up", "down", "left", "right",
    ///       "home", "end", "pageup", "pagedown", "delete", "backspace",
    ///       "space", "insert", "print", "snapshot", "scroll", "pause",
    ///       "numpad0"-"numpad9", "capslock", "numlock"
    /// Or any ControlKey name from the RustDesk protobuf enum.
    #[serde(rename = "hotkey")]
    Hotkey { key: String, modifiers: Vec<String>, press: Option<bool> },
    /// Named key press (enter, tab, escape, etc.) — shortcut for hotkey with no modifiers.
    #[serde(rename = "key")]
    NamedKey { key: String },
    /// Touch start (for Android)
    #[serde(rename = "touchstart")]
    TouchStart { x: i32, y: i32 },
    /// Touch move (for Android)
    #[serde(rename = "touchmove")]
    TouchMove { x: i32, y: i32 },
    /// Touch end (for Android)
    #[serde(rename = "touchend")]
    TouchEnd { x: i32, y: i32 },
    /// Get peer info (platform, display, etc.)
    #[serde(rename = "peerinfo")]
    PeerInfo,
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
    peer_platform: Arc<RwLock<Platform>>,
    peer_info: Arc<RwLock<serde_json::Value>>,
}

impl WsBridge {
    pub fn new() -> Self {
        Self {
            command_tx: Arc::new(Mutex::new(None)),
            screen_sizes: Arc::new(RwLock::new(HashMap::new())),
            peer_platform: Arc::new(RwLock::new(Platform::Unknown)),
            peer_info: Arc::new(RwLock::new(serde_json::json!({}))),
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

    pub fn set_peer_platform(&self, platform: Platform) {
        *self.peer_platform.write().unwrap() = platform;
    }

    pub fn get_peer_platform(&self) -> Platform {
        *self.peer_platform.read().unwrap()
    }

    pub fn set_peer_info(&self, info: serde_json::Value) {
        *self.peer_info.write().unwrap() = info;
    }

    pub fn get_peer_info(&self) -> serde_json::Value {
        self.peer_info.read().unwrap().clone()
    }

    /// Parse a modifier name to ControlKey enum value.
    /// Returns the ControlKey enum variant.
    pub fn parse_modifier(name: &str) -> Option<hbb_common::message_proto::ControlKey> {
        use hbb_common::message_proto::ControlKey;
        match name.to_lowercase().as_str() {
            "ctrl" | "control" => Some(ControlKey::Control),
            "alt" | "menu" => Some(ControlKey::Alt),
            "shift" => Some(ControlKey::Shift),
            "meta" | "super" | "cmd" | "command" => Some(ControlKey::Meta),
            "rctrl" | "rcontrol" => Some(ControlKey::RControl),
            "ralt" => Some(ControlKey::RAlt),
            "rshift" => Some(ControlKey::RShift),
            "rwin" => Some(ControlKey::RWin),
            _ => None,
        }
    }

    /// Parse a key name to ControlKey enum value.
    /// Returns the ControlKey enum variant.
    pub fn parse_control_key(name: &str) -> Option<hbb_common::message_proto::ControlKey> {
        use hbb_common::message_proto::ControlKey;
        match name.to_lowercase().as_str() {
            "enter" | "return" => Some(ControlKey::Return),
            "tab" => Some(ControlKey::Tab),
            "escape" | "esc" => Some(ControlKey::Escape),
            "backspace" | "back" => Some(ControlKey::Backspace),
            "delete" | "del" => Some(ControlKey::Delete),
            "insert" => Some(ControlKey::Insert),
            "home" => Some(ControlKey::Home),
            "end" => Some(ControlKey::End),
            "pageup" | "prior" => Some(ControlKey::PageUp),
            "pagedown" | "next" => Some(ControlKey::PageDown),
            "space" => Some(ControlKey::Space),
            "up" | "arrowup" => Some(ControlKey::UpArrow),
            "down" | "arrowdown" => Some(ControlKey::DownArrow),
            "left" | "arrowleft" => Some(ControlKey::LeftArrow),
            "right" | "arrowright" => Some(ControlKey::RightArrow),
            "f1" => Some(ControlKey::F1),
            "f2" => Some(ControlKey::F2),
            "f3" => Some(ControlKey::F3),
            "f4" => Some(ControlKey::F4),
            "f5" => Some(ControlKey::F5),
            "f6" => Some(ControlKey::F6),
            "f7" => Some(ControlKey::F7),
            "f8" => Some(ControlKey::F8),
            "f9" => Some(ControlKey::F9),
            "f10" => Some(ControlKey::F10),
            "f11" => Some(ControlKey::F11),
            "f12" => Some(ControlKey::F12),
            "capslock" => Some(ControlKey::CapsLock),
            "numlock" => Some(ControlKey::NumLock),
            "scroll" => Some(ControlKey::Scroll),
            "print" => Some(ControlKey::Print),
            "snapshot" | "printscreen" | "prtsc" => Some(ControlKey::Snapshot),
            "pause" | "break" => Some(ControlKey::Pause),
            "numpad0" => Some(ControlKey::Numpad0),
            "numpad1" => Some(ControlKey::Numpad1),
            "numpad2" => Some(ControlKey::Numpad2),
            "numpad3" => Some(ControlKey::Numpad3),
            "numpad4" => Some(ControlKey::Numpad4),
            "numpad5" => Some(ControlKey::Numpad5),
            "numpad6" => Some(ControlKey::Numpad6),
            "numpad7" => Some(ControlKey::Numpad7),
            "numpad8" => Some(ControlKey::Numpad8),
            "numpad9" => Some(ControlKey::Numpad9),
            "apps" => Some(ControlKey::Apps),
            "help" => Some(ControlKey::Help),
            "sleep" => Some(ControlKey::Sleep),
            "power" => Some(ControlKey::Power),
            "ralt" => Some(ControlKey::RAlt),
            "rwin" | "rcommand" => Some(ControlKey::RWin),
            "rctrl" => Some(ControlKey::RControl),
            "rshift" => Some(ControlKey::RShift),
            "lockscreen" => Some(ControlKey::LockScreen),
            _ => None,
        }
    }
}

/// Start the WebSocket server on the given bind address and port.
///
/// `bind_addr` is normally `127.0.0.1`; pass `0.0.0.0` to listen on all
/// interfaces (the API has no authentication, so only do that behind a
/// trusted proxy).
pub async fn start_ws_server(bridge: WsBridge, bind_addr: &str, port: u16) {
    let addr = format!("{}:{}", bind_addr, port);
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
                                    WsCommand::PeerInfo => {
                                        let info = bridge.get_peer_info();
                                        let platform = bridge.get_peer_platform();
                                        let resp = serde_json::json!({
                                            "type": "peerinfo",
                                            "platform": platform.to_string(),
                                            "info": info,
                                        });
                                        if ws_tx.send(Message::Text(resp.to_string())).await.is_err() {
                                            return;
                                        }
                                    }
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
