//! The durable journal: committed events in SQLite.
//!
//! One row per committed event, written in its own transaction together
//! with the canonical state hash after the event. `append` returns only
//! after the transaction commits, so an acknowledgement always names a
//! durable event. Settings (docs/gateway.md):
//!
//! - `journal_mode=WAL`: a commit appends to the write-ahead log; readers of
//!   the same file never see a partial transaction.
//! - `synchronous=FULL`: the log is synced on every commit, so an
//!   acknowledged event also survives power loss, not only a process crash.
//!   `NORMAL` would be faster but can lose the newest acknowledged commits
//!   on power loss.
//! - `locking_mode=EXCLUSIVE` and a write transaction at open: the file has
//!   one writer. A second gateway on the same journal fails to open.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use verimap_domain::{CommittedEvent, EVENT_SCHEMA_VERSION, SiteFrame};
use verimap_protocol::journal::{EventDecodeError, decode_event, encode_event};
use verimap_protocol::site::SiteDto;

/// Version of the table layout below.
pub const JOURNAL_FORMAT: u32 = 2;

/// Durable checkpoint interval, matching the authority's seek snapshots.
pub const CHECKPOINT_INTERVAL: u64 = 256;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS events (
    sequence INTEGER PRIMARY KEY,
    epoch INTEGER NOT NULL,
    event TEXT NOT NULL,
    state_hash TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS checkpoints (
    sequence INTEGER PRIMARY KEY,
    epoch INTEGER NOT NULL,
    state_hash TEXT NOT NULL,
    state BLOB NOT NULL
) STRICT;
";

/// Why the journal could not be opened, read, or written.
#[derive(Debug)]
pub enum JournalError {
    /// SQLite reported an error.
    Sqlite(rusqlite::Error),
    /// The file is not a journal this build can use.
    Format(String),
    /// A recorded event does not decode.
    Event {
        /// The row's sequence.
        sequence: u64,
        /// Why.
        error: EventDecodeError,
    },
}

impl core::fmt::Display for JournalError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "journal storage error: {e}"),
            Self::Format(e) => write!(f, "journal format error: {e}"),
            Self::Event { sequence, error } => {
                write!(f, "journal event {sequence} is unreadable: {error}")
            }
        }
    }
}

impl std::error::Error for JournalError {}

impl From<rusqlite::Error> for JournalError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

/// What the journal holds: the session identity and its events in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    /// The site the session was created for.
    pub site: SiteFrame,
    /// The session's scene epoch.
    pub epoch: u32,
    /// Every committed event, from sequence 1.
    pub events: Vec<CommittedEvent>,
    /// Recorded state hash after the last event, if any.
    pub head_hash: Option<u64>,
}

/// A durable reducer snapshot at one journal sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckpoint {
    /// Last event included in the snapshot.
    pub sequence: u64,
    /// Scene epoch.
    pub epoch: u32,
    /// Canonical state hash recorded with the snapshot.
    pub state_hash: u64,
    /// `SceneStore::canonical_bytes` at that sequence.
    pub state: Vec<u8>,
}

/// An open, exclusively locked journal file.
#[derive(Debug)]
pub struct Journal {
    conn: Connection,
}

fn format_error(message: impl ToString) -> JournalError {
    JournalError::Format(message.to_string())
}

fn to_i64(field: &str, v: u64) -> Result<i64, JournalError> {
    i64::try_from(v).map_err(|_| format_error(format!("{field} {v} exceeds SQLite INTEGER")))
}

impl Journal {
    /// Opens or creates the journal at `path`. A new journal records `site`
    /// and `epoch`; an existing one keeps its own and must match this
    /// build's journal format and event schema.
    pub fn open(path: &Path, site: &SiteFrame, epoch: u32) -> Result<Self, JournalError> {
        let conn = Connection::open(path)?;
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(format_error(format!(
                "SQLite refused WAL mode (got {mode})"
            )));
        }
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        let mut journal = Self { conn };
        journal.init(site, epoch)?;
        Ok(journal)
    }

    /// Creates the tables and identity rows on first use, then checks them.
    /// The write transaction takes the exclusive lock, which EXCLUSIVE
    /// locking mode keeps until the connection closes.
    fn init(&mut self, site: &SiteFrame, epoch: u32) -> Result<(), JournalError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let tables = "SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema WHERE type='table')";
        let fresh: bool = tx.query_row(tables, [], |row| row.get(0))?;
        if fresh {
            tx.execute_batch(SCHEMA)?;
            let site_json = serde_json::to_string(&SiteDto::from(site)).map_err(format_error)?;
            for (key, value) in [
                ("format", JOURNAL_FORMAT.to_string()),
                ("event_schema", EVENT_SCHEMA_VERSION.to_string()),
                ("site", site_json),
                ("epoch", epoch.to_string()),
            ] {
                tx.execute(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2)",
                    params![key, value],
                )?;
            }
        }
        tx.commit()?;
        let format = self.meta("format")?;
        if format == "1" {
            self.migrate_from_v1()?;
        }
        for (key, expected) in [
            ("format", JOURNAL_FORMAT.to_string()),
            ("event_schema", EVENT_SCHEMA_VERSION.to_string()),
        ] {
            let found = self.meta(key)?;
            if found != expected {
                return Err(format_error(format!(
                    "{key} is {found}; this build reads {expected}"
                )));
            }
        }
        Ok(())
    }

    /// Adds the checkpoints table to a format-1 journal. Existing events stay.
    fn migrate_from_v1(&mut self) -> Result<(), JournalError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS checkpoints (
                sequence INTEGER PRIMARY KEY,
                epoch INTEGER NOT NULL,
                state_hash TEXT NOT NULL,
                state BLOB NOT NULL
            ) STRICT;",
        )?;
        tx.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'format'",
            params![JOURNAL_FORMAT.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn meta(&self, key: &str) -> Result<String, JournalError> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?
            .ok_or_else(|| format_error(format!("missing {key}")))
    }

    /// Reads the session identity and every event, checking that sequences
    /// are contiguous from 1, belong to the epoch, and decode.
    pub fn read(&self, limit: usize) -> Result<Recorded, JournalError> {
        let site_dto: SiteDto = serde_json::from_str(&self.meta("site")?)
            .map_err(|e| format_error(format!("site: {e}")))?;
        let site =
            SiteFrame::try_from(&site_dto).map_err(|e| format_error(format!("site: {e}")))?;
        let epoch: u32 = self
            .meta("epoch")?
            .parse()
            .map_err(|_| format_error("epoch is not a u32"))?;
        let mut statement = self.conn.prepare(
            "SELECT sequence, epoch, event, state_hash FROM events ORDER BY sequence LIMIT ?1",
        )?;
        // Return at most one excess event so Authority::restore rejects
        // oversized files without loading an unbounded journal.
        let mut rows =
            statement.query([i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX)])?;
        let mut events = Vec::new();
        let mut head_hash = None;
        let mut expected: u64 = 1;
        while let Some(row) = rows.next()? {
            let sequence: i64 = row.get(0)?;
            let row_epoch: i64 = row.get(1)?;
            let text: String = row.get(2)?;
            let hash: String = row.get(3)?;
            if u64::try_from(sequence).ok() != Some(expected) {
                return Err(format_error(format!(
                    "expected event {expected}, found {sequence}"
                )));
            }
            let event = decode_event(&text).map_err(|error| JournalError::Event {
                sequence: expected,
                error,
            })?;
            if event.sequence != expected
                || event.epoch != epoch
                || u32::try_from(row_epoch).ok() != Some(epoch)
            {
                return Err(format_error(format!(
                    "event {expected} does not match its row or the session epoch"
                )));
            }
            head_hash = Some(
                u64::from_str_radix(&hash, 16)
                    .map_err(|_| format_error(format!("event {expected}: bad state hash")))?,
            );
            events.push(event);
            // A matching SQLite INTEGER sequence is at most i64::MAX.
            expected += 1;
        }
        Ok(Recorded {
            site,
            epoch,
            events,
            head_hash,
        })
    }

    /// Appends one committed event and the canonical state hash after it,
    /// in one transaction. Returns only after the commit.
    pub fn append(&mut self, event: &CommittedEvent, state_hash: u64) -> Result<(), JournalError> {
        self.append_with_checkpoint(event, state_hash, None)
    }

    /// Appends one event and, when `checkpoint` is present, the canonical
    /// state at that sequence, replacing older checkpoints: recovery reads
    /// only the newest. All writes share one transaction.
    pub fn append_with_checkpoint(
        &mut self,
        event: &CommittedEvent,
        state_hash: u64,
        checkpoint: Option<&[u8]>,
    ) -> Result<(), JournalError> {
        let sequence = to_i64("sequence", event.sequence)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO events (sequence, epoch, event, state_hash) VALUES (?1, ?2, ?3, ?4)",
            params![
                sequence,
                i64::from(event.epoch),
                encode_event(event),
                verimap_protocol::gateway::hash_hex(state_hash)
            ],
        )?;
        if let Some(state) = checkpoint {
            tx.execute(
                "INSERT OR REPLACE INTO checkpoints (sequence, epoch, state_hash, state)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    sequence,
                    i64::from(event.epoch),
                    verimap_protocol::gateway::hash_hex(state_hash),
                    state
                ],
            )?;
            tx.execute("DELETE FROM checkpoints WHERE sequence < ?1", [sequence])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The newest durable checkpoint, if any.
    pub fn latest_checkpoint(&self) -> Result<Option<StoredCheckpoint>, JournalError> {
        let mut statement = self.conn.prepare(
            "SELECT sequence, epoch, state_hash, state FROM checkpoints
             ORDER BY sequence DESC LIMIT 1",
        )?;
        let mut rows = statement.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let sequence: i64 = row.get(0)?;
        let epoch: i64 = row.get(1)?;
        let hash: String = row.get(2)?;
        let state: Vec<u8> = row.get(3)?;
        Ok(Some(StoredCheckpoint {
            sequence: u64::try_from(sequence)
                .map_err(|_| format_error("checkpoint sequence is not a u64"))?,
            epoch: u32::try_from(epoch)
                .map_err(|_| format_error("checkpoint epoch is not a u32"))?,
            state_hash: u64::from_str_radix(&hash, 16)
                .map_err(|_| format_error("checkpoint state hash is unreadable"))?,
            state,
        }))
    }

    /// The SQLite connection, for tests that inject storage faults.
    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use verimap_domain::{EventPayload, Provenance};

    /// A fresh path under the system temporary directory.
    pub(crate) fn temp_db(name: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "verimap-gateway-{}-{}-{name}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("journal.sqlite")
    }

    pub(crate) fn site() -> SiteFrame {
        verimap_sim::demo_site().unwrap()
    }

    fn clock(sequence: u64) -> CommittedEvent {
        CommittedEvent {
            epoch: 1,
            sequence,
            tick: sequence,
            provenance: Provenance::Clock,
            payload: EventPayload::ClockAdvanced { to_tick: sequence },
        }
    }

    #[test]
    fn appended_events_read_back_in_order() {
        let path = temp_db("roundtrip");
        let mut j = Journal::open(&path, &site(), 1).unwrap();
        let empty = j.read(1000).unwrap();
        assert_eq!(empty.site, site());
        assert_eq!(
            (empty.epoch, empty.events.len(), empty.head_hash),
            (1, 0, None)
        );
        j.append(&clock(1), 0xa).unwrap();
        j.append(&clock(2), u64::MAX).unwrap();
        drop(j);
        // Reopening keeps the recorded identity, whatever the caller passes.
        let j = Journal::open(&path, &site(), 9).unwrap();
        let r = j.read(1000).unwrap();
        assert_eq!(r.epoch, 1);
        assert_eq!(r.events, vec![clock(1), clock(2)]);
        assert_eq!(r.head_hash, Some(u64::MAX));
        let mode: String = j
            .connection()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let sync: i64 = j
            .connection()
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 2, "FULL");
    }

    #[test]
    fn a_second_writer_is_refused() {
        let path = temp_db("exclusive");
        let _first = Journal::open(&path, &site(), 1).unwrap();
        let second = Journal::open(&path, &site(), 1).unwrap_err();
        assert!(matches!(second, JournalError::Sqlite(_)), "{second}");
        assert!(second.to_string().starts_with("journal storage error: "));
    }

    #[test]
    fn a_duplicate_sequence_is_not_written() {
        let path = temp_db("duplicate");
        let mut j = Journal::open(&path, &site(), 1).unwrap();
        j.append(&clock(1), 1).unwrap();
        assert!(j.append(&clock(1), 1).is_err());
        let mut far = clock(1);
        far.sequence = u64::MAX;
        let err = j.append(&far, 1).unwrap_err();
        assert!(err.to_string().contains("exceeds SQLite INTEGER"), "{err}");
        assert_eq!(j.read(1000).unwrap().events, vec![clock(1)]);
    }

    fn corrupt(sql: &str) -> String {
        let path = temp_db("corrupt");
        let mut j = Journal::open(&path, &site(), 1).unwrap();
        j.append(&clock(1), 1).unwrap();
        j.append(&clock(2), 2).unwrap();
        j.connection().execute_batch(sql).unwrap();
        match j.read(1000) {
            Ok(_) => "ok".into(),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn damaged_journals_are_refused_with_a_reason() {
        let cases = [
            (
                "DELETE FROM events WHERE sequence = 1",
                "expected event 1, found 2",
            ),
            (
                "UPDATE events SET event = '{}' WHERE sequence = 2",
                "journal event 2 is unreadable",
            ),
            (
                "UPDATE events SET epoch = 7 WHERE sequence = 2",
                "does not match",
            ),
            (
                "UPDATE events SET sequence = 3 WHERE sequence = 2",
                "expected event 2, found 3",
            ),
            (
                "UPDATE events SET state_hash = 'zz' WHERE sequence = 2",
                "bad state hash",
            ),
            (
                "UPDATE meta SET value = 'x' WHERE key = 'epoch'",
                "epoch is not a u32",
            ),
            (
                "UPDATE meta SET value = '{}' WHERE key = 'site'",
                "site: missing field",
            ),
            (
                "UPDATE meta SET value = json_set(value, '$.anchor.latitude_deg', 89.0) WHERE key = 'site'",
                "site: ",
            ),
            ("DELETE FROM meta WHERE key = 'site'", "missing site"),
        ];
        for (sql, want) in cases {
            let got = corrupt(sql);
            assert!(got.contains(want), "{sql}: {got}");
        }
        // An event whose own sequence disagrees with its row.
        let path = temp_db("epoch-mismatch");
        let mut journal = Journal::open(&path, &site(), 1).unwrap();
        let mut event = clock(1);
        event.epoch = 2;
        journal.append(&event, 0).unwrap();
        assert!(
            journal
                .read(1)
                .unwrap_err()
                .to_string()
                .contains("does not match")
        );
        let path = temp_db("mismatch");
        let j = Journal::open(&path, &site(), 1).unwrap();
        j.connection()
            .execute(
                "INSERT INTO events VALUES (1, 1, ?1, '0')",
                [encode_event(&clock(2))],
            )
            .unwrap();
        assert!(
            j.read(1000)
                .unwrap_err()
                .to_string()
                .contains("does not match")
        );
    }

    #[test]
    fn other_formats_and_schemas_are_refused() {
        let err = Journal::open(Path::new(":memory:"), &site(), 1).unwrap_err();
        assert!(err.to_string().contains("refused WAL"));
        let broken = temp_db("bad-meta");
        Connection::open(&broken)
            .unwrap()
            .execute_batch("CREATE TABLE meta (key TEXT)")
            .unwrap();
        assert!(Journal::open(&broken, &site(), 1).is_err());
        let path = temp_db("missing-format");
        let j = Journal::open(&path, &site(), 1).unwrap();
        j.connection()
            .execute("DELETE FROM meta WHERE key='format'", [])
            .unwrap();
        drop(j);
        assert!(
            Journal::open(&path, &site(), 1)
                .unwrap_err()
                .to_string()
                .contains("missing format")
        );
        for key in ["format", "event_schema"] {
            let path = temp_db("format");
            let j = Journal::open(&path, &site(), 1).unwrap();
            j.connection()
                .execute("UPDATE meta SET value = '99' WHERE key = ?1", [key])
                .unwrap();
            drop(j);
            let err = Journal::open(&path, &site(), 1).unwrap_err();
            assert!(err.to_string().contains(&format!("{key} is 99")), "{err}");
        }
        let path = temp_db("not-sqlite");
        std::fs::write(&path, b"not a database, just text that is long enough").unwrap();
        assert!(Journal::open(&path, &site(), 1).is_err());
    }

    #[test]
    fn a_format_1_journal_gains_a_checkpoints_table() {
        let path = temp_db("migrate");
        {
            let mut j = Journal::open(&path, &site(), 1).unwrap();
            j.append(&clock(1), 1).unwrap();
            j.connection()
                .execute_batch(
                    "DROP TABLE checkpoints;
                     UPDATE meta SET value = '1' WHERE key = 'format';",
                )
                .unwrap();
        }
        let j = Journal::open(&path, &site(), 1).unwrap();
        assert_eq!(j.meta("format").unwrap(), "2");
        assert_eq!(j.read(10).unwrap().events, vec![clock(1)]);
        assert_eq!(j.latest_checkpoint().unwrap(), None);
    }

    #[test]
    fn a_new_checkpoint_replaces_the_older_one() {
        let path = temp_db("checkpoint-prune");
        let mut j = Journal::open(&path, &site(), 1).unwrap();
        j.append_with_checkpoint(&clock(1), 1, Some(&[1])).unwrap();
        j.append_with_checkpoint(&clock(2), 2, Some(&[2])).unwrap();
        let rows: i64 = j
            .connection()
            .query_row("SELECT COUNT(*) FROM checkpoints", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        let kept = j.latest_checkpoint().unwrap().unwrap();
        assert_eq!((kept.sequence, kept.state), (2, vec![2]));
    }

    #[test]
    fn a_damaged_checkpoint_row_is_refused() {
        let path = temp_db("bad-checkpoint-row");
        let mut j = Journal::open(&path, &site(), 1).unwrap();
        j.append_with_checkpoint(&clock(1), 1, Some(&[1, 2, 3]))
            .unwrap();
        j.connection()
            .execute("UPDATE checkpoints SET state_hash = 'zz'", [])
            .unwrap();
        assert!(
            j.latest_checkpoint()
                .unwrap_err()
                .to_string()
                .contains("state hash")
        );
        j.connection()
            .execute(
                "UPDATE checkpoints SET state_hash = '0000000000000001', sequence = -1",
                [],
            )
            .unwrap();
        assert!(
            j.latest_checkpoint()
                .unwrap_err()
                .to_string()
                .contains("sequence")
        );
        j.connection()
            .execute("UPDATE checkpoints SET sequence = 1, epoch = -1", [])
            .unwrap();
        assert!(
            j.latest_checkpoint()
                .unwrap_err()
                .to_string()
                .contains("epoch")
        );
    }

    #[test]
    fn errors_display_their_cause() {
        let e = JournalError::Event {
            sequence: 4,
            error: EventDecodeError::NotCanonical,
        };
        assert_eq!(
            e.to_string(),
            "journal event 4 is unreadable: event is not in canonical form"
        );
        assert_eq!(format_error("x").to_string(), "journal format error: x");
    }
}
