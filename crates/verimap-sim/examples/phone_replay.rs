//! Check reproducibility and report coverage for a local phone-v1 recording.

use std::{env, fs::File, io::Read, process::ExitCode};

use serde_json::{Value, json};
use verimap_sim::phone;

fn verify(bytes: &[u8]) -> Result<Value, String> {
    let replay = || phone::replay(bytes).map_err(|err| format!("invalid phone capture: {err:?}"));
    let (first, stats) = replay()?;
    let (second, other_stats) = replay()?;
    let scene = first.store();
    let hash = scene.state_hash();
    if first.journal() != second.journal()
        || stats != other_stats
        || hash != second.store().state_hash()
    {
        return Err("independent imports produced different results".into());
    }
    let rebuilt = first
        .replay_to(scene.last_sequence())
        .map_err(|err| format!("journal replay failed: {err:?}"))?;
    if hash != rebuilt.state_hash() {
        return Err("journal replay produced a different scene".into());
    }
    let known_cells = scene
        .chunks()
        .flat_map(|(_, chunk)| chunk.cells())
        .filter(|cell| cell.is_known())
        .count();
    Ok(json!({
        "frames": stats.poses,
        "last_tick": scene.tick(),
        "events": first.journal().len(),
        "entities": scene.entities().count(),
        "unresolved": stats.unresolved,
        "chunks": scene.chunks().count(),
        "known_cells": known_cells,
        "state_hash": format!("{hash:016x}"),
    }))
}

fn run() -> Result<Value, String> {
    let mut args = env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        return Err("usage: phone_replay <phone-v1.json>".into());
    };
    let mut bytes = Vec::new();
    // Read one byte past the limit so an oversized file cannot look valid.
    File::open(&path)
        .and_then(|file| {
            file.take((phone::MAX_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
        })
        .map_err(|err| format!("{path:?}: {err}"))?;
    verify(&bytes)
}

fn main() -> ExitCode {
    match run() {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../../../fixtures/replay/phone-v1.json");

    #[test]
    fn reports_unique_cells_and_tracked_entities() {
        let report = verify(FIXTURE).unwrap();
        assert_eq!(report.get("frames"), Some(&json!(3)));
        assert_eq!(report.get("last_tick"), Some(&json!(4)));
        assert_eq!(report.get("events"), Some(&json!(8)));
        assert_eq!(report.get("state_hash"), Some(&json!("ce8301a71f179380")));
        assert_eq!(report.get("chunks"), Some(&json!(2)));
        assert_eq!(report.get("known_cells"), Some(&json!(3)));
        assert_eq!(report.get("entities"), Some(&json!(2)));
        assert_eq!(report.get("unresolved"), Some(&json!(1)));
    }

    #[test]
    fn refuses_truncated_and_oversized_inputs() {
        assert!(verify(b"{").unwrap_err().contains("Header"));
        assert!(
            verify(&vec![0; phone::MAX_BYTES + 1])
                .unwrap_err()
                .contains("TooLarge")
        );
    }
}
