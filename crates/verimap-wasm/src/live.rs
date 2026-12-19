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

    /// Offers one desktop depth frame (`LiveDepthFrameDto` JSON) to the
    /// session's keep-only-latest depth slot; a waiting frame is superseded
    /// and counted. `drain` processes it once no sensor message is queued.
    #[wasm_bindgen(js_name = offerDepth)]
    pub fn offer_depth(&mut self, frame: &str) {
        self.session.offer_depth(frame);
    }

    /// Processes up to 256 queued messages, or else the waiting depth frame,
    /// and returns one JSON `LiveIngestEventDto` carrying the inbox state.
    pub fn drain(&mut self) -> String {
        to_json(&self.session.drain())
    }

    /// Messages waiting in the inbox.
    pub fn queued(&self) -> u32 {
        u32::try_from(self.session.queued()).unwrap_or(u32::MAX)
    }

    /// Whether `drain` has queued messages or a waiting depth frame.
    #[wasm_bindgen(js_name = hasPending)]
    pub fn has_pending(&self) -> bool {
        self.session.has_pending()
    }

    /// Processes one desktop depth frame (`LiveDepthFrameDto` JSON) and
    /// returns a JSON `LiveIngestEventDto` of type `depth`.
    #[wasm_bindgen(js_name = pushDepth)]
    pub fn push_depth(&mut self, frame: &str) -> String {
        to_json(&self.session.push_depth(frame))
    }

    /// Committed events in the live scene journal; 0 before anchoring.
    #[wasm_bindgen(js_name = journalLen)]
    pub fn journal_len(&self) -> usize {
        self.journal().len()
    }

    /// Committed events from `offset` on, as a JSON array in the local
    /// storage v1 record encoding (`storage.rs`), so a saved walk can be
    /// compared byte for byte when its inputs are re-executed.
    #[wasm_bindgen(js_name = journalSince)]
    pub fn journal_since(&self, offset: usize) -> String {
        let events = self.journal().get(offset..).unwrap_or_default();
        serde_json::Value::Array(events.iter().map(crate::storage::record).collect()).to_string()
    }

    fn journal(&self) -> &[verimap_domain::CommittedEvent] {
        self.session.authority().map_or(&[], |a| a.journal())
    }

    /// Restore the previous map's phone timing state before offering its hello.
    #[wasm_bindgen(js_name = restorePhone)]
    pub fn restore_phone(&mut self, json: &str) -> bool {
        json.len() <= 512
            && serde_json::from_str(json).is_ok_and(|phone| self.session.restore_phone(phone))
    }

    /// The current `LiveStatusDto` as JSON.
    pub fn status(&self) -> String {
        serde_json::to_string(&self.session.status()).unwrap_or_else(|_| SERIALIZE_FAILED.into())
    }

    /// The walk so far as a session file for the Map app
    /// (docs/live-ingest.md#walk-export), or why it cannot be exported.
    #[wasm_bindgen(js_name = exportWalk)]
    pub fn export_walk(&self) -> Result<String, String> {
        self.session.export_walk().map_err(|e| e.to_string())
    }

    /// Surface chunks in the live scene, 0 before the anchor.
    #[wasm_bindgen(js_name = chunkCount)]
    pub fn chunk_count(&self) -> u32 {
        let chunks = self
            .session
            .authority()
            .map_or(0, |a| a.store().chunks().count());
        u32::try_from(chunks).unwrap_or(u32::MAX)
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
    fn phone_status_round_trips_through_wasm_without_number_conversion() {
        let mut live = LiveIngest::local().unwrap();
        let hello = r#"{"v":1,"kind":"hello","source":"0123456789abcdef0123456789abcdef","clock":"phone-perf","wall_unix_ms":"0","t_us":"0","ua":""}"#;
        let pause =
            r#"{"v":1,"kind":"visibility","seq":"2","t_us":"9007199254740993","state":"paused"}"#;
        let resume =
            r#"{"v":1,"kind":"visibility","seq":"3","t_us":"9007199254741000","state":"resumed"}"#;
        live.offer(vec![hello.into(), pause.into(), resume.into()]);
        let batch: Value = serde_json::from_str(&live.drain()).unwrap();
        let status: Value = serde_json::from_str(&live.status()).unwrap();
        let phone = &status["phone"];
        assert_eq!(&batch["status"]["phone"], phone);
        assert_eq!(phone["visibility"]["state"], "resumed");
        assert_eq!(phone["visibility"]["gap_us"], "7");
        assert_eq!(phone["visibility"]["t_us"], "9007199254741000");
        let mut next = LiveIngest::new().unwrap();
        assert!(!next.restore_phone("bad"));
        assert!(!next.restore_phone(&" ".repeat(513)));
        assert!(next.restore_phone(&phone.to_string()));
        let status: Value = serde_json::from_str(&next.status()).unwrap();
        assert_eq!(&status["phone"], phone);
    }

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
        live.offer_depth("{}");
        let drained: Value = serde_json::from_str(&live.drain()).unwrap();
        assert_eq!(drained["processed"], 2);
        assert_eq!(drained["inbox"]["drained"], "2");
        assert_eq!(live.queued(), 0);
        assert!(live.has_pending());
        let slot: Value = serde_json::from_str(&live.drain()).unwrap();
        assert_eq!(slot["type"], "depth");
        assert_eq!(slot["reject"]["code"], "malformed");
        assert_eq!(slot["inbox"]["depth_drained"], "1");
        assert!(!live.has_pending());
        let depth: Value = serde_json::from_str(&live.push_depth("{}")).unwrap();
        assert_eq!(depth["type"], "depth");
        assert_eq!(depth["reject"]["code"], "malformed");
    }

    #[test]
    fn journal_records_match_the_storage_encoding() {
        let gps = LiveIngest::new().unwrap();
        assert_eq!((gps.journal_len(), gps.journal_since(0)), (0, "[]".into()));
        let mut live = LiveIngest::local().unwrap();
        let hello = r#"{"v":1,"kind":"hello","source":"a1b2c3d4e5f60718293a4b5c6d7e8f90","clock":"phone-perf","wall_unix_ms":"1765800000000","t_us":"5000000","ua":"test"}"#;
        let motion = r#"{"v":1,"kind":"motion","seq":"0","t_us":"5300000","accel_mps2":[0,0,0],"accel_incl_gravity_mps2":[0,9.8,0],"gyro_rps":[0,0,0],"interval_ms":16}"#;
        live.push(vec![hello.into(), motion.into()]);
        let len = live.journal_len();
        assert!(len > 0);
        let all: Vec<Value> = serde_json::from_str(&live.journal_since(0)).unwrap();
        assert_eq!(all.len(), len);
        assert_eq!((&all[0][0], &all[0][1]), (&Value::from(1), &Value::from(1)));
        let tail: Vec<Value> = serde_json::from_str(&live.journal_since(len - 1)).unwrap();
        assert_eq!(tail, all[len - 1..]);
        assert_eq!(live.journal_since(len + 5), "[]");
    }

    #[test]
    fn exports_a_walk_once_anchored() {
        let waiting = LiveIngest::new().unwrap();
        assert!(waiting.export_walk().unwrap_err().contains("anchor"));
        assert_eq!(waiting.chunk_count(), 0);
        let local = LiveIngest::local().unwrap();
        assert_eq!(local.chunk_count(), 0);
        let walk = local.export_walk().unwrap();
        assert!(walk.starts_with("VeriMap-walk/1 "), "{walk}");
    }
}
