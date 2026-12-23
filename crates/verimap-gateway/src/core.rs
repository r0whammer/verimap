//! The authority core: the shared domain [`Authority`] plus the durable
//! journal. Synchronous; the server calls it from blocking tasks.

use std::path::Path;

use verimap_domain::{
    Authority, CheckpointError, Command, CommandError, CommittedEvent, RestoreError, SceneStore,
    SiteFrame,
};

use crate::journal::{CHECKPOINT_INTERVAL, Journal, JournalError};

/// Epoch of a newly created session.
pub const NEW_SESSION_EPOCH: u32 = 1;

/// Why the core could not open.
#[derive(Debug)]
pub enum OpenError {
    /// The journal file could not be opened or read.
    Journal(JournalError),
    /// The shared reducer refused the recorded journal.
    Replay(RestoreError),
    /// Replay produced a different canonical state than was recorded.
    HashMismatch {
        /// Last recorded sequence.
        sequence: u64,
        /// Hash recorded with it.
        recorded: u64,
        /// Hash of the replayed state.
        replayed: u64,
    },
    /// A durable checkpoint could not be decoded.
    Checkpoint(CheckpointError),
}

impl core::fmt::Display for OpenError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Journal(e) => write!(f, "{e}"),
            Self::Replay(e) => write!(f, "journal replay failed: {e}"),
            Self::HashMismatch {
                sequence,
                recorded,
                replayed,
            } => write!(
                f,
                "replayed state at event {sequence} has hash {replayed:016x}, \
                 but {recorded:016x} was recorded"
            ),
            Self::Checkpoint(e) => write!(f, "durable checkpoint is unreadable: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// Why a command was not acknowledged.
#[derive(Debug)]
pub enum SubmitError {
    /// The authority refused the command; nothing was journaled.
    Rejected(CommandError),
    /// The event could not be made durable. It was discarded and the
    /// in-memory state was rebuilt from the journal; nothing changed.
    NotSaved(JournalError),
    /// The journal failed and could not be reloaded; the core refuses all
    /// commands until the gateway is restarted.
    Unavailable,
}

impl core::fmt::Display for SubmitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Rejected(e) => write!(f, "{e}"),
            Self::NotSaved(e) => write!(f, "the change was not saved: {e}"),
            Self::Unavailable => write!(
                f,
                "the journal could not be written or reloaded; restart the gateway"
            ),
        }
    }
}

impl std::error::Error for SubmitError {}

/// The single writer of one durable session.
#[derive(Debug)]
pub struct Core {
    authority: Authority,
    journal: Journal,
    journal_limit: usize,
    failed: bool,
}

impl Core {
    /// Opens or creates the journal at `path`, rebuilds the authority by
    /// replaying every recorded event through the shared reducer, and
    /// checks the canonical state hash recorded with the last event.
    pub fn open(path: &Path, site: &SiteFrame, journal_limit: usize) -> Result<Self, OpenError> {
        let journal = Journal::open(path, site, NEW_SESSION_EPOCH).map_err(OpenError::Journal)?;
        let authority = recover(&journal, journal_limit)?;
        Ok(Self {
            authority,
            journal,
            journal_limit,
            failed: false,
        })
    }

    /// The live authority. Its journal equals the durable journal whenever
    /// the core is not inside [`Core::submit`].
    pub fn authority(&self) -> &Authority {
        &self.authority
    }

    /// False once a storage failure could not be recovered from.
    pub fn is_healthy(&self) -> bool {
        !self.failed
    }

    /// Validates the command with the shared authority, journals the
    /// committed event durably, and returns it with the state hash after it.
    /// On any error the durable journal and the state are unchanged.
    pub fn submit(&mut self, command: Command) -> Result<(CommittedEvent, u64), SubmitError> {
        if self.failed {
            return Err(SubmitError::Unavailable);
        }
        self.authority
            .submit(command)
            .map_err(SubmitError::Rejected)?;
        let hash = self.authority.store().state_hash();
        // `submit` succeeded, so it journaled an event.
        let last = self.authority.journal().last().cloned();
        let event = last.ok_or(SubmitError::Unavailable)?;
        let checkpoint = event
            .sequence
            .is_multiple_of(CHECKPOINT_INTERVAL)
            .then(|| self.authority.store().canonical_bytes());
        if let Err(error) = self
            .journal
            .append_with_checkpoint(&event, hash, checkpoint.as_deref())
        {
            // Drop the undurable event by rebuilding from what is on disk.
            match recover(&self.journal, self.journal_limit) {
                Ok(authority) => self.authority = authority,
                Err(_) => {
                    // Keep reads at the last acknowledged head even if SQLite
                    // can no longer read the file. This prefix already passed
                    // the reducer, with the original authority's limit.
                    self.failed = true;
                    let previous = self.authority.journal().iter().rev().skip(1).rev();
                    self.authority = Authority::restore(
                        self.authority.store().site().clone(),
                        self.authority.store().epoch(),
                        self.authority.journal_limit(),
                        previous.cloned(),
                    )
                    .ok()
                    .ok_or(SubmitError::Unavailable)?;
                }
            }
            return Err(SubmitError::NotSaved(error));
        }
        Ok((event, hash))
    }
}

fn recover(journal: &Journal, journal_limit: usize) -> Result<Authority, OpenError> {
    let recorded = journal.read(journal_limit).map_err(OpenError::Journal)?;
    let authority = match journal.latest_checkpoint().map_err(OpenError::Journal)? {
        // A checkpoint past the journal's end means acknowledged events are
        // missing: `restore_from_checkpoint` refuses it below.
        Some(checkpoint) if checkpoint.epoch == recorded.epoch => {
            let store = SceneStore::from_canonical_bytes(recorded.site.clone(), &checkpoint.state)
                .map_err(OpenError::Checkpoint)?;
            if store.last_sequence() != checkpoint.sequence
                || store.state_hash() != checkpoint.state_hash
            {
                return Err(OpenError::HashMismatch {
                    sequence: checkpoint.sequence,
                    recorded: checkpoint.state_hash,
                    replayed: store.state_hash(),
                });
            }
            Authority::restore_from_checkpoint(store, journal_limit, recorded.events)
                .map_err(OpenError::Replay)?
        }
        _ => Authority::restore(
            recorded.site,
            recorded.epoch,
            journal_limit,
            recorded.events,
        )
        .map_err(OpenError::Replay)?,
    };
    if let Some(recorded) = recorded.head_hash {
        let replayed = authority.store().state_hash();
        if replayed != recorded {
            return Err(OpenError::HashMismatch {
                sequence: authority.store().last_sequence(),
                recorded,
                replayed,
            });
        }
    }
    Ok(authority)
}

#[cfg(test)]
pub(crate) mod tests {
    impl Core {
        pub(crate) fn journal(&self) -> &Journal {
            &self.journal
        }

        pub(crate) fn set_journal_limit(&mut self, limit: usize) {
            self.journal_limit = limit;
        }
    }
    use super::*;
    use crate::journal::tests::{site, temp_db};
    use verimap_domain::{ObjectId, Placement, ScenePoint, replay};

    pub(crate) fn marker(label: &str, x: i64) -> Command {
        Command::AddMarker {
            label: label.into(),
            position: ScenePoint::new(x, 0, 0).unwrap(),
            placement: Placement::GroundPlane,
        }
    }

    /// A mix of operator edits, clock steps, and an undo.
    pub(crate) fn script(n: u64) -> Vec<Command> {
        let mut commands = Vec::new();
        for i in 1..=n {
            commands.push(Command::AdvanceClock { to_tick: i });
            commands.push(marker(&format!("M{i}"), i64::try_from(i).unwrap() * 1000));
        }
        commands.push(Command::DeleteAnnotation {
            id: ObjectId::parse("id", "op:1").unwrap(),
            base_revision: 2,
        });
        commands.push(Command::UndoAnnotation {
            id: ObjectId::parse("id", "op:1").unwrap(),
            base_revision: 2 * n + 1,
        });
        commands
    }

    #[test]
    fn replay_of_the_durable_journal_equals_the_live_state() {
        let path = temp_db("replay-live");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        let mut hashes = Vec::new();
        for command in script(20) {
            let (event, hash) = core.submit(command).unwrap();
            assert_eq!(hash, core.authority().store().state_hash());
            hashes.push((event.sequence, hash));
        }
        let live = core.authority().store().clone();
        // Independent full replay of what SQLite holds.
        let recorded = core.journal().read(1000).unwrap();
        assert_eq!(recorded.events, core.authority().journal());
        let replayed = replay(recorded.site, recorded.epoch, &recorded.events).unwrap();
        assert_eq!(replayed, live);
        assert_eq!(recorded.head_hash, Some(live.state_hash()));
        // Every intermediate recorded hash matches a replayed prefix.
        for (sequence, hash) in hashes {
            let prefix = core.authority().replay_to(sequence).unwrap();
            assert_eq!(prefix.state_hash(), hash, "event {sequence}");
        }
        drop(core);
        let reopened = Core::open(&path, &site(), 1000).unwrap();
        assert_eq!(reopened.authority().store(), &live);
    }

    #[test]
    fn a_rejected_command_leaves_the_journal_unchanged() {
        let path = temp_db("rejected");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        core.submit(marker("A", 0)).unwrap();
        let before = core.journal().read(1000).unwrap();
        let hash = core.authority().store().state_hash();
        for bad in [
            marker("", 0),
            Command::DeleteAnnotation {
                id: ObjectId::parse("id", "op:1").unwrap(),
                base_revision: 99,
            },
            Command::AdvanceClock { to_tick: 0 },
        ] {
            let err = core.submit(bad).unwrap_err();
            assert!(matches!(err, SubmitError::Rejected(_)), "{err}");
        }
        assert_eq!(core.journal().read(1000).unwrap(), before);
        assert_eq!(core.authority().store().state_hash(), hash);
    }

    #[test]
    fn the_journal_bound_is_enforced() {
        let path = temp_db("bound");
        let mut core = Core::open(&path, &site(), 2).unwrap();
        core.submit(marker("A", 0)).unwrap();
        core.submit(marker("B", 1)).unwrap();
        let err = core.submit(marker("C", 2)).unwrap_err();
        assert!(
            matches!(
                err,
                SubmitError::Rejected(CommandError::JournalFull { limit: 2 })
            ),
            "{err}"
        );
        assert_eq!(core.journal().read(1000).unwrap().events.len(), 2);
        drop(core);
        // A journal longer than the configured bound does not open.
        let err = Core::open(&path, &site(), 1).unwrap_err();
        assert!(matches!(err, OpenError::Replay(_)), "{err}");
        assert_eq!(
            err.to_string(),
            "journal replay failed: the journal is longer than the limit (1 events)"
        );
    }

    #[test]
    fn a_failed_write_is_not_acknowledged_or_kept() {
        let path = temp_db("not-saved");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        core.submit(marker("A", 0)).unwrap();
        let hash = core.authority().store().state_hash();
        core.journal()
            .connection()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        let err = core.submit(marker("B", 1)).unwrap_err();
        assert!(matches!(err, SubmitError::NotSaved(_)), "{err}");
        assert!(err.to_string().starts_with("the change was not saved: "));
        assert_eq!(core.authority().store().state_hash(), hash);
        assert_eq!(core.authority().journal().len(), 1);
        assert!(core.is_healthy());
        // Writable again: the next command reuses the discarded sequence.
        core.journal()
            .connection()
            .execute_batch("PRAGMA query_only = OFF")
            .unwrap();
        let (event, _) = core.submit(marker("B", 1)).unwrap();
        assert_eq!(event.sequence, 2);
    }

    #[test]
    fn an_unrecoverable_journal_refuses_further_commands() {
        let path = temp_db("unavailable");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        core.submit(marker("A", 0)).unwrap();
        core.journal()
            .connection()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        // Reloading cannot succeed under this bound.
        core.set_journal_limit(0);
        assert!(matches!(
            core.submit(marker("B", 1)).unwrap_err(),
            SubmitError::NotSaved(_)
        ));
        assert!(!core.is_healthy());
        let err = core.submit(marker("C", 2)).unwrap_err();
        assert!(matches!(err, SubmitError::Unavailable));
        assert!(err.to_string().contains("restart the gateway"));
        assert!(
            SubmitError::Rejected(CommandError::NothingToChange)
                .to_string()
                .contains("changes nothing")
        );
    }

    #[test]
    fn a_tampered_journal_fails_the_hash_check() {
        let path = temp_db("tampered");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        core.submit(marker("A", 0)).unwrap();
        core.journal()
            .connection()
            .execute_batch("UPDATE events SET state_hash = '0000000000000001'")
            .unwrap();
        drop(core);
        let err = Core::open(&path, &site(), 1000).unwrap_err();
        assert!(matches!(
            err,
            OpenError::HashMismatch {
                sequence: 1,
                recorded: 1,
                ..
            }
        ));
        assert!(
            err.to_string()
                .contains("but 0000000000000001 was recorded")
        );
        let err = Core::open(Path::new("/nonexistent-dir/x/j.sqlite"), &site(), 10).unwrap_err();
        assert!(matches!(err, OpenError::Journal(_)));
        assert!(err.to_string().starts_with("journal storage error"));
    }

    /// Child half of the crash test: runs only when the parent sets the
    /// variable, commits events, reports the acknowledged hash, then aborts
    /// without any shutdown.
    #[test]
    fn crash_child() {
        let Ok(db) = std::env::var("VERIMAP_GATEWAY_CRASH_DB") else {
            return;
        };
        let mut core = Core::open(Path::new(&db), &site(), 1000).unwrap();
        let mut last = None;
        for command in script(25) {
            last = Some(core.submit(command).unwrap());
        }
        let (event, hash) = last.unwrap();
        println!("ACK {} {hash:016x}", event.sequence);
        std::process::abort();
    }

    #[test]
    fn a_crash_after_commit_recovers_every_acknowledged_event() {
        let path = temp_db("crash");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["core::tests::crash_child", "--exact", "--nocapture"])
            .env("VERIMAP_GATEWAY_CRASH_DB", &path)
            .output()
            .unwrap();
        assert!(!out.status.success(), "the child must abort");
        let stdout = String::from_utf8(out.stdout).unwrap();
        let ack = stdout
            .lines()
            .find_map(|l| l.strip_prefix("ACK "))
            .unwrap_or_else(|| panic!("no ACK in child output: {stdout}"));
        let (sequence, hash) = ack.split_once(' ').unwrap();
        let core = Core::open(&path, &site(), 1000).unwrap();
        let store = core.authority().store();
        assert_eq!(store.last_sequence().to_string(), sequence);
        assert_eq!(format!("{:016x}", store.state_hash()), hash);
        assert_eq!(store.last_sequence(), 52);
        // The recovered journal also equals an independent replay.
        let replayed = replay(site(), NEW_SESSION_EPOCH, core.authority().journal()).unwrap();
        assert_eq!(&replayed, store);
    }

    #[test]
    fn recovery_from_a_durable_checkpoint_matches_full_replay() {
        let path = temp_db("checkpoint");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        for to_tick in 1..=256 {
            core.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        core.submit(marker("Gate", 1000)).unwrap();
        let live = core.authority().store().clone();
        let checkpoint = core.journal().latest_checkpoint().unwrap().unwrap();
        assert_eq!(checkpoint.sequence, 256);
        drop(core);
        let core = Core::open(&path, &site(), 1000).unwrap();
        assert_eq!(core.authority().store(), &live);
        let replayed = replay(site(), NEW_SESSION_EPOCH, core.authority().journal()).unwrap();
        assert_eq!(&replayed, core.authority().store());
    }

    #[test]
    fn a_damaged_checkpoint_stops_startup() {
        let path = temp_db("bad-checkpoint");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        for to_tick in 1..=256 {
            core.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        core.journal()
            .connection()
            .execute("UPDATE checkpoints SET state = X'00'", [])
            .unwrap();
        drop(core);
        let err = Core::open(&path, &site(), 1000).unwrap_err();
        assert!(
            err.to_string().contains("durable checkpoint is unreadable"),
            "{err}"
        );
    }

    #[test]
    fn a_checkpoint_hash_mismatch_stops_startup() {
        let path = temp_db("checkpoint-hash");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        for to_tick in 1..=256 {
            core.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        core.journal()
            .connection()
            .execute("UPDATE checkpoints SET state_hash = '0000000000000000'", [])
            .unwrap();
        drop(core);
        let err = Core::open(&path, &site(), 1000).unwrap_err();
        assert!(err.to_string().contains("has hash"), "{err}");
    }

    #[test]
    fn a_checkpoint_sequence_mismatch_stops_startup() {
        let path = temp_db("checkpoint-sequence");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        for to_tick in 1..=256 {
            core.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        core.journal()
            .connection()
            .execute("UPDATE checkpoints SET sequence = 255", [])
            .unwrap();
        drop(core);
        let err = Core::open(&path, &site(), 1000).unwrap_err();
        assert!(
            matches!(err, OpenError::HashMismatch { sequence: 255, .. }),
            "{err}"
        );
    }

    #[test]
    fn a_journal_shorter_than_its_checkpoint_stops_startup() {
        let path = temp_db("checkpoint-ahead");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        for to_tick in 1..=256 {
            core.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        core.journal()
            .connection()
            .execute(
                "DELETE FROM events WHERE CAST(sequence AS INTEGER) > 100",
                [],
            )
            .unwrap();
        drop(core);
        // Acknowledged events are gone: do not serve the shorter scene.
        let err = Core::open(&path, &site(), 1000).unwrap_err();
        assert!(
            matches!(
                err,
                OpenError::Replay(RestoreError::CheckpointAhead {
                    sequence: 256,
                    journal: 100,
                })
            ),
            "{err}"
        );
    }

    #[test]
    fn a_foreign_checkpoint_falls_back_to_full_replay() {
        let path = temp_db("checkpoint-epoch");
        let mut core = Core::open(&path, &site(), 1000).unwrap();
        for to_tick in 1..=256 {
            core.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        let live = core.authority().store().clone();
        core.journal()
            .connection()
            .execute("UPDATE checkpoints SET epoch = 9", [])
            .unwrap();
        drop(core);
        let core = Core::open(&path, &site(), 1000).unwrap();
        assert_eq!(core.authority().store(), &live);
    }
}
