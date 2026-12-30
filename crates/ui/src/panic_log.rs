//! Never format the panic payload or use stderr (it may be a pipe).
use std::{cell::Cell, io::Write, panic, path::Path};

struct Entry {
    source: &'static str,
    line: u32,
    column: u32,
    message: &'static str,
}

impl Entry {
    fn capture(info: &panic::PanicHookInfo<'_>) -> Self {
        let (source, line, column) = info.location().map_or(("unknown", 0, 0), |loc| {
            let name = loc.file().rsplit(['/', '\\']).next().unwrap_or_default();
            let safe = name.len() <= 64
                && name.ends_with(".rs")
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c));
            (
                if safe { name } else { "unknown" },
                loc.line(),
                loc.column(),
            )
        });
        let message = crate::text::panic_message(info.payload_as_str());
        Self {
            source,
            line,
            column,
            message,
        }
    }

    fn save(self, path: &Path) -> std::io::Result<usize> {
        let mut line = [0; 160];
        let mut remaining = &mut line[..];
        writeln!(
            remaining,
            "{}:{}:{} {}",
            self.source, self.line, self.column, self.message
        )?;
        let unused = remaining.len();
        let mut file = crate::adapter::direct_open(path, true, true)?;
        file.try_lock()?;
        file.set_len(0)?;
        file.write(&line[..line.len() - unused])
    }
}

pub fn install(dir: &Path) {
    thread_local! {
        static WRITING: Cell<bool> = const { Cell::new(false) };
    }
    let path = dir.join("ui-panic.log");
    panic::set_hook(Box::new(move |info| {
        let _ = WRITING.try_with(|writing| {
            if !writing.replace(true) {
                let _ = Entry::capture(info).save(&path);
                writing.set(false);
            }
        });
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command, thread};

    #[test]
    fn concurrent_worker_panics_leave_one_record_and_keep_running() {
        let Some(dir) = std::env::var_os("UI_PANIC_STORM_DIR") else {
            let root = tempfile::tempdir().unwrap();
            let result = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "panic_log::tests::concurrent_worker_panics_leave_one_record_and_keep_running",
                ])
                .env("UI_PANIC_STORM_DIR", root.path())
                .output()
                .unwrap();
            assert!(result.status.success());
            let last = fs::read_to_string(root.path().join("ui-panic.log")).unwrap();
            assert!(last.ends_with("RefCell already borrowed\n"), "{last}");
            return;
        };
        let dir = Path::new(&dir);
        install(dir);
        const WORKERS: usize = 32;
        let start = std::sync::Barrier::new(WORKERS);
        thread::scope(|scope| {
            let workers: Vec<_> = (0..WORKERS)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        panic!("already borrowed: BorrowMutError");
                    })
                })
                .collect();
            for worker in workers {
                assert!(worker.join().is_err());
            }
        });
        let log = dir.join("ui-panic.log");
        let entry = fs::read_to_string(log).unwrap();
        assert!(entry.len() <= 160 && entry.lines().count() == 1);
        assert!(entry.ends_with("BorrowMutError\n"));
        // No queued writes can arrive after the workers have returned.
        assert!(
            thread::spawn(|| panic!("RefCell already borrowed"))
                .join()
                .is_err()
        );
    }

    #[test]
    fn fatal_panic_replaces_survived_worker_panic() {
        if let Some(dir) = std::env::var_os("UI_TWO_PANICS_DIR") {
            let dir = Path::new(&dir);
            install(dir);
            let worker = thread::spawn(|| panic!("already borrowed: BorrowMutError"));
            assert!(worker.join().is_err());
            // Observe the first record before the fatal panic replaces it.
            let log = dir.join("ui-panic.log");
            assert!(
                fs::read_to_string(log)
                    .unwrap()
                    .ends_with("BorrowMutError\n")
            );
            panic!("Callback Handler set while called");
        }
        let root = tempfile::tempdir().unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "panic_log::tests::fatal_panic_replaces_survived_worker_panic",
            ])
            .env("UI_TWO_PANICS_DIR", root.path())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(101));
        let last = fs::read_to_string(root.path().join("ui-panic.log")).unwrap();
        assert!(
            last.ends_with("Callback Handler set while called\n"),
            "{last}"
        );
        assert!(last.len() <= 160 && last.lines().count() == 1);
    }

    #[test]
    fn records_only_safe_diagnostics() {
        if let Some(dir) = std::env::var_os("UI_PANIC_TEST_DIR") {
            install(Path::new(&dir));
            if std::env::var_os("UI_PANIC_TEST_PRIVATE").is_some() {
                panic!(
                    "already borrowed: BorrowMutError\nsynthetic-private {}",
                    "x".repeat(8192)
                );
            }
            panic!("already borrowed: BorrowMutError");
        }
        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("ui-panic.log");
        let run = |private: bool| {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", "panic_log::tests::records_only_safe_diagnostics"])
                .env("UI_PANIC_TEST_DIR", root.path())
                .env_remove("UI_PANIC_TEST_PRIVATE");
            if private {
                child.env("UI_PANIC_TEST_PRIVATE", "1");
            }
            assert_eq!(child.output().unwrap().status.code(), Some(101));
        };
        assert_eq!(
            crate::text::panic_message(Some("Callback Handler set while called")),
            "Callback Handler set while called"
        );
        run(false);
        let first = fs::read_to_string(&log).unwrap();
        assert!(first.contains("panic_log.rs:") && first.contains("BorrowMutError"));
        run(true);
        let last = fs::read_to_string(&log).unwrap();
        assert!(last.len() <= 160 && last.lines().count() == 1);
        assert!(last.trim_end().ends_with("message withheld"));
        assert!(!last.contains("synthetic") && !last.contains("BorrowMutError"));
        assert!(!last.contains(['/', '\\']));
        // An unavailable file must not change the process exit status.
        let locked = fs::File::options().write(true).open(&log).unwrap();
        locked.try_lock().unwrap();
        run(false);
        drop(locked);
        assert_eq!(fs::read_to_string(log).unwrap(), last);
    }
}
