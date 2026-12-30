use crate::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionId(pub [u8; 16]);
impl TransitionId {
    pub(crate) fn random() -> Result<Self, StorageError> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| StorageError::Random)?;
        Ok(Self(bytes))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    Apply,
    RestorePrevious,
    RestoreKnownGood,
    Extend,
    Temporary,
    Confirm,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalState {
    Applying,
    Pending { deadline: Duration },
    // The verified decision is durable. Publishing known-good is idempotent.
    Committing { persisted: bool },
    Committed { persisted: bool },
    // This marker consumes the single automatic recovery before the first retry.
    Recovering,
    Extending,
    RolledBack,
    RecoveryFailed,
    Superseded,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub id: TransitionId,
    pub kind: TransitionKind,
    pub state: JournalState,
    pub previous: Snapshot,
    pub target: Snapshot,
    /// Last acceptance carried through a new switch while publication is blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpublished: Option<Snapshot>,
}
impl Journal {
    pub(crate) fn accepted(&self) -> Option<&Snapshot> {
        match self.state {
            JournalState::Committing { .. } => Some(&self.target),
            _ => self.unpublished.as_ref(),
        }
    }

    /// A standalone emergency marker has no restore history. Neither empty
    /// snapshot is a plan. The marker is removed when extension finishes.
    pub(crate) fn extension() -> Result<Self, StorageError> {
        Ok(Self {
            id: TransitionId::random()?,
            kind: TransitionKind::Extend,
            unpublished: None,
            state: JournalState::Extending,
            previous: Snapshot {
                outputs: Vec::new(),
            },
            target: Snapshot {
                outputs: Vec::new(),
            },
        })
    }
}
impl Snapshot {
    /// The intended layout can have unknown preferences until activation.
    /// Only a captured read-back can become the committed snapshot.
    pub fn from_plan(plan: &Plan, source: &Topology) -> Result<Self, PlanError> {
        plan.check_current(source)
            .map_err(|_| PlanError::SnapshotMissing)?;
        let mut desired = source.clone();
        for output in &mut desired.outputs {
            output.active = plan
                .outputs()
                .iter()
                .find(|v| v.key == output.key)
                .map(|v| v.state.clone());
        }
        Self::from_layout(&desired)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError {
    Io(io::ErrorKind),
    Corrupt,
    Random,
    TooLarge,
    Panicked,
    PublicationPending,
    /// Both closing and removing the entry failed. A new process may restore again.
    JournalMayReplay,
}
impl From<io::Error> for StorageError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.kind())
    }
}
pub trait Storage {
    /// Stable location shared by successive stores for the same journal.
    fn journal_directory(&self) -> Option<&std::path::Path> {
        None
    }
    fn journal(&self) -> Result<Option<Journal>, StorageError>;
    fn inspect_journal(&self) -> Result<Option<Journal>, StorageError> {
        self.journal()
    }
    fn remove_journal(&self) -> Result<(), StorageError>;
    fn write_journal(&self, j: &Journal) -> Result<(), StorageError>;
    fn known_good(&self) -> Result<Option<Snapshot>, StorageError>;
    fn write_known_good(&self, s: &Snapshot) -> Result<(), StorageError>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<T> {
    schema_version: u32,
    data: T,
}
const LIMIT: u64 = 1024 * 1024;
/// Writers and quarantine operations must hold the shared transition lock.
pub struct FileStorage(PathBuf);
impl FileStorage {
    pub fn new(directory: PathBuf) -> Self {
        Self(directory)
    }
    fn read<T: DeserializeOwned>(
        &self,
        name: &str,
        quarantine: bool,
        valid: impl FnOnce(&T) -> bool,
    ) -> Result<Option<T>, StorageError> {
        let path = self.0.join(name);
        let file = match fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 <= LIMIT
            && let Ok(Record {
                schema_version: 1,
                data,
            }) = serde_json::from_slice(&bytes)
            && valid(&data)
        {
            return Ok(Some(data));
        }
        if quarantine {
            fs::rename(path, self.sibling(name, "corrupt")?)?;
        }
        Err(StorageError::Corrupt)
    }
    /// Validate the complete journal without moving invalid files.
    pub fn inspect_journal(&self) -> Result<Option<Journal>, StorageError> {
        self.read("journal.json", false, valid_journal)
    }
    fn sibling(&self, name: &str, suffix: &str) -> Result<PathBuf, StorageError> {
        let tag = u128::from_le_bytes(TransitionId::random()?.0);
        Ok(self.0.join(format!("{name}.{tag:x}.{suffix}")))
    }
    fn write(&self, name: &str, data: &impl Serialize) -> Result<(), StorageError> {
        let bytes = serde_json::to_vec(&Record {
            schema_version: 1,
            data,
        })
        .map_err(|_| StorageError::Corrupt)?;
        if bytes.len() as u64 > LIMIT {
            return Err(StorageError::TooLarge);
        }
        fs::create_dir_all(&self.0)?;
        let tmp = self.sibling(name, "tmp")?;
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, self.0.join(name))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        Ok(result?)
    }
}
fn valid_journal(j: &Journal) -> bool {
    if let Some(s) = &j.unpublished
        && (!s.valid_layout()
            || !s.has_preferences()
            || j.kind == TransitionKind::Extend
            || matches!(
                j.state,
                JournalState::Committing { .. } | JournalState::Committed { .. }
            ))
    {
        return false;
    }
    if j.kind == TransitionKind::Extend {
        return j.state == JournalState::Extending
            && j.previous.outputs.is_empty()
            && j.target.outputs.is_empty();
    }
    let interactive = matches!(j.kind, TransitionKind::Temporary | TransitionKind::Confirm);
    let consistent = match j.state {
        JournalState::Pending { .. } => interactive,
        JournalState::Applying => !interactive,
        JournalState::Committing { .. } | JournalState::Committed { .. } => {
            j.kind != TransitionKind::Temporary && j.target.has_preferences()
        }
        _ => true,
    };
    consistent
        && j.previous.valid_layout()
        && j.previous.has_preferences()
        && j.target.valid_layout()
}

impl Storage for FileStorage {
    fn journal_directory(&self) -> Option<&std::path::Path> {
        Some(&self.0)
    }
    fn inspect_journal(&self) -> Result<Option<Journal>, StorageError> {
        FileStorage::inspect_journal(self)
    }
    fn remove_journal(&self) -> Result<(), StorageError> {
        let path = self.0.join("journal.json");
        // An unreadable entry may be damaged. Keep the evidence out of
        // the recovery path when closing a verified layout.
        if self.inspect_journal().is_err() && path.is_file() {
            return Ok(fs::rename(
                path,
                self.sibling("journal.json", "unreadable")?,
            )?);
        }
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    fn journal(&self) -> Result<Option<Journal>, StorageError> {
        self.read("journal.json", true, valid_journal)
    }
    fn write_journal(&self, j: &Journal) -> Result<(), StorageError> {
        // Guards use non-mutating reads, even when retired. Preserve the
        // evidence before fallback recovery overwrites a malformed record.
        if matches!(self.inspect_journal(), Err(StorageError::Corrupt)) {
            fs::rename(
                self.0.join("journal.json"),
                self.sibling("journal.json", "corrupt")?,
            )?;
        }
        self.write("journal.json", j)
    }
    fn known_good(&self) -> Result<Option<Snapshot>, StorageError> {
        self.read("known-good.json", true, |snapshot: &Snapshot| {
            snapshot.valid_layout() && snapshot.has_preferences()
        })
    }
    fn write_known_good(&self, s: &Snapshot) -> Result<(), StorageError> {
        self.write("known-good.json", s)
    }
}

// A fresh engine must still see this process's failed marker or close.
// Only the exact id and phase left on disk may inherit the decision.
// The transition lock serializes each directory. Never hold the mutex over IO.
struct PendingWrite {
    directory: Option<PathBuf>,
    id: TransitionId,
    disk: JournalState,
    intended: JournalState,
}
static PENDING: std::sync::Mutex<Vec<PendingWrite>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn pending_write(
    store: &dyn Storage,
    current: Option<&Journal>,
) -> Option<JournalState> {
    let dir = store.journal_directory();
    let mut entries = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = None;
    entries.retain(|entry| {
        if entry.directory.as_deref() != dir {
            return true;
        }
        let Some(j) = current.filter(|j| j.id == entry.id) else {
            // In-memory stores have no shared directory. Match by random id only.
            return dir.is_none();
        };
        if j.state != entry.disk {
            return false;
        }
        state = Some(entry.intended);
        true
    });
    state
}

pub(crate) fn record_write(store: &dyn Storage, j: &Journal, failed_from: Option<JournalState>) {
    let directory = store.journal_directory().map(PathBuf::from);
    let mut entries = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let mut source = failed_from;
    entries.retain(|e| {
        if e.directory != directory || (directory.is_none() && e.id != j.id) {
            return true;
        }
        // Several writes can fail in succession. Keep the original disk phase.
        if e.id == j.id && source == Some(e.intended) {
            source = Some(e.disk);
        }
        false
    });
    if let Some(disk) = source {
        entries.push(PendingWrite {
            directory,
            id: j.id,
            disk,
            intended: j.state,
        });
    }
}
