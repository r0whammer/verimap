# Native gateway

Run `nix develop -c just gateway` from the repository root. This creates
`verimap.sqlite3` for one demo site on 127.0.0.1 port 8740. Pass a different
file as the recipe argument to start another session. Ctrl-C stops the
server. Restarting with the same file resumes the scene and rotates the
command token. Keep startup output private. The gateway prints the random
256-bit token once, after binding, and does not log requests.

Only expose the server on a trusted network. For example, inside the dev shell

```sh
cargo run --locked -p verimap-gateway -- --db verimap.sqlite3 \
  --lan --bind 0.0.0.0:8740 --allow-origin https://viewer.example
```

A non-loopback address requires both flags. Repeat `--allow-origin` for
up to 16 exact browser origins. Explicit entries replace the defaults
(`http://localhost:5173` and `http://127.0.0.1:5173`). HTTP and WebSocket
requests with other origins get 403. Non-browser clients can omit Origin.
**Reads are public to anyone who can reach the port.** Origin filtering
does not authenticate a client. Commands always require the bearer token,
even locally. Use a same-origin TLS reverse proxy for browser access.
The server itself speaks plain HTTP/WS and does not grant cross-origin
fetch permissions. Keep its direct port private.

## API v1

Sequences, ticks and revisions are decimal strings in JSON. The initial
sequence is zero. The Rust types in `verimap-protocol` modules `gateway`
and `journal` define the wire format independently of the worker bridge.

- `GET /v1/health` returns status, package version, API and event schema
  versions, epoch and durable sequence.
- `GET /v1/snapshot` returns the current scene view, site, epoch, tick,
  sequence N and canonical state hash together under one lock. This is a
  display snapshot. To reconstruct full reducer history, replay from zero.
- `GET /v1/events?after=N&limit=1000` returns events starting at N+1
  and the current head. Continue after the last received sequence. The
  page size is clamped to 1–1,000. A future cursor gets 409.
- `GET /v1/stream?after=N` upgrades to WebSocket. A JSON `hello` frame
  identifies epoch, after and head. Then each `event` frame carries one
  committed event, in order, through that head and on to live commits.
  Subscription and backlog selection share the writer lock. Both cursor
  endpoints default to zero.
- `POST /v1/commands` accepts at most 64 KiB of JSON with
  `Authorization: Bearer <token>`. For example, send this body

  ```json
  {"type":"add_marker","label":"Gate","position":{"x_mm":1000,"y_mm":0,"z_mm":0}}
  ```

  The reply contains the committed event and resulting state hash. Other
  commands edit markers, put paths or corrections, delete or undo annotations
  and advance the clock. Existing annotations use an ID and base revision.
  A stale revision gets 409. Check the journal after a lost response before
  retrying because creation has no idempotency key.

At most 32 subscribers can connect. More than 10,000 missing events at
upgrade gets 409. Page over HTTP or take a fresh snapshot. Each live
receiver has a 1,024-event window. Overflow triggers a best-effort
`resnapshot_required` frame and disconnect. A send stalled for 10 seconds
also disconnects. Client messages are ignored and limited to 4 KiB.
Resnapshot after lag, a gap, an epoch change or an unexplained disconnect.
Reconnect with backoff. A known clean pause can resume from the last
applied sequence.

## Persistence and limits

The shared domain Authority validates and sequences commands. One exclusive
SQLite writer commits the encoded event and resulting canonical hash in one
transaction before publishing or acknowledging. WAL with synchronous FULL
syncs the log on each commit, trading latency for durability subject to
filesystem and hardware guarantees. Keep the WAL with the database during
recovery. Use local storage. On a write failure the gateway reloads from
disk. If reload fails, health reports `storage_failed` and commands get
503 until restart.

Startup checks format, schema, epoch and sequence continuity, replays
through the shared reducer and compares the final hash. A mismatch stops
startup. This detects corruption and provides no authentication. The
200,000-event limit returns 507 when full. Startup time grows with history.
Durable checkpoints, sensor ingestion, asset storage and browser replicas
are follow-up work.

Tokio supplies the native runtime, blocking pool and bounded broadcast.
Axum serves HTTP and WebSockets. Bundled rusqlite pins SQLite without a
system library dependency. getrandom supplies OS entropy. futures-util flushes close replies. Tests use
tokio-tungstenite to exercise a real WebSocket client.
