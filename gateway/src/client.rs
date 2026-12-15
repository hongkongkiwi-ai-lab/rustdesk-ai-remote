//! WebSocket client side towards one headless client process (loopback only).

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Error as WsError;

/// Why a request did not get a reply. Requests are never retried: a failed call is reported.
#[derive(Debug)]
pub enum ClientError {
    /// The client process has exited.
    NotRunning,
    /// No reply within the call's timeout. The socket is dropped afterwards so a late reply is discarded.
    Timeout,
    /// The socket closed or the client WebSocket is not reachable.
    Transport(String),
    /// The client replied with something that is not a JSON text message.
    BadReply(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::NotRunning => write!(f, "client process is not running"),
            ClientError::Timeout => write!(f, "client did not reply in time"),
            ClientError::Transport(m) => write!(f, "client connection failed: {m}"),
            ClientError::BadReply(m) => write!(f, "client sent an unreadable reply: {m}"),
        }
    }
}

pub type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Connect to the client's WebSocket API.
pub async fn connect(ws_port: u16, timeout: Duration) -> Result<Ws, ClientError> {
    let url = format!("ws://127.0.0.1:{ws_port}").into_client_request().map_err(|e| ClientError::Transport(e.to_string()))?;
    match tokio::time::timeout(timeout, tokio_tungstenite::connect_async(url)).await {
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(e)) => Err(ClientError::Transport(e.to_string())),
        Err(_) => Err(ClientError::Timeout),
    }
}

/// Send one JSON request and wait for the next complete JSON text reply.
/// On any error the caller must drop the socket (the request is not repeated on a new one).
pub async fn request(ws: &mut Ws, value: &Value, timeout: Duration) -> Result<Value, ClientError> {
    let text = value.to_string();
    let io = async {
        ws.send(Message::text(text)).await?;
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(t))) => return Ok(t.to_string()),
                Some(Ok(Message::Ping(p))) => ws.send(Message::Pong(p)).await?,
                Some(Ok(Message::Close(_))) => {
                    return Err(WsError::ConnectionClosed);
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e),
                None => return Err(WsError::ConnectionClosed),
            }
        }
    };
    match tokio::time::timeout(timeout, io).await {
        Ok(Ok(text)) => serde_json::from_str(&text).map_err(|e| ClientError::BadReply(format!("{e} ({} bytes)", text.len()))),
        Ok(Err(e)) => Err(ClientError::Transport(e.to_string())),
        Err(_) => Err(ClientError::Timeout),
    }
}
