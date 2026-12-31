//! Small WebSocket JSON-RPC client shared by `ndm` CLI commands and
//! `ndm bridge`. The token travels only in the `Authorization` header and is
//! redacted from every error message.

use crate::paths::RUNTIME_STATE_FILENAME;
use crate::runtime_state;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::fmt;
use std::path::Path;
use std::time::Duration;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http;
use tokio_tungstenite::tungstenite::Message;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub const CALL_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub enum RpcClientError {
    NoDaemon,
    Connect(String),
    Io(String),
    InvalidResponse(String),
    Rpc { code: i64, message: String },
}

impl fmt::Display for RpcClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RpcClientError::NoDaemon => {
                write!(f, "no hay daemon de Nexus Download Manager en ejecución")
            }
            RpcClientError::Connect(detail) => {
                write!(f, "no se pudo conectar con el daemon: {detail}")
            }
            RpcClientError::Io(detail) => {
                write!(f, "error de comunicación con el daemon: {detail}")
            }
            RpcClientError::InvalidResponse(detail) => {
                write!(f, "respuesta inválida del daemon: {detail}")
            }
            RpcClientError::Rpc { code, message } => write!(f, "{message} (código {code})"),
        }
    }
}

impl std::error::Error for RpcClientError {}

#[derive(Clone, PartialEq, Eq)]
pub struct RpcEndpoint {
    pub host: String,
    pub port: u16,
    pub token: String,
}

impl fmt::Debug for RpcEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcEndpoint")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl RpcEndpoint {
    /// Discovers the running daemon from `<data_dir>/runtime_state.json`.
    pub fn discover(data_dir: &Path) -> Option<Self> {
        let state = runtime_state::read_state(&data_dir.join(RUNTIME_STATE_FILENAME))
            .ok()
            .flatten()?;
        Some(Self {
            host: state.host,
            port: state.port,
            token: state.token,
        })
    }

    pub fn for_test(port: u16, token: impl Into<String>) -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port,
            token: token.into(),
        }
    }

    fn ws_address(&self) -> String {
        format!("ws://{}:{}/", self.host, self.port)
    }
}

/// Connected WebSocket to the daemon (used by long-lived clients such as the
/// GUI, which need notifications as well as responses).
pub type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Opens an authenticated WebSocket connection to the daemon.
pub async fn connect(endpoint: &RpcEndpoint) -> Result<WsStream, RpcClientError> {
    let uri: http::Uri = endpoint
        .ws_address()
        .parse()
        .map_err(|_| RpcClientError::Connect("dirección WebSocket inválida".to_string()))?;
    let mut request = uri
        .into_client_request()
        .map_err(|_| RpcClientError::Connect("petición WebSocket inválida".to_string()))?;
    let auth = http::HeaderValue::from_str(&format!("Bearer {}", endpoint.token))
        .map_err(|_| RpcClientError::Connect("token inválido".to_string()))?;
    request.headers_mut().insert("authorization", auth);
    let connect = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(request));
    match connect.await {
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(_)) => Err(RpcClientError::Connect(format!(
            "{}:{} no responde o rechazó el token",
            endpoint.host, endpoint.port
        ))),
        Err(_) => Err(RpcClientError::Connect(
            "tiempo de conexión agotado".to_string(),
        )),
    }
}

/// Calls one JSON-RPC method over a new WebSocket connection.
pub async fn call_async(
    endpoint: &RpcEndpoint,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, RpcClientError> {
    let mut ws = connect(endpoint).await?;

    let request_id = 1u64;
    let payload = json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "method": method,
        "params": params,
    });
    ws.send(Message::Text(payload.to_string().into()))
        .await
        .map_err(|err| RpcClientError::Io(err.to_string()))?;

    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            let _ = ws.close(None).await;
            return Err(RpcClientError::Io("tiempo de espera agotado".to_string()));
        }
        let next = tokio::time::timeout(remaining, ws.next()).await;
        let message = match next {
            Ok(Some(Ok(message))) => message,
            Ok(Some(Err(err))) => return Err(RpcClientError::Io(err.to_string())),
            Ok(None) => {
                return Err(RpcClientError::Io(
                    "el daemon cerró la conexión".to_string(),
                ))
            }
            Err(_) => return Err(RpcClientError::Io("tiempo de espera agotado".to_string())),
        };
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str())
                    .map_err(|_| RpcClientError::InvalidResponse("JSON inválido".to_string()))?;
                if value.get("id").and_then(Value::as_u64) != Some(request_id) {
                    // Notification (e.g. task.event): keep waiting.
                    continue;
                }
                if let Some(error) = value.get("error") {
                    let code = error.get("code").and_then(Value::as_i64).unwrap_or(-1);
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("error RPC")
                        .to_string();
                    let _ = ws.close(None).await;
                    return Err(RpcClientError::Rpc { code, message });
                }
                let result = value.get("result").cloned().unwrap_or(Value::Null);
                let _ = ws.close(None).await;
                return Ok(result);
            }
            Message::Ping(payload) => {
                let _ = ws.send(Message::Pong(payload)).await;
            }
            Message::Close(_) => {
                return Err(RpcClientError::Io(
                    "el daemon cerró la conexión".to_string(),
                ))
            }
            _ => {}
        }
    }
}

/// Blocking wrapper for CLI commands and `ndm bridge`.
pub fn call_blocking(
    endpoint: &RpcEndpoint,
    method: &str,
    params: Value,
) -> Result<Value, RpcClientError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| RpcClientError::Io(err.to_string()))?;
    runtime.block_on(call_async(endpoint, method, params, CALL_TIMEOUT))
}
