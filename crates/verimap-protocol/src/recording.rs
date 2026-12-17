//! Recorded live phone walks: the `verimap-live-recording` file format,
//! version 1. See docs/live-recording.md.
//!
//! The desktop viewer captures every text message of the `verimap-sensors`
//! data channel verbatim, with its desktop receive time, so a walk can be
//! replayed through the same validation path ([`crate::live`]) as live
//! data. This module only checks the file's framing; each recorded `data`
//! string is still an untrusted contract message, parsed later by the live
//! session.
//!
//! The file is UTF-8 JSON lines separated by `\n` (a `\r` before it is
//! tolerated). Line 1 is the header; every later line is one message:
//!
//! ```text
//! {"format":"verimap-live-recording","version":1,"created_unix_ms":"…","user_agent":"…","messages":2,"skipped":0,"stopped_at_cap":false}
//! {"rx_ms":0,"data":"{\"v\":1,\"kind\":\"hello\",…}"}
//! {"rx_ms":16.4,"data":"…"}
//! ```
//!
//! Every limit is checked before the value it bounds is allocated.

use std::io::Read;

use serde::Deserialize;
use serde_json::Value;

use crate::U64String;

/// The header's `format` value.
pub const RECORDING_FORMAT: &str = "verimap-live-recording";
/// The only supported header `version`.
pub const RECORDING_VERSION: u64 = 1;
/// Largest accepted file, bytes. The browser recorder stops at 48 MiB.
pub const RECORDING_MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_BYTES_U64: u64 = 64 * 1024 * 1024;
/// Longest accepted line, bytes, excluding the newline. A recorded message
/// of [`RECORDING_MAX_DATA_BYTES`] fits even if every byte is escaped.
pub const RECORDING_MAX_LINE_BYTES: usize = 64 * 1024;
/// Most recorded messages in one file.
pub const RECORDING_MAX_MESSAGES: usize = 200_000;
/// Longest recorded message, UTF-8 bytes. The browser skips (and counts)
/// longer ones; contract messages are at most 2048 bytes anyway.
pub const RECORDING_MAX_DATA_BYTES: usize = 8192;
/// Longest header `user_agent`, characters.
pub const RECORDING_MAX_UA_CHARS: usize = 512;
/// Largest `rx_ms` (about 115 days).
pub const RECORDING_MAX_RX_MS: f64 = 1e10;

/// Why a recording was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingErrorCode {
    /// The file could not be read.
    Unreadable,
    /// More than [`RECORDING_MAX_BYTES`].
    TooLarge,
    /// No header line.
    Empty,
    /// A line over [`RECORDING_MAX_LINE_BYTES`].
    LineTooLong,
    /// A line that is not UTF-8.
    NotUtf8,
    /// Not the expected JSON shape (including an empty line, an unknown
    /// field, a missing field or a wrong type).
    Malformed,
    /// Header `format` is not [`RECORDING_FORMAT`].
    UnsupportedFormat,
    /// Header `version` is not [`RECORDING_VERSION`].
    UnsupportedVersion,
    /// Header `user_agent` too long or containing control characters.
    InvalidText,
    /// More than [`RECORDING_MAX_MESSAGES`] messages, declared or present.
    TooManyMessages,
    /// The number of message lines differs from the header's `messages`
    /// (for example, a truncated file).
    CountMismatch,
    /// `rx_ms` negative or above [`RECORDING_MAX_RX_MS`].
    InvalidRxMs,
    /// `rx_ms` smaller than the previous message's.
    RxDecreasing,
    /// `data` over [`RECORDING_MAX_DATA_BYTES`].
    DataTooLarge,
}

impl RecordingErrorCode {
    /// Stable snake_case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::TooLarge => "too_large",
            Self::Empty => "empty",
            Self::LineTooLong => "line_too_long",
            Self::NotUtf8 => "not_utf8",
            Self::Malformed => "malformed",
            Self::UnsupportedFormat => "unsupported_format",
            Self::UnsupportedVersion => "unsupported_version",
            Self::InvalidText => "invalid_text",
            Self::TooManyMessages => "too_many_messages",
            Self::CountMismatch => "count_mismatch",
            Self::InvalidRxMs => "invalid_rx_ms",
            Self::RxDecreasing => "rx_decreasing",
            Self::DataTooLarge => "data_too_large",
        }
    }
}

/// A refused recording: the reason and the 1-based line (0 for the whole
/// file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingError {
    /// 1-based line number; 0 when the problem is the whole file.
    pub line: usize,
    /// Why.
    pub code: RecordingErrorCode,
}

impl std::fmt::Display for RecordingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(f, "recording: {}", self.code.as_str())
        } else {
            write!(f, "recording line {}: {}", self.line, self.code.as_str())
        }
    }
}

impl std::error::Error for RecordingError {}

/// The recording's first line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingHeader {
    /// Desktop wall-clock time when the file was written, Unix ms. Only
    /// informational; never compared with phone clocks.
    pub created_unix_ms: u64,
    /// The recording browser's user agent, if given.
    pub user_agent: Option<String>,
    /// Message lines that follow.
    pub messages: usize,
    /// Data-channel messages the recorder did not keep (not text, or over
    /// [`RECORDING_MAX_DATA_BYTES`]). They are counted, never hidden.
    pub skipped: u64,
    /// Whether recording stopped at the browser's size or message cap.
    pub stopped_at_cap: bool,
}

/// One data-channel message as received.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedMessage {
    /// Desktop `performance.now()` at receipt, ms from the recording start.
    pub rx_ms: f64,
    /// The raw message text, verbatim.
    pub data: String,
}

/// A parsed recording.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveRecording {
    /// Line 1.
    pub header: RecordingHeader,
    /// Lines 2 onward, in file order.
    pub messages: Vec<RecordedMessage>,
}

impl LiveRecording {
    /// The raw message strings in order, ready for a live session.
    pub fn data(&self) -> Vec<&str> {
        self.messages.iter().map(|m| m.data.as_str()).collect()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HeaderWire {
    #[allow(dead_code)]
    format: String,
    #[allow(dead_code)]
    version: u64,
    created_unix_ms: U64String,
    user_agent: Option<String>,
    messages: u64,
    skipped: u64,
    stopped_at_cap: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageWire {
    rx_ms: f64,
    data: String,
}

/// Reads at most [`RECORDING_MAX_BYTES`] from `reader`; a longer input is
/// [`RecordingErrorCode::TooLarge`] without reading past one extra byte.
pub fn read_recording_bytes<R: Read>(reader: R) -> Result<Vec<u8>, RecordingError> {
    let whole = |code| RecordingError { line: 0, code };
    let mut bytes = Vec::new();
    reader
        .take(MAX_BYTES_U64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| whole(RecordingErrorCode::Unreadable))?;
    if bytes.len() > RECORDING_MAX_BYTES {
        return Err(whole(RecordingErrorCode::TooLarge));
    }
    Ok(bytes)
}

/// Parses a whole recording. The first failure is returned; nothing is
/// partially accepted.
pub fn parse_recording(bytes: &[u8]) -> Result<LiveRecording, RecordingError> {
    if bytes.len() > RECORDING_MAX_BYTES {
        return Err(RecordingError {
            line: 0,
            code: RecordingErrorCode::TooLarge,
        });
    }
    // One trailing newline ends the last line; it does not start a new one.
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if body.is_empty() {
        return Err(RecordingError {
            line: 0,
            code: RecordingErrorCode::Empty,
        });
    }
    let mut header = None;
    let mut messages = Vec::new();
    let mut previous_rx = 0.0;
    for (raw, line) in body.split(|&b| b == b'\n').zip(1usize..) {
        let fail = |code| RecordingError { line, code };
        if raw.len() > RECORDING_MAX_LINE_BYTES {
            return Err(fail(RecordingErrorCode::LineTooLong));
        }
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let text = std::str::from_utf8(raw).map_err(|_| fail(RecordingErrorCode::NotUtf8))?;
        let Some(expected) = header.as_ref().map(|h: &RecordingHeader| h.messages) else {
            let parsed = parse_header(text).map_err(fail)?;
            // A header's count alone does not justify a large allocation:
            // each message line takes at least 22 bytes.
            messages.reserve_exact(parsed.messages.min(body.len() / 22));
            header = Some(parsed);
            continue;
        };
        if messages.len() >= expected {
            return Err(fail(RecordingErrorCode::CountMismatch));
        }
        let message = parse_message(text).map_err(fail)?;
        if message.rx_ms < previous_rx {
            return Err(fail(RecordingErrorCode::RxDecreasing));
        }
        previous_rx = message.rx_ms;
        messages.push(message);
    }
    // `body` is non-empty, so the loop saw at least the header line.
    let header = header.ok_or(RecordingError {
        line: 0,
        code: RecordingErrorCode::Empty,
    })?;
    if messages.len() != header.messages {
        return Err(RecordingError {
            line: 0,
            code: RecordingErrorCode::CountMismatch,
        });
    }
    Ok(LiveRecording { header, messages })
}

fn parse_header(text: &str) -> Result<RecordingHeader, RecordingErrorCode> {
    // Check format and version before the field set, so a newer file is
    // reported as unsupported rather than malformed.
    let value: Value = serde_json::from_str(text).map_err(|_| RecordingErrorCode::Malformed)?;
    if value.get("format").and_then(Value::as_str) != Some(RECORDING_FORMAT) {
        return Err(RecordingErrorCode::UnsupportedFormat);
    }
    if value.get("version").and_then(Value::as_u64) != Some(RECORDING_VERSION) {
        return Err(RecordingErrorCode::UnsupportedVersion);
    }
    if value.get("user_agent").is_none() {
        return Err(RecordingErrorCode::Malformed);
    }
    let wire: HeaderWire =
        serde_json::from_value(value).map_err(|_| RecordingErrorCode::Malformed)?;
    if let Some(ua) = &wire.user_agent
        && (ua.chars().count() > RECORDING_MAX_UA_CHARS || ua.chars().any(char::is_control))
    {
        return Err(RecordingErrorCode::InvalidText);
    }
    let messages = usize::try_from(wire.messages)
        .ok()
        .filter(|&n| n <= RECORDING_MAX_MESSAGES)
        .ok_or(RecordingErrorCode::TooManyMessages)?;
    Ok(RecordingHeader {
        created_unix_ms: wire.created_unix_ms.0,
        user_agent: wire.user_agent,
        messages,
        skipped: wire.skipped,
        stopped_at_cap: wire.stopped_at_cap,
    })
}

fn parse_message(text: &str) -> Result<RecordedMessage, RecordingErrorCode> {
    let wire: MessageWire =
        serde_json::from_str(text).map_err(|_| RecordingErrorCode::Malformed)?;
    if !(0.0..=RECORDING_MAX_RX_MS).contains(&wire.rx_ms) {
        return Err(RecordingErrorCode::InvalidRxMs);
    }
    if wire.data.len() > RECORDING_MAX_DATA_BYTES {
        return Err(RecordingErrorCode::DataTooLarge);
    }
    Ok(RecordedMessage {
        rx_ms: wire.rx_ms,
        data: wire.data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    fn header(messages: u64) -> Value {
        json!({"format":RECORDING_FORMAT,"version":1,"created_unix_ms":"1765800000000",
            "user_agent":"Mozilla/5.0 test","messages":messages,"skipped":0,"stopped_at_cap":false})
    }

    fn file(header: &Value, lines: &[Value]) -> String {
        let mut text = header.to_string();
        for line in lines {
            text.push('\n');
            text.push_str(&line.to_string());
        }
        text.push('\n');
        text
    }

    fn msg(rx: f64, data: &str) -> Value {
        json!({"rx_ms":rx,"data":data})
    }

    fn err(text: &str) -> RecordingError {
        parse_recording(text.as_bytes()).unwrap_err()
    }

    fn at(line: usize, code: RecordingErrorCode) -> RecordingError {
        RecordingError { line, code }
    }

    #[test]
    fn parses_header_and_messages_verbatim() {
        let raw = r#"{"v":1,"kind":"hello","t_us":"5"}"#;
        let text = file(&header(2), &[msg(0.0, raw), msg(16.5, "not json")]);
        let rec = parse_recording(text.as_bytes()).unwrap();
        assert_eq!(rec.header.created_unix_ms, 1_765_800_000_000);
        assert_eq!(rec.header.user_agent.as_deref(), Some("Mozilla/5.0 test"));
        assert_eq!(rec.header.messages, 2);
        assert_eq!(rec.header.skipped, 0);
        assert!(!rec.header.stopped_at_cap);
        assert_eq!(rec.data(), vec![raw, "not json"]);
        assert_eq!(rec.messages[1].rx_ms, 16.5);
    }

    #[test]
    fn tolerates_crlf_and_a_missing_final_newline() {
        let text = file(&header(1), &[msg(1.0, "a")]).replace('\n', "\r\n");
        assert_eq!(parse_recording(text.as_bytes()).unwrap().messages.len(), 1);
        let text = file(&header(1), &[msg(1.0, "a")]);
        let trimmed = text.trim_end();
        assert_eq!(parse_recording(trimmed.as_bytes()).unwrap().data(), ["a"]);
    }

    #[test]
    fn accepts_an_empty_recording_and_null_user_agent() {
        let mut h = header(0);
        h["user_agent"] = Value::Null;
        h["stopped_at_cap"] = json!(true);
        h["skipped"] = json!(3);
        let rec = parse_recording(file(&h, &[]).as_bytes()).unwrap();
        assert!(rec.messages.is_empty());
        assert_eq!(rec.header.user_agent, None);
        assert_eq!(rec.header.skipped, 3);
        assert!(rec.header.stopped_at_cap);
    }

    #[test]
    fn refuses_empty_input() {
        assert_eq!(err(""), at(0, RecordingErrorCode::Empty));
        assert_eq!(err("\n"), at(0, RecordingErrorCode::Empty));
    }

    #[test]
    fn refuses_oversize_input_before_parsing() {
        let big = vec![b' '; RECORDING_MAX_BYTES + 1];
        assert_eq!(
            parse_recording(&big).unwrap_err(),
            at(0, RecordingErrorCode::TooLarge)
        );
        let read = read_recording_bytes(std::io::repeat(b'x')).unwrap_err();
        assert_eq!(read, at(0, RecordingErrorCode::TooLarge));
        let ok = read_recording_bytes(&b"abc"[..]).unwrap();
        assert_eq!(ok, b"abc");
    }

    #[test]
    fn reports_unreadable_input() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("disk"))
            }
        }
        assert_eq!(
            read_recording_bytes(Broken).unwrap_err(),
            at(0, RecordingErrorCode::Unreadable)
        );
    }

    #[test]
    fn refuses_long_lines_and_invalid_utf8() {
        let long = format!(
            "{}\n{}\n",
            header(1),
            "x".repeat(RECORDING_MAX_LINE_BYTES + 1)
        );
        assert_eq!(err(&long), at(2, RecordingErrorCode::LineTooLong));
        let mut bytes = header(1).to_string().into_bytes();
        bytes.extend_from_slice(b"\n\xff\xfe\n");
        assert_eq!(
            parse_recording(&bytes).unwrap_err(),
            at(2, RecordingErrorCode::NotUtf8)
        );
    }

    #[test]
    fn checks_the_header() {
        assert_eq!(err("nope\n"), at(1, RecordingErrorCode::Malformed));
        let mut h = header(0);
        h["format"] = json!("other");
        assert_eq!(
            err(&file(&h, &[])),
            at(1, RecordingErrorCode::UnsupportedFormat)
        );
        let mut h = header(0);
        h["version"] = json!(2);
        h["new_field"] = json!(true);
        assert_eq!(
            err(&file(&h, &[])),
            at(1, RecordingErrorCode::UnsupportedVersion)
        );
        let mut h = header(0);
        h.as_object_mut().unwrap().remove("user_agent");
        assert_eq!(err(&file(&h, &[])), at(1, RecordingErrorCode::Malformed));
        let mut h = header(0);
        h["extra"] = json!(1);
        assert_eq!(err(&file(&h, &[])), at(1, RecordingErrorCode::Malformed));
        let mut h = header(0);
        h["created_unix_ms"] = json!(1_765_800_000_000_u64);
        assert_eq!(err(&file(&h, &[])), at(1, RecordingErrorCode::Malformed));
        for ua in ["a\u{7}b".to_owned(), "u".repeat(RECORDING_MAX_UA_CHARS + 1)] {
            let mut h = header(0);
            h["user_agent"] = json!(ua);
            assert_eq!(err(&file(&h, &[])), at(1, RecordingErrorCode::InvalidText));
        }
        let mut h = header(0);
        h["user_agent"] = json!("é".repeat(RECORDING_MAX_UA_CHARS));
        assert!(parse_recording(file(&h, &[]).as_bytes()).is_ok());
        let too_many = u64::try_from(RECORDING_MAX_MESSAGES).unwrap() + 1;
        assert_eq!(
            err(&file(&header(too_many), &[])),
            at(1, RecordingErrorCode::TooManyMessages)
        );
        assert_eq!(
            err(&file(&header(u64::MAX), &[])),
            at(1, RecordingErrorCode::TooManyMessages)
        );
    }

    #[test]
    fn checks_the_message_count() {
        let short = file(&header(2), &[msg(0.0, "a")]);
        assert_eq!(err(&short), at(0, RecordingErrorCode::CountMismatch));
        let long = file(&header(1), &[msg(0.0, "a"), msg(1.0, "b")]);
        assert_eq!(err(&long), at(3, RecordingErrorCode::CountMismatch));
    }

    #[test]
    fn checks_each_message() {
        let cases = [
            (
                json!({"rx_ms":1,"data":"a","x":1}),
                RecordingErrorCode::Malformed,
            ),
            (
                json!({"rx_ms":"1","data":"a"}),
                RecordingErrorCode::Malformed,
            ),
            (json!({"rx_ms":1,"data":7}), RecordingErrorCode::Malformed),
            (json!({"data":"a"}), RecordingErrorCode::Malformed),
            (msg(-0.5, "a"), RecordingErrorCode::InvalidRxMs),
            (
                msg(RECORDING_MAX_RX_MS * 2.0, "a"),
                RecordingErrorCode::InvalidRxMs,
            ),
            (
                msg(1.0, &"d".repeat(RECORDING_MAX_DATA_BYTES + 1)),
                RecordingErrorCode::DataTooLarge,
            ),
        ];
        for (line, code) in cases {
            assert_eq!(err(&file(&header(1), &[line])), at(2, code));
        }
        let overflow = format!("{}\n{{\"rx_ms\":1e400,\"data\":\"a\"}}\n", header(1));
        assert_eq!(err(&overflow), at(2, RecordingErrorCode::Malformed));
        let blank = format!("{}\n\n{}\n", header(1), msg(0.0, "a"));
        assert_eq!(err(&blank), at(2, RecordingErrorCode::Malformed));
        let max = msg(RECORDING_MAX_RX_MS, &"d".repeat(RECORDING_MAX_DATA_BYTES));
        assert!(parse_recording(file(&header(1), &[max]).as_bytes()).is_ok());
    }

    #[test]
    fn requires_non_decreasing_receive_times() {
        let same = file(&header(2), &[msg(5.0, "a"), msg(5.0, "b")]);
        assert!(parse_recording(same.as_bytes()).is_ok());
        let back = file(&header(2), &[msg(5.0, "a"), msg(4.9, "b")]);
        assert_eq!(err(&back), at(3, RecordingErrorCode::RxDecreasing));
    }

    #[test]
    fn worst_case_escaped_data_fits_in_a_line() {
        let data = "\u{1}".repeat(RECORDING_MAX_DATA_BYTES);
        let line = msg(1.0, &data).to_string();
        assert!(line.len() <= RECORDING_MAX_LINE_BYTES);
        assert!(parse_recording(file(&header(1), &[msg(1.0, &data)]).as_bytes()).is_ok());
    }

    #[test]
    fn errors_display_their_line() {
        assert_eq!(
            at(0, RecordingErrorCode::TooLarge).to_string(),
            "recording: too_large"
        );
        assert_eq!(
            at(4, RecordingErrorCode::RxDecreasing).to_string(),
            "recording line 4: rx_decreasing"
        );
        let names = [
            RecordingErrorCode::Unreadable,
            RecordingErrorCode::TooLarge,
            RecordingErrorCode::Empty,
            RecordingErrorCode::LineTooLong,
            RecordingErrorCode::NotUtf8,
            RecordingErrorCode::Malformed,
            RecordingErrorCode::UnsupportedFormat,
            RecordingErrorCode::UnsupportedVersion,
            RecordingErrorCode::InvalidText,
            RecordingErrorCode::TooManyMessages,
            RecordingErrorCode::CountMismatch,
            RecordingErrorCode::InvalidRxMs,
            RecordingErrorCode::RxDecreasing,
            RecordingErrorCode::DataTooLarge,
        ]
        .map(RecordingErrorCode::as_str);
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse_recording(&bytes);
        }

        #[test]
        fn written_recordings_round_trip(
            data in proptest::collection::vec(".{0,64}", 0..20),
            steps in proptest::collection::vec(0.0f64..1000.0, 20),
        ) {
            let mut rx = 0.0;
            let lines: Vec<Value> = data
                .iter()
                .zip(&steps)
                .map(|(d, step)| {
                    rx += step;
                    msg(rx, d)
                })
                .collect();
            let n = u64::try_from(lines.len()).unwrap();
            let rec = parse_recording(file(&header(n), &lines).as_bytes()).unwrap();
            prop_assert_eq!(rec.data(), data.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }
}
