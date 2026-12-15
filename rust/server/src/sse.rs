//! Loopback compatibility transport for clients using the original /sse endpoint.
use crate::Server;
use axum::{
    Router,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use rmcp::ServiceExt;
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::mpsc,
};
use uuid::Uuid;

#[derive(Clone)]
struct Sessions {
    writers: Arc<Mutex<HashMap<Uuid, mpsc::Sender<String>>>>,
    port: u16,
}
impl Sessions {
    fn accepts(&self, headers: &HeaderMap) -> bool {
        accepts(self.port, headers)
    }
}
fn accepts(port: u16, headers: &HeaderMap) -> bool {
    if headers.get_all("host").iter().count() != 1 || headers.get_all("origin").iter().count() > 1 {
        return false;
    }
    let valid = [format!("127.0.0.1:{}", port), format!("localhost:{}", port)];
    let host_ok = headers
        .get("host")
        .and_then(|s| s.to_str().ok())
        .is_some_and(|h| valid.iter().any(|v| v == h));
    let origin_ok = headers.get("origin").is_none_or(|o| {
        o.to_str()
            .ok()
            .is_some_and(|o| valid.iter().any(|v| o == format!("http://{v}")))
    });
    host_ok && origin_ok
}
struct Lease(Uuid, Sessions);
impl Drop for Lease {
    fn drop(&mut self) {
        self.1
            .writers
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&self.0);
    }
}

async fn stream(State(state): State<Sessions>, headers: HeaderMap) -> Response {
    if !state.accepts(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let id = Uuid::new_v4();
    let (tx, mut rx) = mpsc::channel::<String>(8);
    {
        let mut active = state
            .writers
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if active.len() >= 64 {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        active.insert(id, tx);
    }
    let lease = Lease(id, state);
    let (service, network) = tokio::io::duplex(65536);
    let (read, mut write) = tokio::io::split(network);
    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if write.write_all(msg.as_bytes()).await.is_err()
                || write.write_all(b"\n").await.is_err()
            {
                break;
            }
        }
    });
    tokio::spawn(async move {
        if let Ok(handler) = Server::new() {
            if let Ok(service) = handler.serve(service).await {
                let _ = service.waiting().await;
            }
        }
    });
    let body = async_stream::stream! {
        let _lease=lease;
        yield Ok::<_,Infallible>(Event::default().event("endpoint").data(format!("/messages/?session_id={id}")));
        let mut lines=BufReader::new(read).lines();
        while let Ok(Some(line))=lines.next_line().await{
            yield Ok(Event::default().event("message").data(line));
        }
    };
    Sse::new(body)
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn message(
    State(state): State<Sessions>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: String,
) -> StatusCode {
    if !state.accepts(&headers) {
        return StatusCode::FORBIDDEN;
    }
    let Some(id) = query
        .get("session_id")
        .and_then(|v| Uuid::parse_str(v).ok())
    else {
        return StatusCode::BAD_REQUEST;
    };
    let Some(writer) = state
        .writers
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(&id)
        .cloned()
    else {
        return StatusCode::NOT_FOUND;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    match writer.try_send(value.to_string()) {
        Ok(()) => StatusCode::ACCEPTED,
        Err(mpsc::error::TrySendError::Full(_)) => StatusCode::TOO_MANY_REQUESTS,
        Err(_) => StatusCode::GONE,
    }
}

pub async fn run(port: u16) -> std::io::Result<()> {
    Server::new()?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let state = Sessions {
        writers: Default::default(),
        port: listener.local_addr()?.port(),
    };
    let app = Router::new()
        .route("/sse", get(stream))
        .route("/messages/", post(message))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .with_state(state);
    axum::serve(listener, app).await
}

async fn bounded_request(
    State(port): State<u16>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let headers = request.headers();
    if !accepts(port, headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.method() != axum::http::Method::POST {
        return next.run(request).await;
    }
    const LIMIT: usize = 16 * 1024 * 1024;
    if request
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|n| n.parse::<u64>().ok())
        .is_some_and(|n| n > LIMIT as u64)
    {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let (parts, body) = request.into_parts();
    match axum::body::to_bytes(body, LIMIT).await {
        Ok(bytes) => {
            next.run(axum::extract::Request::from_parts(parts, bytes.into()))
                .await
        }
        Err(_) => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    }
}

pub async fn run_streamable(port: u16) -> std::io::Result<()> {
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    };

    Server::new()?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let port = listener.local_addr()?.port();
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts(["127.0.0.1", "localhost"])
        .with_allowed_origins([
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ]);
    let service = StreamableHttpService::new(
        Server::new,
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let app = Router::new()
        .route_service("/mcp", service)
        .layer(axum::middleware::from_fn_with_state(port, bounded_request));
    axum::serve(listener, app).await
}

#[test]
fn duplicate_authority_headers_are_rejected() {
    let mut headers = HeaderMap::new();
    headers.insert("host", "localhost:9999".parse().unwrap());
    headers.insert("origin", "http://localhost:9999".parse().unwrap());
    assert!(accepts(9999, &headers));
    for key in ["host", "origin"] {
        let mut dup = headers.clone();
        dup.append(key, headers[key].clone());
        assert!(!accepts(9999, &dup));
    }
}
