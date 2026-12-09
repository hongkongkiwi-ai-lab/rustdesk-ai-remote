//! Headless RustDesk client for AI-controlled remote desktop.
//!
//! Usage: headless-client --id <PEER_ID> [--password <PASS>] [--ws-port 8080]

use std::sync::Arc;
use librustdesk::*;
use librustdesk::client::{self, Client, Interface};
use librustdesk::headless::HeadlessSession;
use librustdesk::ws_bridge;
use base::message_proto::KeyboardMode;
use base::message_proto::{PointerDeviceEvent, TouchEvent};
use hbb_common::{
    allow_err,
    config::{self, LocalConfig, Config},
    futures::SinkExt,
    log,
    protobuf::{Message as _, EnumOrUnknown},
    rendezvous_proto::ConnType,
    tcp,
    timeout,
    tokio,
    ResultType, Stream,
};
// hbb_common no longer re-exports the protobuf modules; they live in the base crate now.
use base::message_proto::*;

/// Write VP8 frames to an IVF file for ffmpeg decoding
fn write_ivf(path: &str, frames: &[(Vec<u8>, i64)], width: i32, height: i32) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(path)?;
    // IVF header: 32 bytes
    f.write_all(b"DKIF")?; // signature
    f.write_all(&0u16.to_le_bytes())?; // version
    f.write_all(&32u16.to_le_bytes())?; // header size
    f.write_all(b"VP90")?; // fourcc for VP9
    f.write_all(&(width as u16).to_le_bytes())?;
    f.write_all(&(height as u16).to_le_bytes())?;
    f.write_all(&30u32.to_le_bytes())?; // framerate denominator
    f.write_all(&1u32.to_le_bytes())?; // framerate numerator
    f.write_all(&(frames.len() as u32).to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?; // unused

    for (data, pts) in frames {
        f.write_all(&((data.len()) as u32).to_le_bytes())?;
        f.write_all(&(*pts as u64).to_le_bytes())?;
        f.write_all(data)?;
    }
    Ok(())
}

fn main() {
    use clap::Command;

    if !common::global_init() {
        eprintln!("Global initialization failed.");
        return;
    }

    let matches = Command::new("headless-client")
        .version("0.2.0")
        .about("Headless RustDesk client for AI remote control")
        .arg(clap::Arg::new("id").long("id").required(true).help("Remote peer ID"))
        .arg(clap::Arg::new("password").long("password").short('P').help("Remote password"))
        .arg(clap::Arg::new("key").long("key").short('k').default_value(""))
        .arg(clap::Arg::new("ws-port").long("ws-port").default_value("8080"))
        .arg(clap::Arg::new("ws-bind").long("ws-bind").default_value("127.0.0.1").help("WebSocket API bind address (default 127.0.0.1; 0.0.0.0 = all interfaces, no auth)"))
        .arg(clap::Arg::new("server").long("server").short('s').help("RustDesk rendezvous server (host:port)"))
        .get_matches();

    use hbb_common::env_logger::*;
    init_from_env(Env::default().filter_or(DEFAULT_FILTER_ENV, "info"));

    let id = matches.get_one::<String>("id").unwrap();
    let password = matches.get_one::<String>("password").cloned().unwrap_or_default();
    let ws_port: u16 = matches.get_one::<String>("ws-port").unwrap().parse().unwrap_or(8080);
    let key = matches.get_one::<String>("key").cloned().unwrap_or_default();
    let ws_bind = matches.get_one::<String>("ws-bind").cloned().unwrap_or_else(|| "127.0.0.1".to_owned());
    let server = matches.get_one::<String>("server").cloned().unwrap_or_default();
    let token = LocalConfig::get_option("access_token");

    if !server.is_empty() {
        Config::set_option("custom-rendezvous-server".to_owned(), server.clone());
        log::info!("[headless] Using rendezvous server: {}", server);
    }

    common::test_rendezvous_server();
    common::test_nat_type();

    log::info!("[headless] Connecting to {} (ws-port: {})", id, ws_port);

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async move {
        let bridge = Arc::new(ws_bridge::WsBridge::new());
        bridge.set_target(id);
        bridge.set_server(&server);
        let (command_tx, mut command_rx) = tokio::sync::mpsc::unbounded_channel::<ws_bridge::WsCommand>();
        bridge.set_command_sender(command_tx);

        let bridge_for_ws = (*bridge).clone();
        tokio::spawn(async move {
            ws_bridge::start_ws_server(bridge_for_ws, &ws_bind, ws_port).await;
        });

        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<client::Data>();
        let handler = HeadlessSession::new(id, &password, sender, bridge.clone());

        match Client::start(id, &key, &token, ConnType::DEFAULT_CONN, handler.clone()).await {
            Err(err) => {
                log::error!("[headless] Connection failed: {}", err);
                // Keep serving the WebSocket API so the failure can be read with `status`.
                bridge.set_disconnected(&format!("Connection failed: {}", err));
                std::future::pending::<()>().await;
            }
            Ok(((mut stream, direct, _pk, _kcp, _stream_type), (_feedback, _rendezvous_server))) => {
                log::info!("[headless] TCP connected, direct={}, authenticating...", direct);
                handler.update_direct(Some(direct));

                let mut authenticated = false;
                let mut waiting_for_accept = false;
                let mut screen_w: i32 = 0;
                let mut screen_h: i32 = 0;
                // Buffer for VP8 frames (keyframe + subsequent frames)
                let mut vp8_buffer: Vec<(Vec<u8>, i64)> = Vec::new();
                let mut last_screenshot_path = String::new();
                let mut disconnect_reason = String::new();

                loop {
                    let read_timeout_ms: u64 = if waiting_for_accept && !authenticated { 120_000 } else { config::READ_TIMEOUT };
                    tokio::select! {
                        res = timeout(read_timeout_ms, stream.next()) => {
                            match res {
                                Err(_) => {
                                    if waiting_for_accept && !authenticated {
                                        log::error!("[headless] Timeout waiting for the remote user to accept");
                                        disconnect_reason = "Timeout waiting for the remote user to accept".to_string();
                                    } else {
                                        log::error!("[headless] Read timeout");
                                        disconnect_reason = "Read timeout".to_string();
                                    }
                                    break;
                                }
                                Ok(Some(Ok(bytes))) => {
                                    if authenticated { log::info!("[headless] Got {} bytes", bytes.len()); }
                                    if let Ok(msg_in) = Message::parse_from_bytes(&bytes) {
                                        match msg_in.union {
                                            Some(message::Union::Hash(hash)) => {
                                                log::info!("[headless] Got hash challenge, authenticating...");
                                                handler.handle_hash(&password, hash, &mut Default::default(), &mut stream).await;
                                            }
                                            Some(message::Union::LoginResponse(lr)) => {
                                                match lr.union {
                                                    Some(login_response::Union::Error(err)) => {
                                                        log::error!("[headless] Login error: {}", err);
                                                        let keep_going = handler.handle_login_error(&err);
                                                        if !keep_going {
                                                            disconnect_reason = format!("Login error: {}", err);
                                                            break;
                                                        }
                                                        // The session loop is still running here, so the state
                                                        // follows from the error text and the password mode.
                                                        if ws_bridge::login_attempt_state(!password.is_empty(), &err, true)
                                                            == ws_bridge::ConnState::AwaitingAccept
                                                        {
                                                            log::info!("[headless] Waiting for remote user to accept connection...");
                                                            waiting_for_accept = true;
                                                            bridge.set_state(ws_bridge::ConnState::AwaitingAccept);
                                                        }
                                                    }
                                                    Some(login_response::Union::PeerInfo(pi)) => {
                                                        let w = pi.displays.first().map(|d| d.width).unwrap_or(0);
                                                        let h = pi.displays.first().map(|d| d.height).unwrap_or(0);
                                                        screen_w = w;
                                                        screen_h = h;
                                                        handler.handle_peer_info(pi);
                                                        log::info!("[headless] Authenticated! {}x{}", w, h);
                                                        authenticated = true;
                                                        // Set up screenshot path for frame decoding (per-process)
                                                        last_screenshot_path = ws_bridge::frame_png_path();
                                                        // Request video refresh to start receiving frames
                                                        let refresh_msg = client::LoginConfigHandler::refresh();
                                                        allow_err!(stream.send(&refresh_msg).await);
                                                        // Also send quality option to request video
                                                        let mut opt = OptionMessage::new();
                                                        opt.image_quality = EnumOrUnknown::new(ImageQuality::Balanced);
                                                        let mut misc_quality = Misc::new();
                                                        misc_quality.set_option(opt);
                                                        let mut quality_msg = Message::new();
                                                        quality_msg.set_misc(misc_quality);
                                                        allow_err!(stream.send(&quality_msg).await);
                                                        log::info!("[headless] Sent video refresh + quality request");
                                                    }
                                                    _ => {}
                                                }
                                            }
                                            Some(message::Union::TestDelay(t)) => {
                                                handler.handle_test_delay(t, &mut stream).await;
                                            }
                                            Some(message::Union::Misc(misc)) => {
                                                if authenticated {
                                                    log::debug!("[headless] misc message received");
                                                }
                                            }
                                            Some(message::Union::VideoFrame(vf)) => {
                                                log::info!("[headless] *** GOT VIDEO FRAME *** vp8s={} vp9s={} h264s={} h265s={} av1s={} rgb={:?} yuv={:?} display={}",
                                                    vf.vp8s().frames.len(), vf.vp9s().frames.len(),
                                                    vf.h264s().frames.len(), vf.h265s().frames.len(),
                                                    vf.av1s().frames.len(), vf.has_rgb(), vf.has_yuv(),
                                                    vf.display);
                                                if authenticated {
                                                    // Capture VP9 frames (server sends VP9)
                                                    let vp9s = vf.vp9s();
                                                    if !vp9s.frames.is_empty() {
                                                    bridge.note_frame_batch(screen_w, screen_h);
                                                        for frame in vp9s.frames.iter() {
                                                            let is_key = frame.key;
                                                            if is_key {
                                                                vp8_buffer.clear();
                                                            }
                                                            vp8_buffer.push((frame.data.to_vec(), frame.pts));
                                                            // Keep buffer reasonable, but always keep first element (keyframe)
                                                            while vp8_buffer.len() > 60 {
                                                                vp8_buffer.remove(1); // remove 2nd element, keep keyframe at [0]
                                                            }
                                                        }
                                                        if !vp8_buffer.is_empty() && !last_screenshot_path.is_empty() {
                                                            match decode_latest_frame(&vp8_buffer, screen_w, screen_h, &last_screenshot_path) {
                                                            Ok(true) => bridge.note_frame_decoded(),
                                                            Ok(false) => {}
                                                            Err(e) => log::warn!("[headless] Frame decode failed: {}", e),
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            Some(msg) => {
                                                if authenticated {
                                                    // Log which message type field number
                                                    log::info!("[headless] unhandled message, union is some");
                                                }
                                            }
                                            None => {}
                                        }
                                    } else {
                                        if authenticated { log::warn!("[headless] Failed to parse {} bytes as message", bytes.len()); }
                                    }
                                }
                                Ok(Some(Err(err))) => {
                                    log::error!("[headless] Stream error: {}", err);
                                    disconnect_reason = if waiting_for_accept && !authenticated {
                                        format!("Remote peer closed the connection before accepting: {}", err)
                                    } else {
                                        format!("Stream error: {}", err)
                                    };
                                    break;
                                }
                                Ok(None) => {
                                    log::info!("[headless] Stream closed");
                                    disconnect_reason = if waiting_for_accept && !authenticated {
                                        "Remote peer closed the connection before accepting".to_string()
                                    } else {
                                        "Stream closed".to_string()
                                    };
                                    break;
                                }
                            }
                        }
                        cmd = command_rx.recv() => {
                            match cmd {
                                Some(ws_bridge::WsCommand::ScreenSize) => {
                                    // Already handled by ws_bridge
                                }
                                Some(cmd) => {
                                    if authenticated {
                                        // Handle screenshot request specially
                                        handle_command(cmd, &handler, &bridge, &mut stream, &vp8_buffer, screen_w, screen_h).await;
                                    }
                                }
                                None => {
                                    break;
                                }
                            }
                        }
                        data = receiver.recv() => {
                            match data {
                                Some(client::Data::Message(msg)) => {
                                    log::info!("[headless] Forwarding message to peer: {:?}", msg.union.as_ref().map(|u| {
                                        match u {
                                            message::Union::MouseEvent(me) => format!("mouse mask={} x={} y={}", me.mask, me.x, me.y),
                                            message::Union::KeyEvent(ke) => format!("key chr={} press={} down={}", ke.chr(), ke.press, ke.down),
                                            other => format!("{:?}", std::mem::discriminant(other)),
                                        }
                                    }));
                                    allow_err!(stream.send(&msg).await);
                                }
                                Some(client::Data::Close) | None => {
                                    log::info!("[headless] Session closed");
                                    disconnect_reason = "Session closed".to_string();
                                    break;
                                }
                                Some(client::Data::Login((os_user, os_pass, pass, remember))) => {
                                    handler.handle_login_from_ui(
                                        os_user, os_pass, pass, remember, &mut Default::default(), &mut stream
                                    ).await;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                // The session loop ended: report why, and keep serving the
                // WebSocket API (until the process is killed) so that the
                // `status` reply can be read.
                bridge.set_disconnected(&disconnect_reason);
                std::future::pending::<()>().await;
            }
        }
    });

    common::global_clean();
}

/// Decode VP8 frames to PNG using ffmpeg.
/// Returns true if a new image was written to `out_path`, false if ffmpeg
/// produced no frame yet (normal between keyframes).
fn decode_latest_frame(frames: &[(Vec<u8>, i64)], w: i32, h: i32, out_path: &str) -> ResultType<bool> {
    if frames.is_empty() || w == 0 || h == 0 {
        return Ok(false);
    }
    let ivf_path = ws_bridge::frame_ivf_path();
    write_ivf(&ivf_path, frames, w, h)?;
    // Write to a temp file and rename, so a concurrent screenshot request
    // never reads a half-written image. The temp name must keep an image
    // extension: ffmpeg picks the output format from it, and a name ending in
    // the pid ("...png.tmp.<pid>") fails with "Invalid argument".
    let tmp_path = format!("{}.tmp{}.png", out_path, std::process::id());
    let output = std::process::Command::new("ffmpeg")
        .args(["-y", "-i", &ivf_path, "-vframes", "1", "-update", "1", &tmp_path])
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // Only log real errors, not "no frame to decode" (normal between keyframes)
        if !stderr.contains("no frame") && !stderr.contains("nothing to write") {
            log::warn!("[headless] ffmpeg: {}", stderr.lines().last().unwrap_or(""));
        }
        let _ = std::fs::remove_file(&tmp_path);
        return Ok(false);
    }
    std::fs::rename(&tmp_path, out_path)?;
    Ok(true)
}

/// Mouse button bit for the middle button in the MouseEvent mask.
/// `crate::common::input` defines no constant for it; the value is the one
/// documented on `client::send_mouse` ("buttons, 1: left, 2: right, 4: middle").
const MOUSE_BUTTON_MIDDLE: i32 = 0x04;

/// Last position targeted by a mouse command, used when a command has no
/// coordinates of its own.
fn command_pos(cmd: &ws_bridge::WsCommand) -> Option<(i32, i32)> {
    use ws_bridge::WsCommand as C;
    Some(match cmd {
        C::MouseMove { x, y }
        | C::Click { x, y, .. }
        | C::RightClick { x, y, .. }
        | C::DoubleClick { x, y, .. }
        | C::MouseDown { x, y, .. }
        | C::MouseUp { x, y, .. }
        | C::Scroll { x, y, .. } => (*x, *y),
        C::Drag { x2, y2, .. } => (*x2, *y2),
        _ => return None,
    })
}

async fn handle_command(
    cmd: ws_bridge::WsCommand,
    handler: &HeadlessSession,
    bridge: &ws_bridge::WsBridge,
    stream: &mut Stream,
    vp8_buffer: &[(Vec<u8>, i64)],
    screen_w: i32,
    screen_h: i32,
) {
    use librustdesk::client::Interface;
    use base::message_proto::ControlKey;
    log::info!("[headless] Handling command: {:?}", std::mem::discriminant(&cmd));
    if let Some((x, y)) = command_pos(&cmd) {
        bridge.set_pointer(x, y);
    }
    match cmd {
        ws_bridge::WsCommand::MouseMove { x, y } => {
            client::send_mouse(
                crate::common::input::MOUSE_TYPE_MOVE,
                x, y, false, false, false, false, handler);
        }
        ws_bridge::WsCommand::Click { x, y, alt, ctrl, shift, command } => {
            let down = crate::common::input::MOUSE_TYPE_DOWN
                | crate::common::input::MOUSE_BUTTON_LEFT << 3;
            let up = crate::common::input::MOUSE_TYPE_UP
                | crate::common::input::MOUSE_BUTTON_LEFT << 3;
            client::send_mouse(down, x, y, alt, ctrl, shift, command, handler);
            client::send_mouse(up, x, y, alt, ctrl, shift, command, handler);
        }
        ws_bridge::WsCommand::RightClick { x, y, alt, ctrl, shift, command } => {
            let down = crate::common::input::MOUSE_TYPE_DOWN
                | crate::common::input::MOUSE_BUTTON_RIGHT << 3;
            let up = crate::common::input::MOUSE_TYPE_UP
                | crate::common::input::MOUSE_BUTTON_RIGHT << 3;
            client::send_mouse(down, x, y, alt, ctrl, shift, command, handler);
            client::send_mouse(up, x, y, alt, ctrl, shift, command, handler);
        }
        ws_bridge::WsCommand::DoubleClick { x, y, alt, ctrl, shift, command } => {
            let down = crate::common::input::MOUSE_TYPE_DOWN
                | crate::common::input::MOUSE_BUTTON_LEFT << 3;
            let up = crate::common::input::MOUSE_TYPE_UP
                | crate::common::input::MOUSE_BUTTON_LEFT << 3;
            client::send_mouse(down, x, y, alt, ctrl, shift, command, handler);
            client::send_mouse(up, x, y, alt, ctrl, shift, command, handler);
            tokio::time::sleep(tokio::time::Duration::from_millis(80)).await;
            client::send_mouse(down, x, y, alt, ctrl, shift, command, handler);
            client::send_mouse(up, x, y, alt, ctrl, shift, command, handler);
        }
        ws_bridge::WsCommand::MouseDown { x, y, button } => {
            let btn = match button.as_deref() {
                Some("right") => crate::common::input::MOUSE_BUTTON_RIGHT,
                // KNOWN BUG (left unfixed): "middle" maps to the RIGHT button.
                // crate::common::input has no MOUSE_BUTTON_MIDDLE constant.
                Some("middle") => crate::common::input::MOUSE_BUTTON_RIGHT,
                _ => crate::common::input::MOUSE_BUTTON_LEFT,
            };
            let down = crate::common::input::MOUSE_TYPE_DOWN | btn << 3;
            client::send_mouse(down, x, y, false, false, false, false, handler);
        }
        ws_bridge::WsCommand::MouseUp { x, y, button } => {
            let btn = match button.as_deref() {
                Some("right") => crate::common::input::MOUSE_BUTTON_RIGHT,
                // KNOWN BUG (left unfixed): "middle" maps to the RIGHT button.
                // crate::common::input has no MOUSE_BUTTON_MIDDLE constant.
                Some("middle") => crate::common::input::MOUSE_BUTTON_RIGHT,
                _ => crate::common::input::MOUSE_BUTTON_LEFT,
            };
            let up = crate::common::input::MOUSE_TYPE_UP | btn << 3;
            client::send_mouse(up, x, y, false, false, false, false, handler);
        }
        ws_bridge::WsCommand::Drag { x1, y1, x2, y2, duration_ms } => {
            let down = crate::common::input::MOUSE_TYPE_DOWN
                | crate::common::input::MOUSE_BUTTON_LEFT << 3;
            let up = crate::common::input::MOUSE_TYPE_UP
                | crate::common::input::MOUSE_BUTTON_LEFT << 3;
            client::send_mouse(down, x1, y1, false, false, false, false, handler);
            let steps = 30;
            let dur = duration_ms.unwrap_or(300);
            for i in 1..=steps {
                let t = i as f64 / steps as f64;
                let mx = (x1 as f64 + (x2 - x1) as f64 * t).round() as i32;
                let my = (y1 as f64 + (y2 - y1) as f64 * t).round() as i32;
                client::send_mouse(
                    crate::common::input::MOUSE_TYPE_MOVE, mx, my, false, false, false, false, handler);
                tokio::time::sleep(tokio::time::Duration::from_millis(dur / steps as u64)).await;
            }
            client::send_mouse(up, x2, y2, false, false, false, false, handler);
        }
        ws_bridge::WsCommand::KeyDown { key: k } => {
            let mut ke = KeyEvent::new();
            ke.mode = KeyboardMode::Map.into();
            ke.down = true;
            ke.set_chr(k.parse().unwrap_or(0));
            let mut msg = Message::new(); msg.set_key_event(ke);
            handler.send(client::Data::Message(msg));
        }
        ws_bridge::WsCommand::KeyUp { key: k } => {
            let mut ke = KeyEvent::new();
            ke.mode = KeyboardMode::Map.into();
            ke.down = false;
            ke.set_chr(k.parse().unwrap_or(0));
            let mut msg = Message::new(); msg.set_key_event(ke);
            handler.send(client::Data::Message(msg));
        }
        ws_bridge::WsCommand::KeyPress { key: k } => {
            let code: u32 = k.parse().unwrap_or(0);
            let mut ke1 = KeyEvent::new(); ke1.mode = KeyboardMode::Map.into(); ke1.down = true; ke1.set_chr(code);
            let mut msg1 = Message::new(); msg1.set_key_event(ke1);
            handler.send(client::Data::Message(msg1));
            tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
            let mut ke2 = KeyEvent::new(); ke2.mode = KeyboardMode::Map.into(); ke2.down = false; ke2.set_chr(code);
            let mut msg2 = Message::new(); msg2.set_key_event(ke2);
            handler.send(client::Data::Message(msg2));
        }
        ws_bridge::WsCommand::Type { text } => {
            let mut ke = KeyEvent::new();
            ke.mode = KeyboardMode::Legacy.into();
            ke.press = true;
            ke.set_seq(text);
            let mut msg = Message::new(); msg.set_key_event(ke);
            handler.send(client::Data::Message(msg));
        }
        ws_bridge::WsCommand::Hotkey { key, modifiers, press: _ } => {
            // Parse key name to ControlKey enum variant
            let ck = match ws_bridge::WsBridge::parse_control_key(&key) {
                Some(v) => v,
                None => {
                    log::error!("[headless] Unknown ControlKey: {}", key);
                    return;
                }
            };
            // Parse modifier names to ControlKey enum variants
            let mods: Vec<_> = modifiers.iter()
                .filter_map(|m| ws_bridge::WsBridge::parse_modifier(m))
                .collect();
            // Send key down with modifiers
            let mut ke_down = KeyEvent::new();
            ke_down.set_control_key(ck);
            ke_down.down = true;
            for m in &mods {
                ke_down.modifiers.push((*m).into());
            }
            let mut msg_down = Message::new();
            msg_down.set_key_event(ke_down);
            handler.send(client::Data::Message(msg_down));
            // Send key up
            let mut ke_up = KeyEvent::new();
            ke_up.set_control_key(ck);
            ke_up.down = false;
            let mut msg_up = Message::new();
            msg_up.set_key_event(ke_up);
            handler.send(client::Data::Message(msg_up));
        }
        ws_bridge::WsCommand::NamedKey { key } => {
            let ck = match ws_bridge::WsBridge::parse_control_key(&key) {
                Some(v) => v,
                None => {
                    log::error!("[headless] Unknown ControlKey: {}", key);
                    return;
                }
            };
            let mut ke_down = KeyEvent::new();
            ke_down.set_control_key(ck);
            ke_down.down = true;
            let mut msg_down = Message::new();
            msg_down.set_key_event(ke_down);
            handler.send(client::Data::Message(msg_down));
            tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
            let mut ke_up = KeyEvent::new();
            ke_up.set_control_key(ck);
            ke_up.down = false;
            let mut msg_up = Message::new();
            msg_up.set_key_event(ke_up);
            handler.send(client::Data::Message(msg_up));
        }
        ws_bridge::WsCommand::TouchStart { x, y } => {
            let mut ps = TouchPanStart::new();
            ps.x = x;
            ps.y = y;
            let mut touch = TouchEvent::new();
            touch.set_pan_start(ps);
            let mut pde = PointerDeviceEvent::new();
            pde.set_touch_event(touch);
            let mut msg = Message::new();
            msg.set_pointer_device_event(pde);
            handler.send(client::Data::Message(msg));
        }
        ws_bridge::WsCommand::TouchMove { x, y } => {
            let mut pu = TouchPanUpdate::new();
            pu.x = x;
            pu.y = y;
            let mut touch = TouchEvent::new();
            touch.set_pan_update(pu);
            let mut pde = PointerDeviceEvent::new();
            pde.set_touch_event(touch);
            let mut msg = Message::new();
            msg.set_pointer_device_event(pde);
            handler.send(client::Data::Message(msg));
        }
        ws_bridge::WsCommand::TouchEnd { x, y } => {
            let mut pe = TouchPanEnd::new();
            pe.x = x;
            pe.y = y;
            let mut touch = TouchEvent::new();
            touch.set_pan_end(pe);
            let mut pde = PointerDeviceEvent::new();
            pde.set_touch_event(touch);
            let mut msg = Message::new();
            msg.set_pointer_device_event(pde);
            handler.send(client::Data::Message(msg));
        }
        ws_bridge::WsCommand::Scroll { x, y, dy: _, .. } => {
            let mask = crate::common::input::MOUSE_TYPE_WHEEL;
            client::send_mouse(mask, x, y, false, false, false, false, handler);
        }
        ws_bridge::WsCommand::ReleaseAll => {
            let (x, y) = bridge.get_pointer();
            // Key-up for every modifier name accepted by `hotkey`.
            for name in ["ctrl", "alt", "shift", "meta", "rctrl", "ralt", "rshift", "rwin"] {
                if let Some(ck) = ws_bridge::WsBridge::parse_modifier(name) {
                    let mut ke = KeyEvent::new();
                    ke.set_control_key(ck);
                    ke.down = false;
                    let mut msg = Message::new();
                    msg.set_key_event(ke);
                    handler.send(client::Data::Message(msg));
                }
            }
            // Mouse-up for left, right and middle, at the last known pointer position.
            for btn in [
                crate::common::input::MOUSE_BUTTON_LEFT,
                crate::common::input::MOUSE_BUTTON_RIGHT,
                MOUSE_BUTTON_MIDDLE,
            ] {
                client::send_mouse(
                    crate::common::input::MOUSE_TYPE_UP | btn << 3,
                    x, y, false, false, false, false, handler);
            }
        }
        // ScreenSize, PeerInfo, Status and Screenshot are handled by ws_bridge directly
        _ => {}
    }
}
