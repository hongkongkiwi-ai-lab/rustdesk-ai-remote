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
    /// Get the session status (state, peer, screen, freshness).
    #[serde(rename = "status")]
    Status,
    /// Release all modifiers and mouse buttons (key-up / mouse-up for each).
    #[serde(rename = "release_all")]
    ReleaseAll,
    /// Take screenshot.
    /// Optional fields: `max_width` (downscale keeping aspect ratio, 0/absent =
    /// original size), `format` ("jpeg", default, or "png").
    #[serde(rename = "screenshot")]
    Screenshot { max_width: Option<u32>, format: Option<String> },
}

/// Layout of the per-process frame files. The pid is part of the name so that
/// two headless-client processes on one host cannot overwrite each other's
/// files.
fn frame_paths() -> (String, String) {
    let pid = std::process::id();
    (
        format!("/tmp/headless-{}.ivf", pid),
        format!("/tmp/headless-{}.png", pid),
    )
}

/// Path of the IVF file holding the most recent VP9 frames (write side).
pub fn frame_ivf_path() -> String {
    frame_paths().0
}

/// Path of the PNG decoded from the most recent frame batch.
pub fn frame_png_path() -> String {
    frame_paths().1
}

/// State of the latest decoded video frame.
#[derive(Default)]
struct FrameState {
    /// When the most recent video frame batch was received.
    batch_at: Option<std::time::Instant>,
    /// Set once a frame has been decoded successfully at least once.
    decoded: bool,
    w: i32,
    h: i32,
}


/// Connection state of the headless session, as reported by the `status` command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConnState {
    /// No TCP connection to the peer yet (rendezvous, hole punching, relay, handshake).
    Connecting,
    /// Login was attempted and we are waiting for the remote user to accept.
    AwaitingAccept,
    /// Authenticated: peer info received, input is forwarded.
    Connected,
    /// The session ended (or could not be set up); `disconnect_reason` says why if known.
    Disconnected,
}

impl std::fmt::Display for ConnState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connecting => write!(f, "connecting"),
            Self::AwaitingAccept => write!(f, "awaiting_accept"),
            Self::Connected => write!(f, "connected"),
            Self::Disconnected => write!(f, "disconnected"),
        }
    }
}

/// What a login error received from the peer means for the session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LoginErrorClass {
    /// The peer is showing its accept prompt; the remote user has not answered yet.
    AcceptWait,
    /// The login was refused (wrong password, or an unrelated error). The session loop
    /// keeps running exactly as before, but this is not an accept wait.
    Rejected,
}

/// Peer error text that always means "waiting for the remote user", whatever the password.
const ACCEPT_WAIT_ERROR_MARKERS: [&str; 3] = ["NO_PASSWORD_ACCESS", "No Password Access", "wait-remote-accept"];

/// Classify a login error from the peer.
///
/// `password_supplied` is whether a non-empty password was configured for this session.
/// Live finding 2026-12-10 (peer 1.5.5-class, accept prompt): with no password the empty-password
/// login attempt is answered with `Wrong Password` while the remote accept prompt is showing,
/// and `PeerInfo` follows once the user clicks accept. The same text with a non-empty password
/// is a real rejection.
pub fn classify_login_error(password_supplied: bool, login_error: &str) -> LoginErrorClass {
    let err = login_error.trim();
    if ACCEPT_WAIT_ERROR_MARKERS.iter().any(|m| err.contains(m)) {
        return LoginErrorClass::AcceptWait;
    }
    if !password_supplied && err == "Wrong Password" {
        return LoginErrorClass::AcceptWait;
    }
    LoginErrorClass::Rejected
}

/// The state to report after a login error was received.
///
/// `session_alive` is whether the session loop is still running (the stream has not
/// timed out, errored or closed). Once it is not, the state is `disconnected` and the
/// caller supplies the `disconnect_reason`.
pub fn login_attempt_state(password_supplied: bool, login_error: &str, session_alive: bool) -> ConnState {
    if !session_alive {
        return ConnState::Disconnected;
    }
    match classify_login_error(password_supplied, login_error) {
        LoginErrorClass::AcceptWait => ConnState::AwaitingAccept,
        LoginErrorClass::Rejected => ConnState::Connecting,
    }
}

/// Status of the session as tracked by the bridge.
#[derive(Default)]
struct SessionStatus {
    state: Option<ConnState>,
    direct: Option<bool>,
    login_error: Option<String>,
    disconnect_reason: Option<String>,
}

/// Shared state for the WS bridge.
#[derive(Clone)]
pub struct WsBridge {
    command_tx: Arc<Mutex<Option<mpsc::UnboundedSender<WsCommand>>>>,
    screen_sizes: Arc<RwLock<HashMap<usize, (i32, i32)>>>,
    peer_platform: Arc<RwLock<Platform>>,
    peer_info: Arc<RwLock<serde_json::Value>>,
    frame: Arc<Mutex<FrameState>>,
    target_id: Arc<RwLock<Option<String>>>,
    server: Arc<RwLock<Option<String>>>,
    status: Arc<RwLock<SessionStatus>>,
    pointer: Arc<RwLock<(i32, i32)>>,
}

impl WsBridge {
    pub fn new() -> Self {
        Self {
            command_tx: Arc::new(Mutex::new(None)),
            screen_sizes: Arc::new(RwLock::new(HashMap::new())),
            peer_platform: Arc::new(RwLock::new(Platform::Unknown)),
            peer_info: Arc::new(RwLock::new(serde_json::json!({}))),
            frame: Arc::new(Mutex::new(FrameState::default())),
            target_id: Arc::new(RwLock::new(None)),
            server: Arc::new(RwLock::new(None)),
            status: Arc::new(RwLock::new(SessionStatus::default())),
            pointer: Arc::new(RwLock::new((0, 0))),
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

    /// Record the target peer ID we are connecting to.
    pub fn set_target(&self, id: &str) {
        *self.target_id.write().unwrap() = Some(id.to_owned());
    }

    /// Record the rendezvous server that was configured for this session.
    pub fn set_server(&self, server: &str) {
        *self.server.write().unwrap() = if server.is_empty() { None } else { Some(server.to_owned()) };
    }

    pub fn set_state(&self, state: ConnState) {
        self.status.write().unwrap().state = Some(state);
    }

    pub fn get_state(&self) -> ConnState {
        self.status.read().unwrap().state.unwrap_or(ConnState::Connecting)
    }

    /// True once the session is authenticated and input is forwarded.
    pub fn is_connected(&self) -> bool {
        self.get_state() == ConnState::Connected
    }

    /// Record whether the connection is direct (true), relayed (false) or not yet known (None).
    pub fn set_direct(&self, direct: Option<bool>) {
        self.status.write().unwrap().direct = direct;
    }

    /// Record the latest login error text from the peer (None clears it).
    pub fn set_login_error(&self, err: Option<String>) {
        self.status.write().unwrap().login_error = err;
    }

    /// Mark the session as disconnected, with the reason if known.
    pub fn set_disconnected(&self, reason: &str) {
        let mut status = self.status.write().unwrap();
        if status.state != Some(ConnState::Disconnected) {
            status.state = Some(ConnState::Disconnected);
            status.disconnect_reason = if reason.is_empty() { None } else { Some(reason.to_owned()) };
        }
    }

    /// Record the last position a mouse command was sent to.
    pub fn set_pointer(&self, x: i32, y: i32) {
        *self.pointer.write().unwrap() = (x, y);
    }

    /// The last position a mouse command was sent to, (0, 0) if none was sent.
    pub fn get_pointer(&self) -> (i32, i32) {
        *self.pointer.read().unwrap()
    }

    /// Build the reply to a `status` request.
    pub fn status_reply(&self) -> serde_json::Value {
        let status = self.status.read().unwrap();
        let platform = self.get_peer_platform();
        let platform = if platform == Platform::Unknown {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(platform.to_string())
        };
        let screen = self.get_screen_size(0).map(|(w, h)| serde_json::json!([w, h])).unwrap_or(serde_json::Value::Null);
        let target_id = self.target_id.read().unwrap().clone();
        let server = self.server.read().unwrap().clone();
        let mut resp = serde_json::json!({
            "type": "status",
            "state": status.state.unwrap_or(ConnState::Connecting).to_string(),
            "target_id": target_id,
            "server": server,
            "direct": status.direct,
            "peer_platform": platform,
            "screen": screen,
            "last_frame_age_ms": self.last_frame_age_ms(),
            "login_error": status.login_error.clone(),
        });
        if let Some(reason) = &status.disconnect_reason {
            resp["disconnect_reason"] = serde_json::Value::String(reason.clone());
        }
        resp
    }

    /// Record that a video frame batch (w x h) was just received.
    pub fn note_frame_batch(&self, w: i32, h: i32) {
        let mut frame = self.frame.lock().unwrap();
        frame.batch_at = Some(std::time::Instant::now());
        if w > 0 && h > 0 {
            frame.w = w;
            frame.h = h;
        }
    }

    /// Record that the latest frame batch was decoded to `frame_png_path()`.
    pub fn note_frame_decoded(&self) {
        self.frame.lock().unwrap().decoded = true;
    }

    /// Milliseconds since the most recent video frame batch, or None if no
    /// batch was ever received.
    pub fn last_frame_age_ms(&self) -> Option<u64> {
        self.frame
            .lock()
            .unwrap()
            .batch_at
            .map(|t| t.elapsed().as_millis() as u64)
    }

    /// Build the reply to a `screenshot` request by encoding the latest
    /// decoded frame with ffmpeg. Blocking (runs ffmpeg); call from a blocking
    /// task.
    pub fn screenshot_reply(&self, max_width: u32, format: &str) -> Result<serde_json::Value, String> {
        use hbb_common::base64::{engine::general_purpose::STANDARD, Engine as _};
        let format = if format.eq_ignore_ascii_case("png") { "png" } else { "jpeg" };
        let (w, h) = {
            let frame = self.frame.lock().unwrap();
            if !frame.decoded {
                return Err("No frame yet".to_owned());
            }
            (frame.w, frame.h)
        };
        let (out_w, out_h) = if max_width > 0 && w > max_width as i32 {
            let out_w = max_width as i32;
            let out_h = ((h as f64) * (out_w as f64) / (w as f64)).round().max(1.0) as i32;
            (out_w, out_h)
        } else {
            (w, h)
        };
        let src = frame_png_path();
        let data: Vec<u8> = if format == "png" && (out_w, out_h) == (w, h) {
            std::fs::read(&src).map_err(|e| format!("Reading frame failed: {}", e))?
        } else {
            static REQ_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let req_id = REQ_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = format!("/tmp/headless-{}-req-{}.{}", std::process::id(), req_id, format);
            let mut args: Vec<String> = vec!["-y".into(), "-i".into(), src];
            if (out_w, out_h) != (w, h) {
                args.push("-vf".into());
                args.push(format!("scale={}:{}", out_w, out_h));
            }
            args.push("-q:v".into());
            args.push("3".into());
            args.push("-f".into());
            args.push("image2".into());
            args.push("-update".into());
            args.push("1".into());
            args.push(tmp.clone());
            let output = std::process::Command::new("ffmpeg").args(args).output();
            let result = match output {
                Ok(o) if o.status.success() => std::fs::read(&tmp)
                    .map_err(|e| format!("Reading encoded frame failed: {}", e)),
                Ok(o) => Err(format!(
                    "Frame encode failed: {}",
                    String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("")
                )),
                Err(e) => Err(format!("Frame encode failed to start: {}", e)),
            };
            let _ = std::fs::remove_file(&tmp);
            result?
        };
        let age_ms = self.last_frame_age_ms().unwrap_or(0);
        Ok(serde_json::json!({
            "type": "screenshot",
            "format": format,
            "width": out_w,
            "height": out_h,
            "age_ms": age_ms,
            "data": STANDARD.encode(data),
        }))
    }

    /// Parse a modifier name to ControlKey enum value.
    /// Returns the ControlKey enum variant.
    pub fn parse_modifier(name: &str) -> Option<base::message_proto::ControlKey> {
        use base::message_proto::ControlKey;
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
    pub fn parse_control_key(name: &str) -> Option<base::message_proto::ControlKey> {
        use base::message_proto::ControlKey;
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
                                    WsCommand::Screenshot { max_width, format } => {
                                        if !bridge.is_connected() {
                                            let err = serde_json::json!({"type": "error", "message": "No active session"});
                                            if ws_tx.send(Message::Text(err.to_string())).await.is_err() {
                                                return;
                                            }
                                            continue;
                                        }
                                        let max_width = max_width.unwrap_or(0);
                                        let format = format.clone().unwrap_or_default();
                                        let b = bridge.clone();
                                        // ffmpeg runs outside the async event loop
                                        let res = tokio::task::spawn_blocking(move || {
                                            b.screenshot_reply(max_width, &format)
                                        })
                                        .await;
                                        let resp = match res {
                                            Ok(Ok(v)) => v,
                                            Ok(Err(msg)) => serde_json::json!({"type": "error", "message": msg}),
                                            Err(e) => serde_json::json!({"type": "error", "message": format!("Screenshot task failed: {}", e)}),
                                        };
                                        if ws_tx.send(Message::Text(resp.to_string())).await.is_err() {
                                            return;
                                        }
                                    }
                                    WsCommand::Status => {
                                        let resp = bridge.status_reply();
                                        if ws_tx.send(Message::Text(resp.to_string())).await.is_err() {
                                            return;
                                        }
                                    }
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
                                    WsCommand::ReleaseAll => {
                                        let resp = if bridge.is_connected() && bridge.send_command(cmd) {
                                            serde_json::json!({"type": "ok"})
                                        } else {
                                            serde_json::json!({"type": "error", "message": "No active session"})
                                        };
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

#[cfg(test)]
mod login_state_tests {
    use super::*;

    const WRONG_PASSWORD: &str = "Wrong Password";

    /// Consent mode: no password, the empty-password attempt is answered with
    /// "Wrong Password" while the remote accept prompt is showing (live 2026-12-10).
    #[test]
    fn consent_wait_reports_awaiting_accept() {
        assert_eq!(classify_login_error(false, WRONG_PASSWORD), LoginErrorClass::AcceptWait);
        assert_eq!(classify_login_error(false, "No Password Access"), LoginErrorClass::AcceptWait);
        assert_eq!(classify_login_error(false, "NO_PASSWORD_ACCESS"), LoginErrorClass::AcceptWait);
        assert_eq!(classify_login_error(false, "wait-remote-accept"), LoginErrorClass::AcceptWait);
        assert_eq!(
            login_attempt_state(false, WRONG_PASSWORD, true),
            ConnState::AwaitingAccept
        );
        // ...and it stays so whatever password was configured for the marker texts
        assert_eq!(
            login_attempt_state(true, "No Password Access", true),
            ConnState::AwaitingAccept
        );
    }

    /// Password mode: a non-empty password that is rejected is a real rejection.
    #[test]
    fn wrong_password_is_not_awaiting_accept() {
        assert_eq!(classify_login_error(true, WRONG_PASSWORD), LoginErrorClass::Rejected);
        assert_eq!(classify_login_error(true, "Wrong 2FA Code"), LoginErrorClass::Rejected);
        assert_eq!(classify_login_error(false, "Offline"), LoginErrorClass::Rejected);
        let state = login_attempt_state(true, WRONG_PASSWORD, true);
        assert_ne!(state, ConnState::AwaitingAccept);
        assert_eq!(state, ConnState::Connecting);
    }

    /// Authenticated: the session reports `connected` and the login error is cleared.
    #[test]
    fn connected_reports_connected() {
        let bridge = WsBridge::new();
        bridge.set_login_error(Some(WRONG_PASSWORD.to_owned()));
        bridge.set_state(ConnState::AwaitingAccept);
        // what `HeadlessSession::handle_peer_info` does
        bridge.set_login_error(None);
        bridge.set_state(ConnState::Connected);
        assert_eq!(bridge.get_state(), ConnState::Connected);
        let reply = bridge.status_reply();
        assert_eq!(reply["state"], "connected");
        assert!(reply["login_error"].is_null());
        assert!(reply.get("disconnect_reason").is_none());
    }

    /// Accept wait that ends (timeout or peer went away): `disconnected` with a reason.
    #[test]
    fn ended_session_reports_disconnected_with_reason() {
        assert_eq!(login_attempt_state(false, WRONG_PASSWORD, false), ConnState::Disconnected);
        assert_eq!(login_attempt_state(true, WRONG_PASSWORD, false), ConnState::Disconnected);
        let bridge = WsBridge::new();
        bridge.set_login_error(Some(WRONG_PASSWORD.to_owned()));
        bridge.set_state(ConnState::AwaitingAccept);
        bridge.set_disconnected("Timeout waiting for the remote user to accept");
        let reply = bridge.status_reply();
        assert_eq!(reply["state"], "disconnected");
        assert_eq!(reply["disconnect_reason"], "Timeout waiting for the remote user to accept");
        assert_eq!(reply["login_error"], WRONG_PASSWORD);
        // a later disconnect does not overwrite the first reason
        bridge.set_disconnected("later");
        assert_eq!(bridge.status_reply()["disconnect_reason"], "Timeout waiting for the remote user to accept");
    }

    #[test]
    fn fresh_session_reports_connecting() {
        let bridge = WsBridge::new();
        assert_eq!(bridge.status_reply()["state"], "connecting");
        assert_eq!(bridge.status_reply()["login_error"], serde_json::Value::Null);
    }
}
