use super::{access::Access, security::*};
use std::{
    fs::{self, File},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::FromRawHandle,
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::SE_FILE_OBJECT, SE_DACL_PROTECTED},
    Storage::FileSystem::*,
};

fn direct(path: &Path) -> io::Result<()> {
    for p in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match p.symlink_metadata() {
            Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err(io::Error::other("Reparse point refused"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
pub fn state_dir(create_dir: bool) -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("Missing LOCALAPPDATA"))?;
    let path = base.join("Display2MQTT");
    ensure(&path, create_dir)?;
    Ok(path)
}
fn ensure(path: &Path, create_dir: bool) -> io::Result<()> {
    direct(path)?;
    let rules = Descriptor::private(&sid()?, FILE_ALL_ACCESS, true)?;
    if create_dir {
        let w = wide(path.as_os_str())?;
        // SAFETY: terminated directory name and descriptor live through creation.
        if let Err(e) = check(unsafe { CreateDirectoryW(w.as_ptr(), &rules.attributes()) })
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
    } else if !path.try_exists()? {
        return Ok(());
    }
    let dir = File::options()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let m = dir.metadata()?;
    if !m.is_dir() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("Invalid state directory"));
    }
    rules.verify(&dir, SE_FILE_OBJECT)?;
    for file in ["journal.json", "known-good.json", "watchdog.log"] {
        direct(&path.join(file))?
    }
    Ok(())
}

/// Create a folder using the same private descriptor and checks as the state directory.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    ensure(path, true)
}
fn create(path: &Path, rules: &Descriptor, extra: u32) -> io::Result<File> {
    let w = wide(path.as_os_str())?;
    // SAFETY: CREATE_NEW never opens an existing file. Both buffers are live,
    // with no sharing or template handle, and an explicit security descriptor.
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            GENERIC_WRITE | READ_CONTROL | extra,
            0,
            &rules.attributes(),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful CreateFileW transferred one file handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}
fn inspect(file: &File) -> io::Result<Access> {
    Descriptor::read(file, SE_FILE_OBJECT)?.access()
}

fn verify(expected: &Access, path: &Path) -> io::Result<()> {
    direct(path)?;
    if !expected.same_policy(&inspect(&File::open(path)?)?) {
        return Err(io::Error::other("Unexpected owner or access rules"));
    }
    Ok(())
}

fn source_file(path: &Path) -> io::Result<File> {
    direct(path)?;
    let source = File::open(path)?;
    // Copying a DACL does not carry over EFS encryption.
    crate::access::check_attributes(source.metadata()?.file_attributes())?;
    Ok(source)
}

fn create_checked(
    path: &Path,
    rules: &Descriptor,
    extra: u32,
    verify: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<File> {
    direct(path)?;
    let file = create(path, rules, extra)?;
    if let Err(error) = verify(&file) {
        drop(file);
        fs::remove_file(path)?;
        return Err(error);
    }
    Ok(file)
}

pub fn create_like(path: &Path, original: &Path) -> io::Result<File> {
    let source = source_file(original)?;
    let mut rules = Descriptor::read(&source, SE_FILE_OBJECT)?;
    rules.protect()?;
    create_checked(path, &rules, 0, |file| {
        if !rules.access()?.matches_backup(&inspect(file)?) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(())
    })
}

/// Keep the stage empty and exclusive until its inheritance matches the source.
pub fn create_stage(path: &Path, original: &Path) -> io::Result<File> {
    let source = source_file(original)?;
    let policy = Descriptor::read(&source, SE_FILE_OBJECT)?;
    let expected = policy.access()?;
    let mut frozen = Descriptor::read(&source, SE_FILE_OBJECT)?;
    frozen.protect()?;
    create_checked(path, &frozen, WRITE_DAC, |file| {
        policy.set_dacl(file, expected.control & SE_DACL_PROTECTED != 0)?;
        if !expected.same_policy(&inspect(file)?) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(())
    })
}

/// An error leaves both names in place. After a successful rename, false
/// means the settings are saved but their access rules could not be verified.
pub fn replace_config(path: &Path, stage: &Path) -> io::Result<bool> {
    if path.parent() != stage.parent() || path == stage {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let source = source_file(path)?;
    if source.metadata()?.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let expected = inspect(&source)?;
    drop(source);
    verify(&expected, stage)?;
    let from = wide(stage.as_os_str())?;
    let to = wide(path.as_os_str())?;
    // SAFETY: distinct live NUL-terminated sibling paths. No cross-volume
    // copy is permitted. Renaming keeps the verified stage's own descriptor.
    check(unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    })?;
    Ok(verify(&expected, path).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use windows_sys::Win32::Security::{INHERITED_ACE, SE_DACL_AUTO_INHERITED};

    fn tighten(dir: &Path) -> io::Result<()> {
        let parent = File::options()
            .access_mode(READ_CONTROL | WRITE_DAC)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)?;
        let user = sid()?;
        Descriptor::from_sddl(&format!("O:{user}D:P(A;OICI;FA;;;{user})"))?.set_dacl(&parent, true)
    }

    fn assert_policy(before: &Access, file: &File) -> io::Result<()> {
        let after = inspect(file)?;
        assert!(
            before.same_policy(&after),
            "{}",
            before.replacement_diagnostic(&after)
        );
        Ok(())
    }

    fn three_saves(dir: &Path, case: &str) -> io::Result<()> {
        create_private_dir(dir)?;
        ensure(dir, false)?;
        create_private_dir(dir)?;
        let path = dir.join("original");
        let stage = dir.join("stage");
        let private = |rights| Descriptor::private(&sid()?, rights, false);
        match case {
            "inherited" => fs::write(&path, [0])?,
            "auto" => {
                fs::write(&path, [0])?;
                let file = File::options()
                    .access_mode(READ_CONTROL | WRITE_DAC)
                    .open(&path)?;
                Descriptor::read(&file, SE_FILE_OBJECT)?.set_dacl(&file, false)?;
            }
            "protected" | "mixed" | "duplicated" => {
                let mut file = create(&path, &private(FILE_ALL_ACCESS)?, WRITE_DAC)?;
                if case != "protected" {
                    let mask = if case == "mixed" {
                        FILE_GENERIC_READ
                    } else {
                        FILE_ALL_ACCESS
                    };
                    private(mask)?.set_dacl(&file, false)?;
                }
                file.write_all(&[0])?;
            }
            _ => unreachable!(),
        }
        let baseline = inspect(&File::open(&path)?)?;
        let inherited = |entry: &crate::access::Entry| entry.flags & INHERITED_ACE as u8 != 0;
        assert_eq!(
            baseline.control & SE_DACL_PROTECTED != 0,
            case == "protected"
        );
        assert_eq!(
            baseline.entries.iter().filter(|e| inherited(e)).count(),
            if case == "protected" { 0 } else { 2 }
        );
        match case {
            "auto" | "inherited" => {
                assert_eq!(baseline.entries.len(), 2);
                assert_eq!(
                    baseline.control & SE_DACL_AUTO_INHERITED != 0,
                    case == "auto"
                );
            }
            "protected" => assert_eq!(baseline.entries.len(), 2),
            _ => {
                assert_eq!(baseline.entries.len(), 4);
                for (explicit, inherited) in
                    baseline.entries[..2].iter().zip(&baseline.entries[2..])
                {
                    assert!(explicit.sid == inherited.sid);
                    assert_eq!(explicit.mask == inherited.mask, case == "duplicated");
                }
            }
        }
        for save in 1..=3u8 {
            let backup = dir.join(format!("backup-{save}"));
            let mut file = create_stage(&stage, &path)?;
            assert_eq!(file.metadata()?.len(), 0);
            assert_policy(&baseline, &file)?;
            file.write_all(&[save])?;
            file.sync_all()?;
            drop(file);
            create_like(&backup, &path)?.write_all(&fs::read(&path)?)?;
            assert!(create_like(&backup, &path).is_err());
            let saved = inspect(&File::open(&backup)?)?;
            assert!(baseline.matches_backup(&saved));
            assert!(saved.entries.iter().all(|e| !inherited(e)));
            assert!(replace_config(&path, &stage)?, "{case} save {save}");
            assert!(!stage.exists());
            assert_eq!(fs::read(&path)?, [save]);
            assert_eq!(fs::read(&backup)?, [save - 1]);
            assert_policy(&baseline, &File::open(&path)?)?;
        }
        tighten(dir)?;
        let mut tightened = baseline;
        let user = private(FILE_ALL_ACCESS)?.access()?.owner;
        tightened.entries.retain(|e| !inherited(e) || e.sid == user);
        assert_policy(&tightened, &File::open(&path)?)
    }

    #[test]
    fn protected_replacement() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("display2mqtt-file-{}", std::process::id()));
        fs::create_dir(&root)?;
        for case in ["inherited", "auto", "protected", "mixed", "duplicated"] {
            three_saves(&root.join(case), case).unwrap_or_else(|e| panic!("{case}: {e}"));
        }
        fs::remove_dir_all(root)
    }

    #[test]
    fn refused_publication_keeps_both_files() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("display2mqtt-refusal-{}", std::process::id()));
        create_private_dir(&dir)?;
        let path = dir.join("original");
        let stage = dir.join("stage");
        fs::write(&path, b"old")?;
        create_stage(&stage, &path)?.write_all(b"new")?;
        let reader = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        assert!(replace_config(&path, &stage).is_err());
        drop(reader);
        assert_eq!(fs::read(&path)?, b"old");
        assert_eq!(fs::read(&stage)?, b"new");
        let original = fs::metadata(&path)?.permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly)?;
        let result = replace_config(&path, &stage);
        fs::set_permissions(&path, original)?;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&path)?, b"old");
        assert_eq!(fs::read(&stage)?, b"new");
        if std::os::windows::fs::symlink_file(&path, dir.join("link")).is_ok() {
            assert!(direct(&dir.join("link")).is_err());
        }
        fs::remove_dir_all(dir)
    }

    #[test]
    fn encrypted_original_refuses_stage_and_backup() -> io::Result<()> {
        // EFS can create a certificate for the user. Only exercise it on a
        // disposable hosted runner, never on a developer's Windows account.
        if std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted") {
            return Ok(());
        }
        let dir = std::env::temp_dir().join(format!("display2mqtt-efs-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("original");
        fs::write(&path, b"old")?;
        let name = wide(path.as_os_str())?;
        // SAFETY: the terminated name remains live and the synthetic file is closed.
        if let Err(e) = check(unsafe { EncryptFileW(name.as_ptr()) }) {
            fs::remove_dir_all(dir)?;
            if !matches!(
                e.raw_os_error().map(|code| code as u32),
                Some(
                    ERROR_NO_EFS
                        | ERROR_DIR_EFS_DISALLOWED
                        | ERROR_VOLUME_NOT_SUPPORT_EFS
                        | ERROR_EFS_DISABLED
                        | ERROR_ENCRYPTION_POLICY_DENIES_OPERATION
                )
            ) {
                return Err(e);
            }
            writeln!(
                io::stderr(),
                "EFS unavailable ({e}). Only the attribute test ran."
            )?;
            return Ok(());
        }
        assert_ne!(
            fs::metadata(&path)?.file_attributes() & FILE_ATTRIBUTE_ENCRYPTED,
            0
        );
        let stage = dir.join("stage");
        let backup = dir.join("backup");
        assert_eq!(
            create_stage(&stage, &path).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(
            create_like(&backup, &path).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(!stage.try_exists()? && !backup.try_exists()?);
        assert_eq!(fs::read(&path)?, b"old");
        fs::remove_dir_all(dir)
    }

    #[test]
    fn failed_check_removes_only_the_new_empty_copy() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("display2mqtt-copy-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("backup");
        let rules = Descriptor::private(&sid()?, FILE_ALL_ACCESS, false)?;
        let attempt = || {
            create_checked(&path, &rules, 0, |file| {
                assert_eq!(file.metadata()?.len(), 0);
                Err(io::ErrorKind::Unsupported.into())
            })
        };
        assert_eq!(attempt().unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(!path.try_exists()?);
        fs::write(&path, b"existing")?;
        assert_eq!(attempt().unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path)?, b"existing");
        fs::remove_dir_all(dir)
    }

    #[test]
    fn wrong_inheritance_refused_before_writing() -> io::Result<()> {
        let dir =
            std::env::temp_dir().join(format!("display2mqtt-inheritance-{}", std::process::id()));
        create_private_dir(&dir)?;
        let path = dir.join("original");
        fs::write(&path, b"old")?;
        let other = dir.join("other");
        create_private_dir(&other)?;
        tighten(&other)?;
        let stage = other.join("stage");
        assert_eq!(
            create_stage(&stage, &path).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert!(!stage.exists());
        assert_eq!(fs::read(&path)?, b"old");
        fs::remove_dir_all(dir)
    }
}
