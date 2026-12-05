//! **A small client of this daemon's own chassis door**, for the CLI verbs
//! that act THROUGH the running daemon instead of writing its store
//! (`threads local-threads --to-claude`): open the WebSocket, prove the door
//! key against the daemon's challenge (and check the daemon's proof back), send
//! a request and wait for its response.

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};

// ── the door ─────────────────────────────────────────────────────────────

/// Where the daemon's chassis door is, and the shared secret if it asks.
#[derive(Debug, Clone)]
pub struct Door {
    pub url: String,
    pub secret: Option<String>,
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next_frame(ws: &mut Ws) -> std::result::Result<Value, String> {
    use tokio_tungstenite::tungstenite::Message;
    loop {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(20), ws.next())
            .await
            .map_err(|_| "the daemon sent nothing for 20 s".to_string())?
            .ok_or_else(|| "the daemon closed the connection".to_string())?
            .map_err(|e| e.to_string())?;
        if let Message::Text(t) = msg {
            return serde_json::from_str(&t).map_err(|e| e.to_string());
        }
    }
}

/// One open connection to the daemon's door.
pub struct Link {
    ws: Ws,
    n: usize,
}

impl Link {
    pub async fn open(door: &Door) -> std::result::Result<Self, String> {
        use tokio_tungstenite::tungstenite::Message;
        let (mut ws, _) = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio_tungstenite::connect_async(door.url.as_str()),
        )
        .await
        .map_err(|_| "the connection attempt timed out after 10 s".to_string())?
        .map_err(|e| e.to_string())?;
        let welcome = next_frame(&mut ws).await?;
        // **THE DOOR KEY IS PROVED, NEVER SENT** (`shapewire::door`), and the
        // daemon must prove it back before any request goes out.
        let at = shapewire::door::listener_of(&door.url);
        let answer = shapewire::door::respond(&welcome, door.secret.as_deref()).map_err(|e| e.explain(at))?;
        if let Some(answer) = answer {
            ws.send(Message::Text(answer.auth_frame(json!({})).to_string()))
                .await
                .map_err(|e| e.to_string())?;
            let ack = next_frame(&mut ws).await?;
            answer.check_ack(&ack).map_err(|e| e.explain(at))?;
        }
        Ok(Self { ws, n: 0 })
    }

    /// Send one request and wait for its response; `Ok(payload)` on success,
    /// `Err(the daemon's error)` on a refusal.
    pub async fn call(&mut self, method: &str, params: Value) -> std::result::Result<std::result::Result<Value, String>, String> {
        use tokio_tungstenite::tungstenite::Message;
        self.n += 1;
        let id = format!("cli-{}", self.n);
        self.ws
            .send(Message::Text(
                json!({"type": "request", "id": id, "method": method, "params": params}).to_string(),
            ))
            .await
            .map_err(|e| e.to_string())?;
        let outcome = loop {
            let f = next_frame(&mut self.ws).await?;
            if f.get("type").and_then(Value::as_str) == Some("response")
                && f.get("correlate").and_then(Value::as_str) == Some(id.as_str())
            {
                break f.get("outcome").cloned().unwrap_or(Value::Null);
            }
        };
        if outcome.get("type").and_then(Value::as_str) == Some("success") {
            Ok(Ok(outcome.get("payload").cloned().unwrap_or(Value::Null)))
        } else {
            Ok(Err(outcome
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_string()))
        }
    }

    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}
