//! JSON-RPC 2.0 WebSocket server for the NexusDM daemon.
//!
//! - Listens on `127.0.0.1` and verifies the token in constant time
//!   (`subtle::ConstantTimeEq`). The token is accepted through the
//!   `Authorization: Bearer` header, `x-nexusdm-token`, or a `token` query value.
//! - Never logs the token or the request URL.
//! - Handles requests (single or batch) and emits `task.event`
//!   notifications (~10-15 Hz) to every connected client.

use crate::daemon::Daemon;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http;
use tokio_tungstenite::tungstenite::Message;

pub const JSONRPC: &str = "2.0";

#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new(-32700, message)
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(-32600, message)
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(-32601, format!("método RPC no encontrado: {method}"))
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(-32603, message)
    }

    pub fn task_not_found(id: &str) -> Self {
        Self::new(-32004, format!("tarea no encontrada: {id}"))
    }

    pub fn to_json(&self) -> Value {
        let mut error = json!({"code": self.code, "message": self.message});
        if let Some(data) = &self.data {
            error["data"] = data.clone();
        }
        error
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {}", self.message, self.code, self.code)
    }
}

impl std::error::Error for RpcError {}

/// Constant-time token comparison.
pub fn token_matches(expected: &str, provided: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    bool::from(expected.as_bytes().ct_eq(provided.as_bytes()))
}

pub fn success_response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": JSONRPC, "id": id, "result": result})
}

pub fn error_response(id: Value, error: &RpcError) -> Value {
    json!({"jsonrpc": JSONRPC, "id": id, "error": error.to_json()})
}

fn extract_token(request: &Request) -> Option<String> {
    if let Some(value) = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
    {
        let trimmed = value.trim();
        if trimmed.len() > 7 && trimmed[..7].eq_ignore_ascii_case("bearer ") {
            return Some(trimmed[7..].trim().to_string());
        }
    }
    if let Some(value) = request
        .headers()
        .get("x-nexusdm-token")
        .and_then(|value| value.to_str().ok())
    {
        return Some(value.trim().to_string());
    }
    if let Some(query) = request.uri().query() {
        for pair in query.split('&') {
            if let Some((key, value)) = pair.split_once('=') {
                if key == "token" {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn unauthorized() -> ErrorResponse {
    http::Response::builder()
        .status(http::StatusCode::UNAUTHORIZED)
        .body(Some("Unauthorized".to_string()))
        .unwrap_or_else(|_| http::Response::new(Some("Unauthorized".to_string())))
}

/// Accepts TCP connections and serves WebSocket JSON-RPC until `shutdown`.
pub async fn serve(
    listener: TcpListener,
    token: Arc<String>,
    daemon: Arc<Daemon>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((stream, addr)) => {
                        let token = Arc::clone(&token);
                        let daemon = Arc::clone(&daemon);
                        tokio::spawn(async move {
                            if let Err(err) = handle_connection(stream, addr, token, daemon).await {
                                eprintln!("nexusdm rpc: conexión {} terminada: {}", addr.ip(), err);
                            }
                        });
                    }
                    Err(err) => {
                        eprintln!("nexusdm rpc: error aceptando conexión: {err}");
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
}

async fn handle_connection(
    stream: TcpStream,
    _addr: SocketAddr,
    token: Arc<String>,
    daemon: Arc<Daemon>,
) -> Result<(), String> {
    let auth_token = Arc::clone(&token);
    let ws = accept_hdr_async(stream, move |request: &Request, response: Response| {
        let provided = extract_token(request).unwrap_or_default();
        if token_matches(&auth_token, &provided) {
            Ok(response)
        } else {
            Err(unauthorized())
        }
    })
    .await
    .map_err(|err| format!("handshake rechazado: {err}"))?;

    let (mut sink, mut stream) = ws.split();
    let mut events = daemon.subscribe_events();

    loop {
        tokio::select! {
            biased;
            event = events.recv() => {
                match event {
                    Ok(value) => {
                        let text = value.to_string();
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let response = handle_text(&daemon, text.as_str()).await;
                        if let Some(response) = response {
                            if sink
                                .send(Message::Text(response.to_string().into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        let error = error_response(Value::Null, &RpcError::invalid_request("se esperaba texto JSON"));
                        let _ = sink.send(Message::Text(error.to_string().into())).await;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = sink.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) => {
                        let _ = sink.send(Message::Close(None)).await;
                        break;
                    }
                    Some(Ok(Message::Frame(_))) => {}
                    Some(Err(err)) => return Err(format!("error de WebSocket: {err}")),
                    None => break,
                }
            }
        }
    }
    Ok(())
}

/// Parses one JSON text (single object or batch) and returns the response
/// text, or `None` for notifications only.
pub async fn handle_text(daemon: &Arc<Daemon>, text: &str) -> Option<Value> {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => {
            return Some(error_response(
                Value::Null,
                &RpcError::parse_error("JSON inválido"),
            ))
        }
    };
    match value {
        Value::Array(items) => {
            if items.is_empty() {
                return Some(error_response(
                    Value::Null,
                    &RpcError::invalid_request("lote JSON-RPC vacío"),
                ));
            }
            let mut responses = Vec::new();
            for item in items {
                if let Some(response) = handle_request(daemon, item).await {
                    responses.push(response);
                }
            }
            if responses.is_empty() {
                None
            } else {
                Some(Value::Array(responses))
            }
        }
        other => handle_request(daemon, other).await,
    }
}

async fn handle_request(daemon: &Arc<Daemon>, value: Value) -> Option<Value> {
    let Value::Object(object) = value else {
        return Some(error_response(
            Value::Null,
            &RpcError::invalid_request("la petición debe ser un objeto JSON"),
        ));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC) {
        let id = object.get("id").cloned().unwrap_or(Value::Null);
        return Some(error_response(
            id,
            &RpcError::invalid_request("jsonrpc debe ser \"2.0\""),
        ));
    }
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Some(error_response(
            id.unwrap_or(Value::Null),
            &RpcError::invalid_request("falta el campo method"),
        ));
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    let result = daemon.handle_rpc(method, params).await;
    let id = id?;
    let response = match result {
        Ok(value) => success_response(id.clone(), value),
        Err(error) => error_response(id, &error),
    };
    Some(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_comparison_is_exact_and_rejects_empty() {
        assert!(token_matches("abc123", "abc123"));
        assert!(!token_matches("abc123", "abc124"));
        assert!(!token_matches("abc123", "abc1234"));
        assert!(!token_matches("abc123", ""));
        assert!(!token_matches("", ""));
    }

    #[tokio::test]
    async fn parses_requests_batches_and_reports_errors() {
        let bad = handle_text_for_test("{not json").await;
        assert_eq!(bad["error"]["code"], -32700);

        let invalid =
            handle_text_for_test("{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"ping\"}").await;
        assert_eq!(invalid["error"]["code"], -32600);

        let empty = handle_text_for_test("[]").await;
        assert_eq!(empty["error"]["code"], -32600);
    }

    async fn handle_text_for_test(text: &str) -> Value {
        let tmp = tempfile::tempdir().unwrap();
        let config =
            crate::daemon::DaemonConfig::new(tmp.path().join("data"), tmp.path().join("dl"));
        let daemon = Arc::new(crate::daemon::Daemon::new(config).unwrap());
        match handle_text(&daemon, text).await {
            Some(response) => response,
            None => Value::Null,
        }
    }
}
