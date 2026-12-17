//! Replay a recorded live phone walk natively (docs/live-recording.md):
//!
//! ```text
//! cargo run -q -p verimap-sim --example live_recording -- WALK.jsonl [--local]
//! ```
//!
//! Parses the recording with bounded reads, feeds its raw messages through
//! `LiveSession` twice, and prints a JSON summary. Exits 1 on a refused
//! file and 2 if the two replays differ.

use std::fs::File;
use std::process::ExitCode;

use serde_json::json;
use verimap_protocol::recording::{parse_recording, read_recording_bytes};
use verimap_sim::live::AnchorPolicy;
use verimap_sim::recording::replay_recording_twice;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let local = args.iter().any(|a| a == "--local");
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let (Some(path), 1, true) = (
        paths.first(),
        paths.len(),
        args.iter().all(|a| !a.starts_with("--") || a == "--local"),
    ) else {
        eprintln!("usage: live_recording RECORDING.jsonl [--local]");
        return ExitCode::from(1);
    };
    let fail = |message: String| {
        eprintln!("{}", json!({ "error": message }));
        ExitCode::from(1)
    };
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) => return fail(format!("{path}: {error}")),
    };
    let recording = match read_recording_bytes(file).and_then(|b| parse_recording(&b)) {
        Ok(recording) => recording,
        Err(error) => return fail(error.to_string()),
    };
    let policy = if local {
        AnchorPolicy::local()
    } else {
        AnchorPolicy::default()
    };
    let checked = match replay_recording_twice(&recording.data(), policy) {
        Ok(checked) => checked,
        Err(error) => return fail(format!("live session: {error:?}")),
    };
    let header = &recording.header;
    println!(
        "{:#}",
        json!({
            "recording": {
                "created_unix_ms": header.created_unix_ms.to_string(),
                "user_agent": header.user_agent,
                "messages": header.messages,
                "skipped": header.skipped,
                "stopped_at_cap": header.stopped_at_cap,
                "duration_ms": recording.messages.last().map_or(0.0, |m| m.rx_ms)
                    - recording.messages.first().map_or(0.0, |m| m.rx_ms),
            },
            "policy": if local { "local" } else { "first_fix" },
            "deterministic": checked.deterministic,
            "summary": checked.summary,
        })
    );
    if checked.deterministic {
        ExitCode::SUCCESS
    } else {
        eprintln!("{}", json!({ "error": "the two replays differ" }));
        ExitCode::from(2)
    }
}
