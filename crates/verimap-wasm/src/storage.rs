//! Local storage v1. Keep integers lossless across the JS boundary by
//! returning opaque JSON. Recovery compares the entire batch byte for byte.
use crate::Core;
use serde_json::{Value, json};
use verimap_domain::{CommittedEvent, EventPayload, Provenance};
use verimap_protocol::scene::{AnnotationDto, EntityClassDto, PointMmDto, SourceRefDto};
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
impl Core {
    /// Events after the last durable sequence, in authority order.
    pub fn journal_since(&self, offset: usize) -> String {
        Value::Array(
            self.session
                .journal_since(offset)
                .iter()
                .map(record)
                .collect(),
        )
        .to_string()
    }
}

fn record(event: &CommittedEvent) -> Value {
    let source = match &event.provenance {
        Provenance::Clock => json!("clock"),
        Provenance::Operator => json!("operator"),
        Provenance::Observation(reference) => json!(SourceRefDto::from(reference)),
    };
    let payload = match &event.payload {
        EventPayload::ClockAdvanced { to_tick } => json!(["clock", to_tick]),
        EventPayload::EntityObserved { id, class, fix } => json!([
            "observe",
            id.as_str(),
            EntityClassDto::from(*class),
            fix.acquired_tick,
            PointMmDto::from(&fix.position),
            fix.uncertainty.sigma_mm(),
            fix.confidence.basis_points()
        ]),
        EventPayload::EntityRemoved { id } => json!(["remove", id.as_str()]),
        EventPayload::AnnotationPut { annotation } => {
            json!(["put", AnnotationDto::new(annotation, event.sequence)])
        }
        EventPayload::AnnotationDeleted { id } => json!(["delete", id.as_str()]),
    };
    json!([event.epoch, event.sequence, event.tick, source, payload])
}

#[cfg(test)]
mod tests {
    use super::*;
    use verimap_protocol::PROTOCOL_VERSION;

    #[test]
    fn batches_include_sensor_and_operator_transitions() {
        let mut core = Core::new();
        assert_eq!(core.journal_since(0), "[]");
        core.handle(
            &json!({"type":"hello","protocol":PROTOCOL_VERSION,"ui_build":"test"}).to_string(),
        );
        core.handle(r#"{"type":"advance","ticks":50}"#);
        let batch: Vec<Value> = serde_json::from_str(&core.journal_since(0)).unwrap();
        assert_eq!(batch[0], json!([1, 1, 1, "clock", ["clock", 1]]));
        let last = batch.iter().rfind(|e| e[4][0] == "observe").unwrap();
        core.handle(
            &json!({"type":"remove_entity","id":"trk:1","base_revision":last[1].to_string()})
                .to_string(),
        );
        core.handle(r#"{"type":"add_marker","label":"Gate","at":{"position":{"x_m":1,"y_m":2,"z_m":0},"placement":"ground_plane"}}"#);
        core.handle(&json!({"type":"delete_annotation","id":"op:1","base_revision":(batch.len()+2).to_string()}).to_string());
        let tail: Vec<Value> = serde_json::from_str(&core.journal_since(batch.len())).unwrap();
        assert_eq!(tail[0][4], json!(["remove", "trk:1"]));
        assert_eq!(tail[1][4][1]["label"], "Gate");
        assert_eq!(tail[2][4], json!(["delete", "op:1"]));
    }
}
