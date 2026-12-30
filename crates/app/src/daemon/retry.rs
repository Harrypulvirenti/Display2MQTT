use std::{io, time::Duration};

fn transient(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    // Win32 sharing and lock violations may map to PermissionDenied.
    (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)))
        || matches!(
            e.kind(),
            NotFound | Interrupted | WouldBlock | TimedOut | ResourceBusy
        )
}
pub(super) fn attempt<T>(
    mut op: impl FnMut() -> io::Result<T>,
    mut pause: impl FnMut(Duration) -> bool,
) -> io::Result<T> {
    for secs in [1, 2, 4, 8, 15] {
        match op() {
            Err(e) if transient(&e) && pause(Duration::from_secs(secs)) => (),
            result => return result,
        }
    }
    op()
}
#[test]
fn short_file_errors_only() {
    let mut waits = vec![];
    let mut calls = 0;
    let result = attempt(
        || {
            calls += 1;
            if calls == 3 {
                Ok(())
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        },
        |delay| {
            waits.push(delay.as_secs());
            true
        },
    );
    assert!(result.is_ok());
    assert_eq!(waits, [1, 2]);
    assert!(!transient(&io::ErrorKind::PermissionDenied.into()));
    assert!(!transient(&io::Error::other("unexpected owner")));
    assert!(!transient(&io::ErrorKind::InvalidData.into()));
    waits.clear();
    let _ = attempt::<()>(
        || Err(io::ErrorKind::Interrupted.into()),
        |delay| {
            waits.push(delay.as_secs());
            true
        },
    );
    assert_eq!(waits, [1, 2, 4, 8, 15]);
    let mut calls = 0;
    let _ = attempt::<()>(
        || {
            calls += 1;
            Err(io::ErrorKind::TimedOut.into())
        },
        |_| false,
    );
    assert_eq!(calls, 1);
}
