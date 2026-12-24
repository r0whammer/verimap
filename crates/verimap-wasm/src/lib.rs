//! The VeriMap core as a browser sees it.
//!
//! These bindings only move JSON across the WASM boundary; all behavior is
//! in the crates they call, which also run natively. The live page's worker
//! (`web/public/live-map-worker.mjs`) uses [`LiveIngest`]. [`Core`] takes one
//! request string and returns one event string; since the Map app was
//! deleted only tests use it.

#![forbid(unsafe_code)]

mod gateway;
mod live;
mod session;
mod storage;

pub use gateway::{Connected, GatewayInput};
pub use live::LiveIngest;

pub use session::{CORE_BUILD, CoreSession};
use wasm_bindgen::prelude::wasm_bindgen;

/// Private debug worker channel, separate from Core requests and events.
#[wasm_bindgen]
pub fn debug_truth(tick: u64) -> String {
    let view = verimap_sim::debug_truth(tick);
    serde_json::json!({"paths":view.paths,"positions":view.positions,"building":view.building})
        .to_string()
}

/// One core session, owned by one worker.
#[wasm_bindgen]
pub struct Core {
    session: CoreSession,
}

#[wasm_bindgen]
impl Core {
    /// Starts a session that has not yet negotiated a protocol.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Core {
        Core {
            session: CoreSession::new(),
        }
    }

    /// Bulk transfer avoids JSON escaping the archive and keeps the normal
    /// request size limit unchanged.
    pub fn import_session(&mut self, archive: String, observations: bool) -> String {
        let event = self
            .session
            .handle(verimap_protocol::bridge::UiRequest::ImportSession {
                archive,
                observations,
            });
        serde_json::to_string(&event).unwrap_or_default()
    }

    /// Opens a recorded phone-v1 capture in an isolated, read-only scene.
    /// Bulk transfer like `import_session`: the capture may exceed the
    /// request limit, and Rust enforces its own 4 MiB budget.
    pub fn open_capture(&mut self, capture: String) -> String {
        let event = self
            .session
            .handle(verimap_protocol::bridge::UiRequest::OpenCapture { capture });
        serde_json::to_string(&event).unwrap_or_default()
    }

    /// Handles one JSON `UiRequest`; always returns one JSON `CoreEvent`.
    pub fn handle(&mut self, request_json: &str) -> String {
        self.session.handle_json(request_json)
    }

    /// A transport report while following a gateway (`GatewayInput::parse`
    /// names the kinds). Returns a JSON `GatewayOutboxDto`. An unknown kind
    /// is ignored. `now_ms` is a monotonic clock in milliseconds.
    pub fn gateway_input(
        &mut self,
        kind: &str,
        tag: u64,
        status: u16,
        body: &str,
        now_ms: u64,
    ) -> String {
        let outbox = match GatewayInput::parse(kind, tag, status, body) {
            Some(input) => self.session.gateway_input(input, now_ms),
            None => self.session.gateway_outbox(now_ms),
        };
        serde_json::to_string(&outbox).unwrap_or_default()
    }

    /// Periodic call while following a gateway; JSON `GatewayOutboxDto`.
    pub fn gateway_tick(&mut self, now_ms: u64) -> String {
        serde_json::to_string(&self.session.gateway_tick(now_ms)).unwrap_or_default()
    }

    /// Transport steps and status after a request; JSON `GatewayOutboxDto`.
    pub fn gateway_outbox(&mut self, now_ms: u64) -> String {
        serde_json::to_string(&self.session.gateway_outbox(now_ms)).unwrap_or_default()
    }
}

impl Default for Core {
    fn default() -> Self {
        Self::new()
    }
}

/// This core's build identifier, for diagnostics before the handshake.
#[wasm_bindgen(js_name = coreBuild)]
pub fn core_build() -> String {
    CORE_BUILD.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use verimap_protocol::PROTOCOL_VERSION;

    #[test]
    fn debug_crossing_and_processing_boundary() {
        let frame: serde_json::Value = serde_json::from_str(&debug_truth(120)).unwrap();
        assert_eq!(
            frame["positions"],
            serde_json::json!([[0, -40000], [0, -40000], [0, -40000], [0, -40000]])
        );
        assert_eq!(frame["paths"].as_array().unwrap().len(), 4);
        assert_eq!(frame["building"][0], serde_json::json!([10000, 30000]));
        for source in [
            include_str!("../../verimap-sim/src/session.rs"),
            include_str!("session.rs"),
            include_str!("../../verimap-domain/Cargo.toml"),
        ] {
            assert!(
                !source.contains("debug_truth")
                    && !source.contains("truth::")
                    && !source.contains("verimap-sim")
            );
        }
    }

    #[test]
    fn the_wasm_entry_forwards_json_to_the_session() {
        assert_eq!(core_build(), CORE_BUILD);
        let mut core = Core::default();
        let hello = format!(
            r#"{{"type":"hello","protocol":{{"major":{},"minor":{}}},"ui_build":"test"}}"#,
            PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor
        );
        let out = core.handle(&hello);
        assert!(
            core.import_session(String::new(), false)
                .contains("rejected")
        );
        assert!(out.contains("\"type\":\"ready\""), "{out}");
        assert!(core.open_capture("{".to_owned()).contains("rejected"));
        // Not following a gateway: inputs are ignored and nothing is pushed.
        let idle = r#"{"actions":[],"push":null}"#;
        assert_eq!(core.gateway_input("checkpoint", 0, 200, "{}", 1), idle);
        assert_eq!(core.gateway_input("nonsense", 0, 0, "", 1), idle);
        assert_eq!(core.gateway_tick(1), idle);
        core.handle(r#"{"type":"connect_gateway"}"#);
        let out = core.gateway_outbox(1);
        assert!(out.contains(r#"{"type":"fetch_checkpoint"}"#), "{out}");
        assert!(out.contains(r#""state":"connecting""#), "{out}");
    }
}
