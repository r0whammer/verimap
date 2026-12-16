//! Run the live-sensor fixtures through `LiveSession` natively and in
//! Node-hosted WASM; `just live-replay` compares the two outputs.
#![allow(clippy::unwrap_used)]

use verimap_sim::live::{AnchorPolicy, LiveSession};

const VALID: &str = include_str!("../../../fixtures/live-sensors-v1/valid.jsonl");
const INVALID: &str = include_str!("../../../fixtures/live-sensors-v1/invalid.jsonl");

/// Outcomes of both fixtures, as one canonical JSON object.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen)]
pub fn live_outcomes() -> String {
    let run = |text: &str| {
        let lines: Vec<&str> = text.lines().collect();
        let mut session = LiveSession::new(AnchorPolicy::default()).unwrap();
        serde_json::to_value(session.push_batch(&lines)).unwrap()
    };
    serde_json::json!({ "valid": run(VALID), "invalid": run(INVALID) }).to_string()
}

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    println!("{}", live_outcomes());
}
