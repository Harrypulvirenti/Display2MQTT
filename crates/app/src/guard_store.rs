//! Only a guard about to write may quarantine a damaged journal.
//! An emergency extension can also run with no filesystem capability.
use display2mqtt_core::*;

pub struct GuardStore {
    file: Option<FileStorage>,
    #[cfg(feature = "sim")]
    blind: bool,
    #[cfg(feature = "sim")]
    cut: Option<(std::path::PathBuf, String)>,
}
impl GuardStore {
    pub fn unavailable() -> Self {
        Self {
            file: None,
            #[cfg(feature = "sim")]
            blind: false,
            #[cfg(feature = "sim")]
            cut: None,
        }
    }
    pub fn new(rt: &crate::runtime::Runtime) -> Self {
        Self {
            file: Some(FileStorage::new(rt.dir.clone())),
            #[cfg(feature = "sim")]
            blind: rt.watching
                && std::env::var("DISPLAY2MQTT_SIM_FAULT").as_deref() == Ok("blind-child"),
            #[cfg(feature = "sim")]
            cut: crate::sim::crash_marker(rt).map(|name| (rt.dir.join("cut"), name)),
        }
    }
    fn file(&self) -> Result<&FileStorage, StorageError> {
        self.file
            .as_ref()
            .ok_or(StorageError::Io(std::io::ErrorKind::PermissionDenied))
    }
}
impl Storage for GuardStore {
    fn journal_directory(&self) -> Option<&std::path::Path> {
        self.file.as_ref()?.journal_directory()
    }
    fn journal(&self) -> Result<Option<Journal>, StorageError> {
        #[cfg(feature = "sim")]
        if self.blind {
            return Err(StorageError::Io(std::io::ErrorKind::PermissionDenied));
        }
        self.file()?.inspect_journal()
    }
    fn write_journal(&self, j: &Journal) -> Result<(), StorageError> {
        self.file()?.write_journal(j)?;
        #[cfg(feature = "sim")]
        if let Some((path, name)) = &self.cut
            && matches!(
                (name.as_str(), j.state),
                ("recovering", JournalState::Recovering)
                    | ("extending", JournalState::Extending)
                    | ("committing", JournalState::Committing { .. })
            )
        {
            std::fs::write(path, []).unwrap();
            std::process::exit(42);
        }
        Ok(())
    }
    fn remove_journal(&self) -> Result<(), StorageError> {
        self.file()?.remove_journal()
    }
    fn known_good(&self) -> Result<Option<Snapshot>, StorageError> {
        self.file()?.known_good()
    }
    fn write_known_good(&self, s: &Snapshot) -> Result<(), StorageError> {
        self.file()?.write_known_good(s)
    }
}
