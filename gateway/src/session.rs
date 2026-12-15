//! Session record: what the API shows for one client process.

use std::time::Instant;

use serde_json::{json, Value};

use crate::lease::{Expiry, Lease};

/// Connection state as exposed by the API. Same vocabulary as the client's `status` reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    AwaitingAccept,
    Connected,
    Disconnected,
}

impl ConnState {
    pub fn from_client(s: &str) -> Option<Self> {
        Some(match s {
            "connecting" => ConnState::Connecting,
            "awaiting_accept" => ConnState::AwaitingAccept,
            "connected" => ConnState::Connected,
            "disconnected" => ConnState::Disconnected,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ConnState::Connecting => "connecting",
            ConnState::AwaitingAccept => "awaiting_accept",
            ConnState::Connected => "connected",
            ConnState::Disconnected => "disconnected",
        }
    }
}

/// Mutable facts about one session. Guarded by the session's mutex.
pub struct SessionInfo {
    pub id: String,
    pub target_id: String,
    /// `host:port`, or empty: the client was started without a server argument and uses
    /// RustDesk's public server (what a stock RustDesk client does with no custom server).
    pub server: String,
    /// The server key this session was started with. A device-level setting, so it may be shown;
    /// `None` for sessions adopted after a gateway restart (and when no key was given).
    pub key: Option<String>,
    /// The device-store entry this session was started from (a name, never a password); `None`
    /// for sessions opened with `target_id` or adopted after a gateway restart.
    pub device: Option<String>,
    pub pid: Option<u32>,
    pub created_ms: u64,
    pub state: ConnState,
    /// The client's latest `status` reply, verbatim. `None` until the first successful poll.
    pub last_status: Option<Value>,
    /// Why the last status poll failed (client WebSocket not reachable yet, timeout, ...).
    pub status_error: Option<String>,
    pub disconnect_reason: Option<String>,
    pub disconnected_ms: Option<u64>,
    /// The `type` of the last input command the client accepted.
    pub last_action: Option<String>,
    pub last_action_ms: Option<u64>,
    pub expired: Option<Expiry>,
    pub lease: Lease,
}

impl SessionInfo {
    /// JSON view for the API. Contains no secrets: the password is not stored in the record, not
    /// even for a device-store session (the record keeps the device's name only).
    pub fn view(&self, now: Instant) -> Value {
        json!({
            "id": self.id,
            "target_id": self.target_id,
            "server": self.server,
            "key": self.key,
            "device": self.device,
            "pid": self.pid,
            "created_at": crate::timeutil::rfc3339_ms(self.created_ms),
            "state": self.state.as_str(),
            "status": self.last_status,
            "status_error": self.status_error,
            "disconnect_reason": self.disconnect_reason,
            "disconnected_at": self.disconnected_ms.map(crate::timeutil::rfc3339_ms),
            "last_action": self.last_action,
            "last_action_at": self.last_action_ms.map(crate::timeutil::rfc3339_ms),
            "expired": self.expired.map(Expiry::as_str),
            "idle_expires_in_s": self.lease.idle_remaining_s(now),
            "hard_expires_in_s": self.lease.hard_remaining_s(now),
        })
    }
}
