//! Live phone sensor ingest for the browser worker. JSON in, JSON out; all
//! behavior is in [`verimap_sim::live::LiveSession`], which also runs
//! natively. See docs/live-ingest.md.

use verimap_domain::GeodeticAnchor;
use verimap_protocol::live::LiveIngestEventDto;
use verimap_sim::live::{AnchorPolicy, LiveSession};
use wasm_bindgen::prelude::wasm_bindgen;

/// Sent if an answer cannot be serialized, which would be a core bug.
const SERIALIZE_FAILED: &str =
    r#"{"type":"error","code":"internal","message":"failed to serialize live ingest event"}"#;

/// One live sensor stream (one `verimap-sensors` data channel). Messages
/// after a hello belong to that hello's source; a new source needs a new
/// `LiveIngest`.
#[wasm_bindgen]
pub struct LiveIngest {
    session: LiveSession,
}

#[wasm_bindgen]
impl LiveIngest {
    /// A stream that anchors at its first accurate GPS fix (docs/live-ingest.md).
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<LiveIngest, String> {
        from_policy(Ok(AnchorPolicy::default()))
    }

    /// A local (indoor) stream: no GPS needed. Positions are metres from
    /// where the phone started; an accurate GPS fix, if one arrives, is
    /// recorded as an optional georeference (docs/live-ingest.md).
    pub fn local() -> Result<LiveIngest, String> {
        from_policy(Ok(AnchorPolicy::local()))
    }

    /// A stream with a configured WGS84 anchor (ellipsoidal height).
    #[wasm_bindgen(js_name = withAnchor)]
    pub fn with_anchor(
        longitude_deg: f64,
        latitude_deg: f64,
        ellipsoidal_height_m: f64,
    ) -> Result<LiveIngest, String> {
        from_policy(
            GeodeticAnchor::new(longitude_deg, latitude_deg, ellipsoidal_height_m)
                .map(AnchorPolicy::Configured),
        )
    }

    /// Processes up to 256 raw data-channel messages in order and returns
    /// one JSON `LiveIngestEventDto` (`web/src/generated/live.ts`).
    pub fn push(&mut self, messages: Vec<String>) -> String {
        to_json(&self.session.push_batch(&messages))
    }

    /// Offers raw data-channel messages to the session's bounded inbox
    /// (docs/live-ingest.md#bounded-inbox) and returns how many were queued.
    /// The rest are counted as shed or refused in the inbox state.
    pub fn offer(&mut self, messages: Vec<String>) -> u32 {
        let queued = messages.iter().filter(|m| self.session.offer(m)).count();
        u32::try_from(queued).unwrap_or(u32::MAX)
    }

    /// Processes up to 256 queued messages and returns one JSON
    /// `LiveIngestEventDto` whose batch carries the inbox state.
    pub fn drain(&mut self) -> String {
        to_json(&self.session.drain())
    }

    /// Messages waiting in the inbox.
    pub fn queued(&self) -> u32 {
        u32::try_from(self.session.queued()).unwrap_or(u32::MAX)
    }

    /// The current `LiveStatusDto` as JSON.
    pub fn status(&self) -> String {
        serde_json::to_string(&self.session.status()).unwrap_or_else(|_| SERIALIZE_FAILED.into())
    }
}

fn from_policy(
    policy: Result<AnchorPolicy, verimap_domain::DomainError>,
) -> Result<LiveIngest, String> {
    policy
        .and_then(LiveSession::new)
        .map(|session| LiveIngest { session })
        .map_err(|e| e.to_string())
}

fn to_json(event: &LiveIngestEventDto) -> String {
    serde_json::to_string(event).unwrap_or_else(|_| SERIALIZE_FAILED.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn forwards_batches_and_validates_configured_anchors() {
        let mut live = LiveIngest::new().unwrap();
        let out: Value = serde_json::from_str(&live.push(vec!["{}".into()])).unwrap();
        assert_eq!(out["type"], "batch");
        assert_eq!(out["rejects"][0]["code"], "malformed");
        let status: Value = serde_json::from_str(&live.status()).unwrap();
        assert_eq!(status["phase"], "awaiting_hello");
        let too_many = live.push(vec![String::new(); 257]);
        assert!(too_many.contains("batch_too_large"), "{too_many}");
        assert!(LiveIngest::with_anchor(-98.35, 38.75, 0.0).is_ok());
        let err = LiveIngest::with_anchor(-98.35, 89.0, 0.0).err().unwrap();
        assert!(err.contains("latitude"), "{err}");
        let local: Value = serde_json::from_str(&LiveIngest::local().unwrap().status()).unwrap();
        assert_eq!(local["anchor"]["origin"], "local_nominal");
        assert_eq!(live.offer(vec!["{}".into(), "[]".into()]), 2);
        assert_eq!(live.queued(), 2);
        let drained: Value = serde_json::from_str(&live.drain()).unwrap();
        assert_eq!(drained["processed"], 2);
        assert_eq!(drained["inbox"]["drained"], "2");
        assert_eq!(live.queued(), 0);
    }
}
