//! HTTP and WebSocket endpoints (docs/gateway.md).
//!
//! | Route | Purpose |
//! | --- | --- |
//! | `GET /v1/health` | service version and durable head |
//! | `GET /v1/snapshot` | scene view at the durable head |
//! | `GET /v1/checkpoint` | complete reducer state at the durable head |
//! | `GET /v1/events?after=N&limit=M` | committed events after `N`, paged |
//! | `POST /v1/commands` | operator command; bearer token; ack after commit |
//! | `GET /v1/stream?after=N` | WebSocket: ordered committed events after `N` |
//!
//! A request with an `Origin` header outside the allowed list is refused
//! before any handler runs, including the WebSocket upgrade.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use verimap_domain::{Command, CommandError, EVENT_SCHEMA_VERSION};
use verimap_protocol::U64String;
use verimap_protocol::gateway::{
    CommandAckDto, EventsPageDto, GATEWAY_API_VERSION, GatewayErrorDto, HealthDto,
    OperatorCommandDto, SnapshotDto, StreamFrameDto, hash_hex,
};
use verimap_protocol::journal::CommittedEventDto;
use verimap_protocol::replica::CheckpointDto;
use verimap_protocol::scene::{AnnotationDto, ChunkDto, EntityDto};
use verimap_protocol::site::SiteDto;

use crate::config::{Config, Limits};
use crate::core::{Core, SubmitError};

/// Largest accepted WebSocket message from a client, in bytes. Clients do
/// not need to send anything; their messages are ignored.
const MAX_CLIENT_MESSAGE_BYTES: usize = 4096;

/// Shared server state: the core behind one lock, the event fan-out, and
/// the access rules. Deliberately not `Debug`: it holds the session token.
pub struct Gateway {
    core: Mutex<Core>,
    events: broadcast::Sender<Arc<str>>,
    token: String,
    origins: Vec<String>,
    limits: Limits,
    clients: AtomicUsize,
}

impl Gateway {
    /// Wraps an opened core with the configured access rules and bounds.
    pub fn new(core: Core, token: String, config: &Config) -> Arc<Self> {
        let (events, _) = broadcast::channel(config.limits.client_queue.max(1));
        Arc::new(Self {
            core: Mutex::new(core),
            events,
            token,
            origins: config.allowed_origins.clone(),
            limits: config.limits,
            clients: AtomicUsize::new(0),
        })
    }

    fn core(&self) -> Result<MutexGuard<'_, Core>, ApiError> {
        self.core.lock().map_err(|_| ApiError::internal())
    }

    fn authorize(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let presented = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        if presented.is_some_and(|t| same_secret(t, &self.token)) {
            return Ok(());
        }
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "commands need the session token printed at startup, as 'Authorization: Bearer <token>'",
        ))
    }
}

/// Compares secrets without stopping at the first differing byte.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A refused request, sent as [`GatewayErrorDto`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal gateway error",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = GatewayErrorDto {
            code: self.code.to_owned(),
            message: self.message,
        };
        (self.status, axum::Json(body)).into_response()
    }
}

fn submit_error(error: SubmitError) -> ApiError {
    let message = error.to_string();
    let (status, code) = match error {
        SubmitError::Rejected(e) => match e {
            CommandError::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
            CommandError::Rejected(_) => (StatusCode::UNPROCESSABLE_ENTITY, "rejected"),
            CommandError::NotFound { .. } | CommandError::ChunkNotFound { .. } => {
                (StatusCode::NOT_FOUND, "not_found")
            }
            CommandError::Deleted { .. } | CommandError::ChunkDeleted { .. } => {
                (StatusCode::GONE, "deleted")
            }
            CommandError::PreconditionFailed { .. }
            | CommandError::ChunkPreconditionFailed { .. } => {
                (StatusCode::CONFLICT, "precondition_failed")
            }
            CommandError::NothingToChange => (StatusCode::CONFLICT, "nothing_to_change"),
            CommandError::JournalFull { .. }
            | CommandError::SequenceExhausted
            | CommandError::IdSpaceExhausted => (StatusCode::INSUFFICIENT_STORAGE, "journal_full"),
        },
        SubmitError::NotSaved(_) => (StatusCode::SERVICE_UNAVAILABLE, "not_saved"),
        SubmitError::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "storage_failed"),
    };
    ApiError::new(status, code, message)
}

fn frame_json(frame: &StreamFrameDto) -> String {
    // Strings and integers only: serialization cannot fail.
    serde_json::to_string(frame).unwrap_or_default()
}

fn parse_after(after: Option<&str>) -> Result<u64, ApiError> {
    after
        .map_or(Some(0), |s| U64String::parse(s).map(|v| v.0))
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_after",
                "after must be a sequence as a decimal string",
            )
        })
}

fn ahead(after: u64, head: u64) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "ahead_of_head",
        format!("after {after} is beyond the durable head {head}; resnapshot"),
    )
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError::internal())?
}

async fn check_origin(State(gw): State<Arc<Gateway>>, request: Request, next: Next) -> Response {
    if let Some(origin) = request.headers().get(header::ORIGIN) {
        let allowed = origin
            .to_str()
            .is_ok_and(|o| gw.origins.iter().any(|a| a == o));
        if !allowed {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "origin_not_allowed",
                "this browser origin is not in the gateway's --allow-origin list",
            )
            .into_response();
        }
    }
    next.run(request).await
}

async fn health(State(gw): State<Arc<Gateway>>) -> Result<axum::Json<HealthDto>, ApiError> {
    blocking(move || {
        let core = gw.core()?;
        let store = core.authority().store();
        Ok(axum::Json(HealthDto {
            status: if core.is_healthy() {
                "ok"
            } else {
                "storage_failed"
            }
            .to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            api: GATEWAY_API_VERSION,
            event_schema: EVENT_SCHEMA_VERSION,
            epoch: store.epoch(),
            sequence: store.last_sequence().into(),
        }))
    })
    .await
}

async fn snapshot(State(gw): State<Arc<Gateway>>) -> Result<axum::Json<SnapshotDto>, ApiError> {
    blocking(move || {
        let core = gw.core()?;
        let store = core.authority().store();
        let now = store.tick();
        Ok(axum::Json(SnapshotDto {
            site: SiteDto::from(store.site()),
            epoch: store.epoch(),
            sequence: store.last_sequence().into(),
            tick: now.into(),
            state_hash: hash_hex(store.state_hash()),
            entities: store
                .entities()
                .map(|(revision, e)| EntityDto::new(e, revision, now))
                .collect(),
            annotations: store
                .annotations()
                .map(|(revision, a)| AnnotationDto::new(a, revision))
                .collect(),
            chunks: store
                .chunks()
                .map(|(revision, c)| ChunkDto::new(c, revision))
                .collect(),
        }))
    })
    .await
}

/// The full reducer state at the durable head, for replica bootstrap.
async fn checkpoint(State(gw): State<Arc<Gateway>>) -> Result<axum::Json<CheckpointDto>, ApiError> {
    blocking(move || {
        let core = gw.core()?;
        Ok(axum::Json(CheckpointDto::new(core.authority().store())))
    })
    .await
}

#[derive(Debug, Deserialize)]
struct EventsQuery {
    after: Option<String>,
    limit: Option<usize>,
}

async fn events(
    State(gw): State<Arc<Gateway>>,
    Query(query): Query<EventsQuery>,
) -> Result<axum::Json<EventsPageDto>, ApiError> {
    let after = parse_after(query.after.as_deref())?;
    let page = gw.limits.page_events;
    let limit = query.limit.unwrap_or(page).clamp(1, page);
    blocking(move || {
        let core = gw.core()?;
        let journal = core.authority().journal();
        let head = core.authority().store().last_sequence();
        if after > head {
            return Err(ahead(after, head));
        }
        // after <= head == journal length, so the index fits.
        let start = usize::try_from(after).map_err(|_| ApiError::internal())?;
        Ok(axum::Json(EventsPageDto {
            events: journal
                .iter()
                .skip(start)
                .take(limit)
                .map(CommittedEventDto::from)
                .collect(),
            head: head.into(),
        }))
    })
    .await
}

async fn commands(
    State(gw): State<Arc<Gateway>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<axum::Json<CommandAckDto>, ApiError> {
    gw.authorize(&headers)?;
    let dto: OperatorCommandDto = serde_json::from_slice(&body)
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "malformed", e.to_string()))?;
    let command = Command::try_from(&dto)
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", e.to_string()))?;
    blocking(move || {
        let mut core = gw.core()?;
        let (event, hash) = core.submit(command).map_err(submit_error)?;
        let event = CommittedEventDto::from(&event);
        // Durable now. Publishing under the lock keeps the fan-out in
        // sequence order. No subscribers is not an error.
        let frame = frame_json(&StreamFrameDto::Event {
            event: event.clone(),
        });
        let _ = gw.events.send(Arc::from(frame));
        Ok(axum::Json(CommandAckDto {
            event,
            state_hash: hash_hex(hash),
        }))
    })
    .await
}

/// A counted WebSocket subscriber; the count drops with it.
struct ClientSlot(Arc<Gateway>);

impl ClientSlot {
    fn acquire(gw: &Arc<Gateway>) -> Result<Self, ApiError> {
        let max = gw.limits.max_clients;
        gw.clients
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < max).then_some(n + 1)
            })
            .map_err(|_| {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "too_many_clients",
                    format!("at most {max} stream subscribers"),
                )
            })?;
        Ok(Self(Arc::clone(gw)))
    }
}

impl Drop for ClientSlot {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug, Deserialize)]
struct StreamQuery {
    after: Option<String>,
}

async fn stream(
    State(gw): State<Arc<Gateway>>,
    Query(query): Query<StreamQuery>,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let after = parse_after(query.after.as_deref())?;
    let slot = ClientSlot::acquire(&gw)?;
    let shared = Arc::clone(&gw);
    // Under the lock: the backlog is (after, head] and the subscription
    // receives every event after head, so nothing is missed or repeated.
    let (frames, receiver) = blocking(move || {
        let core = shared.core()?;
        let head = core.authority().store().last_sequence();
        if after > head {
            return Err(ahead(after, head));
        }
        let backlog = head - after;
        if backlog > u64::try_from(shared.limits.stream_backlog).unwrap_or(u64::MAX) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "backlog_too_large",
                format!(
                    "{backlog} events behind; fetch /v1/snapshot or page /v1/events, then resubscribe"
                ),
            ));
        }
        let start = usize::try_from(after).map_err(|_| ApiError::internal())?;
        let mut frames = VecDeque::new();
        frames.push_back(frame_json(&StreamFrameDto::Hello {
            epoch: core.authority().store().epoch(),
            after: after.into(),
            head: head.into(),
        }));
        frames.extend(core.authority().journal().iter().skip(start).map(|e| {
            frame_json(&StreamFrameDto::Event {
                event: CommittedEventDto::from(e),
            })
        }));
        Ok((frames, shared.events.subscribe()))
    })
    .await?;
    let timeout = Duration::from_millis(gw.limits.send_timeout_ms);
    Ok(upgrade
        .max_message_size(MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| client(socket, slot, frames, receiver, timeout)))
}

async fn send(socket: &mut WebSocket, text: String, timeout: Duration) -> bool {
    tokio::time::timeout(timeout, socket.send(Message::Text(text.into())))
        .await
        .is_ok_and(|sent| sent.is_ok())
}

/// Sends the hello and backlog, then live events, until the client leaves,
/// a send fails or stalls past the timeout, or the client falls more than
/// its queue behind; then it is told to resnapshot and dropped.
async fn client(
    mut socket: WebSocket,
    _slot: ClientSlot,
    mut frames: VecDeque<String>,
    mut receiver: broadcast::Receiver<Arc<str>>,
    timeout: Duration,
) {
    loop {
        let open = if let Some(text) = frames.pop_front() {
            send(&mut socket, text, timeout).await
        } else {
            let next = tokio::select! {
                received = receiver.recv() => StreamInput::Committed(received),
                incoming = socket.recv() => StreamInput::FromClient(matches!(
                    incoming,
                    Some(Ok(Message::Text(_) | Message::Binary(_) | Message::Ping(_) | Message::Pong(_)))
                )),
            };
            match next {
                StreamInput::Committed(Ok(frame)) => {
                    send(&mut socket, frame.as_ref().to_owned(), timeout).await
                }
                // Lagged: the bounded queue overflowed. (Closed cannot
                // happen while this task holds the gateway.)
                StreamInput::Committed(Err(_)) => {
                    let reason = "fell behind the bounded event queue".to_owned();
                    let frame = frame_json(&StreamFrameDto::ResnapshotRequired { reason });
                    send(&mut socket, frame, timeout).await;
                    false
                }
                // Client messages are ignored; a close or error ends it.
                StreamInput::FromClient(open) => open,
            }
        };
        if !open {
            // Flush the close reply queued by tungstenite before dropping the socket.
            let _ = tokio::time::timeout(timeout, futures_util::SinkExt::flush(&mut socket)).await;
            break;
        }
    }
}

enum StreamInput {
    Committed(Result<Arc<str>, broadcast::error::RecvError>),
    FromClient(bool),
}

/// The router with every route, the body bound, and the origin check.
pub fn router(gw: Arc<Gateway>) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/snapshot", get(snapshot))
        .route("/v1/checkpoint", get(checkpoint))
        .route("/v1/events", get(events))
        .route("/v1/commands", post(commands))
        .route("/v1/stream", get(stream))
        .layer(DefaultBodyLimit::max(gw.limits.max_body_bytes))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&gw),
            check_origin,
        ))
        .with_state(gw)
}

/// Serves until `shutdown` completes.
pub async fn serve(
    listener: TcpListener,
    gw: Arc<Gateway>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router(gw))
        .with_graceful_shutdown(shutdown)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::{site, temp_db};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};

    const TOKEN: &str = "test-token";

    struct Server {
        addr: std::net::SocketAddr,
        gw: Arc<Gateway>,
    }

    async fn start(name: &str, limits: Limits) -> Server {
        let mut config = Config::loopback(temp_db(name));
        config.limits = limits;
        let core = Core::open(&config.db, &site(), limits.journal_events).unwrap();
        let gw = Gateway::new(core, TOKEN.into(), &config);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, Arc::clone(&gw), std::future::pending()));
        Server { addr, gw }
    }

    /// Minimal HTTP/1.1 client: one request per connection.
    async fn http(
        server: &Server,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, Value) {
        let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
            server.addr,
            body.len()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(body);
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let text = String::from_utf8(response).unwrap();
        let status = text[9..12].parse().unwrap();
        let body = text.split_once("\r\n\r\n").unwrap().1;
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    async fn get(server: &Server, path: &str) -> (u16, Value) {
        http(server, "GET", path, &[], "").await
    }

    async fn command(server: &Server, body: Value) -> (u16, Value) {
        let auth = format!("Bearer {TOKEN}");
        http(
            server,
            "POST",
            "/v1/commands",
            &[("Authorization", &auth)],
            &body.to_string(),
        )
        .await
    }

    fn marker(label: &str, x: i64) -> Value {
        json!({"type": "add_marker", "label": label, "position": {"x_mm": x, "y_mm": 0, "z_mm": 0}})
    }

    type Ws = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    async fn subscribe(
        server: &Server,
        after: &str,
        origin: Option<&str>,
    ) -> Result<Ws, tungstenite::Error> {
        let url = format!("ws://{}/v1/stream?after={after}", server.addr);
        let mut request = url.into_client_request().unwrap();
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("Origin", origin.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request)
            .await
            .map(|(ws, _)| ws)
    }

    async fn next(ws: &mut Ws) -> Value {
        loop {
            match ws.next().await.unwrap().unwrap() {
                tungstenite::Message::Text(t) => return serde_json::from_str(&t).unwrap(),
                tungstenite::Message::Close(_) => return Value::Null,
                _ => {}
            }
        }
    }

    fn refused_status(result: Result<Ws, tungstenite::Error>) -> u16 {
        match result {
            Err(tungstenite::Error::Http(response)) => response.status().as_u16(),
            Err(other) => panic!("unexpected error {other}"),
            Ok(_) => panic!("subscription accepted"),
        }
    }

    #[tokio::test]
    async fn snapshot_includes_reconstructed_objects() {
        use verimap_domain::{
            CELL_COUNT, Cell, ChunkId, Confidence, EntityClass, ObservationRef, SCENE_FRAME,
            ScenePoint, SourceId, SurfaceChunk, TrackFix, TrackTarget, Uncertainty,
        };
        let server = start("objects", Limits::default()).await;
        {
            let mut core = server.gw.core.lock().unwrap();
            core.submit(Command::ObserveEntity {
                target: TrackTarget::New,
                class: EntityClass::Person,
                fix: TrackFix {
                    acquired_tick: 0,
                    position: ScenePoint::new(0, 0, 0).unwrap(),
                    uncertainty: Uncertainty::new(1000).unwrap(),
                    confidence: Confidence::new(9000).unwrap(),
                },
                source: ObservationRef {
                    source: SourceId::new("source", "camera").unwrap(),
                    sequence: 1,
                },
            })
            .unwrap();
            core.submit(Command::ReplaceChunk {
                chunk: SurfaceChunk::from_cells(
                    ChunkId::new(0, 0).unwrap(),
                    SCENE_FRAME,
                    &[Cell::unknown(); CELL_COUNT],
                )
                .unwrap(),
            })
            .unwrap();
        }
        let view = snapshot(State(server.gw)).await.unwrap().0;
        assert_eq!(view.entities.len(), 1);
        assert_eq!(view.chunks.len(), 1);
    }

    #[tokio::test]
    async fn blocking_task_failure_is_an_internal_error() {
        let result = blocking::<()>(|| panic!("injected task failure")).await;
        assert_eq!(result, Err(ApiError::internal()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn http_and_websocket_flow_on_loopback() {
        let server = start("flow", Limits::default()).await;
        let (status, health) = get(&server, "/v1/health").await;
        assert_eq!(status, 200);
        assert_eq!(health["status"], "ok");
        assert_eq!(health["sequence"], "0");
        assert_eq!(health["api"], GATEWAY_API_VERSION);

        let mut ws = subscribe(&server, "0", Some("http://127.0.0.1:5173"))
            .await
            .unwrap();
        assert_eq!(
            next(&mut ws).await,
            json!({"type": "hello", "epoch": 1, "after": "0", "head": "0"})
        );

        // Commands need the session token.
        let body = marker("Gate", 1000).to_string();
        for auth in [None, Some("Bearer wrong-token"), Some("Basic test-token")] {
            let headers: Vec<(&str, &str)> = auth.iter().map(|a| ("Authorization", *a)).collect();
            let (status, error) = http(&server, "POST", "/v1/commands", &headers, &body).await;
            assert_eq!(status, 401);
            assert_eq!(error["code"], "unauthorized");
        }
        let (status, ack) = command(&server, marker("Gate", 1000)).await;
        assert_eq!(status, 200, "{ack}");
        assert_eq!(ack["event"]["sequence"], "1");
        assert_eq!(ack["event"]["payload"]["type"], "annotation_put");
        // The subscriber receives exactly the acknowledged event.
        let frame = next(&mut ws).await;
        assert_eq!(frame["type"], "event");
        assert_eq!(frame["event"], ack["event"]);

        // Refusals leave the journal unchanged.
        let (status, error) = command(&server, json!({"type": "launch"})).await;
        assert_eq!((status, error["code"].as_str()), (400, Some("malformed")));
        let (status, error) = command(&server, marker("", 0)).await;
        assert_eq!((status, error["code"].as_str()), (422, Some("invalid")));
        let far = json!({"type": "add_marker", "label": "x", "position": {"x_mm": 900_000_000, "y_mm": 0, "z_mm": 0}});
        let (status, error) = command(&server, far).await;
        assert_eq!((status, error["code"].as_str()), (422, Some("invalid")));
        let stale =
            json!({"type": "delete_annotation", "target": {"id": "op:1", "base_revision": "7"}});
        let (status, error) = command(&server, stale).await;
        assert_eq!(
            (status, error["code"].as_str()),
            (409, Some("precondition_failed"))
        );
        let (_, health) = get(&server, "/v1/health").await;
        assert_eq!(health["sequence"], "1");

        let (status, page) = get(&server, "/v1/events?after=0").await;
        assert_eq!(status, 200);
        assert_eq!(page["head"], "1");
        assert_eq!(page["events"], json!([ack["event"]]));
        let (_, page) = get(&server, "/v1/events?after=1").await;
        assert_eq!(page["events"], json!([]));
        let (status, error) = get(&server, "/v1/events?after=2").await;
        assert_eq!(
            (status, error["code"].as_str()),
            (409, Some("ahead_of_head"))
        );
        let (status, error) = get(&server, "/v1/events?after=01").await;
        assert_eq!((status, error["code"].as_str()), (400, Some("bad_after")));

        let (status, snapshot) = get(&server, "/v1/snapshot").await;
        assert_eq!(status, 200);
        assert_eq!(snapshot["sequence"], "1");
        assert_eq!(snapshot["state_hash"], ack["state_hash"]);
        assert_eq!(snapshot["annotations"][0]["label"], "Gate");
        assert_eq!(snapshot["site"]["site_id"], "demo-site-alpha");

        // A late subscriber gets the backlog after its hello.
        let mut late = subscribe(&server, "0", None).await.unwrap();
        assert_eq!(next(&mut late).await["head"], "1");
        assert_eq!(next(&mut late).await["event"], ack["event"]);
        // Client messages are ignored; the stream continues.
        late.send(tungstenite::Message::text("hello?"))
            .await
            .unwrap();
        let (_, second) = command(&server, marker("Post", 2000)).await;
        assert_eq!(next(&mut late).await["event"], second["event"]);
        assert_eq!(next(&mut ws).await["event"], second["event"]);
        late.close(None).await.unwrap();
        ws.close(None).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn origins_and_body_size_are_enforced() {
        let limits = Limits {
            max_body_bytes: 256,
            ..Limits::default()
        };
        let server = start("origins", limits).await;
        let (status, error) = http(
            &server,
            "GET",
            "/v1/health",
            &[("Origin", "http://evil.test")],
            "",
        )
        .await;
        assert_eq!(
            (status, error["code"].as_str()),
            (403, Some("origin_not_allowed"))
        );
        let (status, _) = http(
            &server,
            "GET",
            "/v1/health",
            &[("Origin", "http://localhost:5173")],
            "",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            refused_status(subscribe(&server, "0", Some("http://evil.test")).await),
            403
        );
        let (status, _) = command(&server, marker(&"x".repeat(400), 0)).await;
        assert_eq!(status, 413);
        let (_, health) = get(&server, "/v1/health").await;
        assert_eq!(health["sequence"], "0");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stream_bounds_are_enforced() {
        let limits = Limits {
            max_clients: 1,
            stream_backlog: 1,
            ..Limits::default()
        };
        let server = start("stream-bounds", limits).await;
        assert_eq!(refused_status(subscribe(&server, "1", None).await), 409);
        assert_eq!(refused_status(subscribe(&server, "x", None).await), 400);
        command(&server, marker("A", 0)).await;
        command(&server, marker("B", 1)).await;
        assert_eq!(refused_status(subscribe(&server, "0", None).await), 409);
        let mut ws = subscribe(&server, "1", None).await.unwrap();
        assert_eq!(next(&mut ws).await["type"], "hello");
        assert_eq!(next(&mut ws).await["event"]["sequence"], "2");
        assert_eq!(refused_status(subscribe(&server, "2", None).await), 503);
        // The slot is released when the subscriber leaves.
        ws.close(None).await.unwrap();
        assert_eq!(next(&mut ws).await, Value::Null);
        let mut again = None;
        for _ in 0..100 {
            if let Ok(ws) = subscribe(&server, "2", None).await {
                again = Some(ws);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(next(again.as_mut().unwrap()).await["type"], "hello");
    }

    /// A single-threaded runtime: the burst below is queued before the
    /// subscriber task can run, so it overflows the one-event queue.
    #[tokio::test]
    async fn a_slow_subscriber_is_dropped_with_a_resnapshot_notice() {
        let limits = Limits {
            client_queue: 1,
            ..Limits::default()
        };
        let server = start("slow", limits).await;
        let mut ws = subscribe(&server, "0", None).await.unwrap();
        assert_eq!(next(&mut ws).await["type"], "hello");
        for n in 0..3 {
            server.gw.events.send(Arc::from(format!("{n}"))).unwrap();
        }
        assert_eq!(
            next(&mut ws).await,
            json!({"type": "resnapshot_required", "reason": "fell behind the bounded event queue"})
        );
        assert!(matches!(
            ws.next().await,
            None | Some(Ok(tungstenite::Message::Close(_))) | Some(Err(_))
        ));
    }

    #[tokio::test]
    async fn storage_failures_are_reported_not_acknowledged() {
        let server = start("storage", Limits::default()).await;
        command(&server, marker("A", 0)).await;
        {
            let mut core = server.gw.core.lock().unwrap();
            core.journal()
                .connection()
                .execute_batch("PRAGMA query_only = ON")
                .unwrap();
            core.set_journal_limit(0);
        }
        let (status, error) = command(&server, marker("B", 1)).await;
        assert_eq!((status, error["code"].as_str()), (503, Some("not_saved")));
        let (status, error) = command(&server, marker("C", 2)).await;
        assert_eq!(
            (status, error["code"].as_str()),
            (503, Some("storage_failed"))
        );
        let (_, health) = get(&server, "/v1/health").await;
        assert_eq!(health["status"], "storage_failed");
        assert_eq!(health["sequence"], "1");
    }

    #[test]
    fn every_command_error_has_a_status_and_code() {
        use verimap_domain::{ApplyError, ChunkId, DomainError, ObjectId};
        let id = ObjectId::parse("id", "op:1").unwrap();
        let chunk = ChunkId::new(0, 0).unwrap();
        let cases = [
            (
                CommandError::Invalid(DomainError::OutOfRange { field: "f" }),
                422,
                "invalid",
            ),
            (
                CommandError::Rejected(ApplyError::ProvenanceMismatch),
                422,
                "rejected",
            ),
            (CommandError::NotFound { id: id.clone() }, 404, "not_found"),
            (CommandError::ChunkNotFound { id: chunk }, 404, "not_found"),
            (CommandError::Deleted { id: id.clone() }, 410, "deleted"),
            (CommandError::ChunkDeleted { id: chunk }, 410, "deleted"),
            (
                CommandError::PreconditionFailed {
                    id,
                    base_revision: 1,
                    current: 2,
                },
                409,
                "precondition_failed",
            ),
            (
                CommandError::ChunkPreconditionFailed {
                    id: chunk,
                    base_revision: 1,
                    current: 2,
                },
                409,
                "precondition_failed",
            ),
            (CommandError::NothingToChange, 409, "nothing_to_change"),
            (CommandError::JournalFull { limit: 1 }, 507, "journal_full"),
            (CommandError::SequenceExhausted, 507, "journal_full"),
            (CommandError::IdSpaceExhausted, 507, "journal_full"),
        ];
        for (error, status, code) in cases {
            let message = error.to_string();
            let api = submit_error(SubmitError::Rejected(error));
            assert_eq!((api.status.as_u16(), api.code), (status, code));
            assert_eq!(api.message, message);
        }
        let api = submit_error(SubmitError::NotSaved(crate::JournalError::Format(
            "x".into(),
        )));
        assert_eq!((api.status.as_u16(), api.code), (503, "not_saved"));
        let api = submit_error(SubmitError::Unavailable);
        assert_eq!((api.status.as_u16(), api.code), (503, "storage_failed"));
        assert_eq!(
            ApiError::internal().status,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abc", "abd"));
        assert!(!same_secret("abc", "abcd"));
    }

    // Replica scenarios: the shared `verimap_domain::Replica`, fed through
    // `ReplicaClient`, against this server over real HTTP and WebSocket.

    use verimap_domain::{Placement, ReplicaAction, ReplicaConfig, ReplicaFault, ScenePoint};
    use verimap_protocol::replica::ReplicaClient;

    async fn next_text(ws: &mut Ws) -> String {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("a frame within 5 s")
                .expect("an open stream")
                .unwrap();
            if let tungstenite::Message::Text(t) = message {
                return t.to_string();
            }
        }
    }

    /// Commits a marker and publishes it without yielding to subscriber
    /// tasks, as the command handler does.
    fn commit_now(server: &Server, x: i64) {
        let mut core = server.gw.core.lock().unwrap();
        let (event, _) = core
            .submit(Command::AddMarker {
                label: "Burst".into(),
                position: ScenePoint::new(x, 0, 0).unwrap(),
                placement: Placement::GroundPlane,
            })
            .unwrap();
        let event = CommittedEventDto::from(&event);
        let frame = frame_json(&StreamFrameDto::Event { event });
        server.gw.events.send(Arc::from(frame)).unwrap();
    }

    /// A native replica host: performs the replica's actions against the
    /// server and feeds it what comes back.
    struct Host {
        client: ReplicaClient,
        stream: Option<(u64, Ws)>,
        now: u64,
        subscribed_after: Vec<u64>,
    }

    impl Host {
        async fn start(server: &Server) -> Self {
            let mut host = Self {
                client: ReplicaClient::new(ReplicaConfig::default()),
                stream: None,
                now: 0,
                subscribed_after: Vec::new(),
            };
            let actions = host.client.replica_mut().start();
            host.perform(server, actions).await;
            host
        }

        async fn perform(&mut self, server: &Server, actions: Vec<ReplicaAction>) {
            let mut queue = VecDeque::from(actions);
            while let Some(action) = queue.pop_front() {
                let more = match action {
                    ReplicaAction::FetchCheckpoint => {
                        let (_, body) = get(server, "/v1/checkpoint").await;
                        self.client.on_checkpoint_json(&body.to_string(), self.now)
                    }
                    ReplicaAction::FetchEvents { after, limit } => {
                        let path = format!("/v1/events?after={after}&limit={limit}");
                        let (_, body) = get(server, &path).await;
                        self.client.on_events_json(&body.to_string(), self.now)
                    }
                    ReplicaAction::Subscribe { connection, after } => {
                        self.subscribed_after.push(after);
                        match subscribe(server, &after.to_string(), None).await {
                            Ok(ws) => {
                                self.stream = Some((connection, ws));
                                Vec::new()
                            }
                            Err(tungstenite::Error::Http(response)) => {
                                let body = response.body().clone().unwrap_or_default();
                                let body = String::from_utf8(body).unwrap();
                                self.client.on_stream_refused(connection, &body, self.now)
                            }
                            Err(other) => panic!("unexpected error {other}"),
                        }
                    }
                    ReplicaAction::Disconnect => {
                        self.stream = None;
                        Vec::new()
                    }
                };
                queue.extend(more);
            }
        }

        fn connection(&self) -> u64 {
            self.stream.as_ref().unwrap().0
        }

        /// Reads the next frame without feeding it to the replica.
        async fn read(&mut self) -> String {
            next_text(&mut self.stream.as_mut().unwrap().1).await
        }

        /// Feeds one frame and performs what the replica asks for.
        async fn feed(&mut self, server: &Server, text: &str) -> Vec<ReplicaAction> {
            self.now += 1;
            let actions = self.client.on_frame_json(self.connection(), text, self.now);
            self.perform(server, actions.clone()).await;
            actions
        }

        /// Reads and feeds frames until the replica is current at `head`.
        async fn follow(&mut self, server: &Server, head: u64) {
            for _ in 0..100 {
                let status = self.client.replica().status(self.now);
                if status.current && status.sequence == Some(head) {
                    return;
                }
                let text = self.read().await;
                self.feed(server, &text).await;
            }
            panic!("not current: {:?}", self.client.replica().status(self.now));
        }

        fn status(&self) -> verimap_domain::ReplicaStatus {
            self.client.replica().status(self.now)
        }
    }

    #[tokio::test]
    async fn a_replica_bootstraps_from_a_checkpoint_and_follows_live_commits() {
        let server = start("replica-boot", Limits::default()).await;
        for n in 0..4 {
            command(&server, marker("A", n * 1000)).await;
        }
        let (status, checkpoint) = get(&server, "/v1/checkpoint").await;
        assert_eq!((status, &checkpoint["sequence"]), (200, &json!("4")));
        let mut host = Host::start(&server).await;
        assert_eq!(host.subscribed_after, [4], "bootstrapped at N = 4");
        assert!(!host.status().current, "no hello yet");
        host.follow(&server, 4).await;
        for n in 4..7 {
            command(&server, marker("B", n * 1000)).await;
        }
        host.follow(&server, 7).await;
        let store = host.client.replica().store().unwrap().clone();
        assert_eq!(&store, server.gw.core.lock().unwrap().authority().store());
        let (_, snapshot) = get(&server, "/v1/snapshot").await;
        assert_eq!(snapshot["state_hash"], hash_hex(store.state_hash()));
        assert_eq!(host.status().counters.applied, 3);
    }

    #[tokio::test]
    async fn a_lost_frame_is_refetched_and_repeats_are_compared() {
        let server = start("replica-gap", Limits::default()).await;
        let mut host = Host::start(&server).await;
        host.follow(&server, 0).await;
        command(&server, marker("A", 0)).await;
        command(&server, marker("B", 1000)).await;
        let lost = host.read().await;
        assert!(lost.contains(r#""sequence":"1""#), "{lost}");
        let second = host.read().await;
        // The gap is detected and the missing event fetched over HTTP.
        let actions = host.feed(&server, &second).await;
        assert_eq!(actions, [ReplicaAction::FetchEvents { after: 0, limit: 1 }]);
        let status = host.status();
        assert!(status.current, "{status:?}");
        assert_eq!(status.counters.gaps, 1);
        // An exact repeat is ignored.
        assert!(host.feed(&server, &second).await.is_empty());
        assert_eq!(host.status().counters.duplicates, 1);
        // A different event with the same sequence is a conflict: the copy
        // is replaced by a checkpoint.
        let mut forged: Value = serde_json::from_str(&second).unwrap();
        forged["event"]["payload"]["annotation"]["label"] = json!("Forged");
        let actions = host.feed(&server, &forged.to_string()).await;
        assert_eq!(
            actions,
            [ReplicaAction::Disconnect, ReplicaAction::FetchCheckpoint]
        );
        assert!(!host.status().current, "not current until resubscribed");
        host.follow(&server, 2).await;
        let status = host.status();
        assert_eq!(status.counters.conflicts, 1);
        assert_eq!(status.fault, Some(ReplicaFault::Conflict { sequence: 2 }));
        assert_eq!(host.subscribed_after, [0, 2]);
    }

    /// Single-threaded: the burst is queued before the subscriber task
    /// runs, so it overflows the one-event queue.
    #[tokio::test]
    async fn a_slow_replica_takes_a_newer_checkpoint() {
        let limits = Limits {
            client_queue: 1,
            ..Limits::default()
        };
        let server = start("replica-slow", limits).await;
        let mut host = Host::start(&server).await;
        host.follow(&server, 0).await;
        for x in 0..3 {
            commit_now(&server, x * 1000);
        }
        host.follow(&server, 3).await;
        let status = host.status();
        assert_eq!(status.fault, Some(ReplicaFault::FellBehind));
        assert_eq!(status.counters.applied, 0, "no backlog was replayed");
        assert_eq!(host.subscribed_after, [0, 3]);
        assert_eq!(
            host.client.replica().store().unwrap(),
            server.gw.core.lock().unwrap().authority().store()
        );
    }

    #[tokio::test]
    async fn a_dropped_replica_reconnects_from_its_last_sequence() {
        let limits = Limits {
            stream_backlog: 3,
            ..Limits::default()
        };
        let server = start("replica-reconnect", limits).await;
        command(&server, marker("A", 0)).await;
        command(&server, marker("B", 1000)).await;
        let mut host = Host::start(&server).await;
        host.follow(&server, 2).await;
        // The network drops the stream; two commits happen meanwhile.
        let (connection, _) = host.stream.take().unwrap();
        let actions = host
            .client
            .replica_mut()
            .disconnected(connection, false, host.now);
        assert_eq!(actions, [ReplicaAction::Disconnect]);
        assert!(!host.status().current);
        command(&server, marker("C", 2000)).await;
        command(&server, marker("D", 3000)).await;
        assert!(host.client.replica_mut().poll(host.now + 499).is_empty());
        host.now += 500;
        let actions = host.client.replica_mut().poll(host.now);
        host.perform(&server, actions).await;
        host.follow(&server, 4).await;
        assert_eq!(
            host.subscribed_after,
            [2, 2],
            "resumed after the last sequence"
        );
        assert_eq!(host.status().counters.applied, 2);
        // Down for longer than the gateway streams: a checkpoint instead.
        let (connection, _) = host.stream.take().unwrap();
        host.client
            .replica_mut()
            .disconnected(connection, false, host.now);
        for x in 4..8 {
            command(&server, marker("E", x * 1000)).await;
        }
        host.now += 500;
        let actions = host.client.replica_mut().poll(host.now);
        host.perform(&server, actions).await;
        host.follow(&server, 8).await;
        assert_eq!(host.subscribed_after, [2, 2, 4, 8]);
        let status = host.status();
        assert_eq!(status.counters.resnapshots, 2);
        assert_eq!(status.counters.disconnects, 2);
        assert_eq!(
            host.client.replica().store().unwrap(),
            server.gw.core.lock().unwrap().authority().store()
        );
    }
}
