//! Per-user generic credentials, local to this PC.
use crate::password_line;
use crate::security::{check, wide};
use std::{
    io::{self, Read},
    os::windows::io::{AsHandle, AsRawHandle},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, HANDLE},
    Security::Credentials::*,
    Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType},
    System::Console::*,
};
use zeroize::Zeroize;

fn target(id: &str) -> io::Result<Vec<u16>> {
    wide(format!("Display2MQTT/MQTT/{id}").as_ref())
}

pub fn write(id: &str, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut name = target(id)?;
    let entry = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlob: bytes.as_ptr().cast_mut(),
        CredentialBlobSize: bytes.len() as u32,
        ..Default::default()
    };
    // SAFETY: CredWriteW takes input only. Name is terminated and both
    // buffers remain live for the call. Size is in bytes.
    check(unsafe { CredWriteW(&entry, 0) })
}

fn found(result: io::Result<()>) -> io::Result<bool> {
    match result {
        Err(e) if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) => Ok(false),
        other => other.map(|()| true),
    }
}
pub fn clear(id: &str) -> io::Result<()> {
    let name = target(id)?;
    // SAFETY: live terminated target, generic credential and reserved flags zero.
    found(check(unsafe {
        CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0)
    }))
    .map(|_| ())
}

struct Entry(*mut CREDENTIALW);
impl Drop for Entry {
    fn drop(&mut self) {
        // SAFETY: this is the single allocation returned by CredReadW.
        unsafe { CredFree(self.0.cast()) }
    }
}
pub fn read(id: &str, out: &mut [u8]) -> io::Result<Option<usize>> {
    let name = target(id)?;
    let mut ptr = null_mut();
    // SAFETY: terminated target and writable output for the allocated entry.
    if !found(check(unsafe {
        CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr)
    }))? {
        return Ok(None);
    }
    let entry = Entry(ptr);
    // SAFETY: successful CredReadW returned an owned CREDENTIALW.
    let header = unsafe { &*entry.0 };
    let n = header.CredentialBlobSize as usize;
    if n == 0 || n > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize || header.CredentialBlob.is_null() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: Windows supplies n bytes inside the live allocation. Only this
    // function accesses the blob, which is separate from the header and out.
    let blob = unsafe { std::slice::from_raw_parts_mut(header.CredentialBlob, n) };
    if let Some(buf) = out.get_mut(..n) {
        buf.copy_from_slice(blob);
    }
    blob.zeroize();
    if n > out.len() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(Some(n))
}

// Peek only a bounded set. A full buffer may conceal more text.
fn check_tail(handle: HANDLE, cr: bool) -> io::Result<()> {
    let mut records = [INPUT_RECORD::default(); 64];
    let mut count = 0;
    // SAFETY: writable array of the stated record count and separate count output.
    let peek = check(unsafe {
        PeekConsoleInputW(
            handle,
            records.as_mut_ptr(),
            records.len() as u32,
            &mut count,
        )
    });
    let result = peek.and_then(|_| {
        if count as usize >= records.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let chars = records[..count as usize].iter().filter_map(|record| {
            if u32::from(record.EventType) != KEY_EVENT {
                return None;
            }
            // SAFETY: KEY_EVENT selects KeyEvent and the W call supplies UnicodeChar.
            let (down, ch, repeats) = unsafe {
                let key = &record.Event.KeyEvent;
                (key.bKeyDown, key.uChar.UnicodeChar, key.wRepeatCount)
            };
            (down != 0 && ch != 0).then_some((ch, repeats))
        });
        password_line::tail(cr, chars)
    });
    // SAFETY: exclusive stack array of plain, zero-valid Win32 records.
    // No references or destructors. Wipe even unexamined characters.
    unsafe { zeroize::zeroize_flat_type(&mut records) };
    result
}

fn flush(handle: HANDLE) -> io::Result<()> {
    // SAFETY: borrowed console input handle. Discard only queued records.
    check(unsafe { FlushConsoleInputBuffer(handle) })
}
fn restore(handle: HANDLE, mode: u32) -> io::Result<()> {
    // SAFETY: the saved mode belongs to this process's console stdin.
    check(unsafe { SetConsoleMode(handle, mode) })
}

// The CLI has one prompt. A control thread must never borrow the prompt's stack.
static SAVED_MODE: AtomicU32 = AtomicU32::new(0);
extern "system" fn control(event: u32) -> i32 {
    if password_line::keep_alive(event) {
        return 1;
    }
    if matches!(
        event,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        // Best effort only. Windows may already have torn down the console.
        // SAFETY: query the process standard input without taking ownership.
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let _ = flush(handle);
        let _ = restore(handle, SAVED_MODE.load(Ordering::Acquire));
    }
    0
}
fn handler(add: bool) -> io::Result<()> {
    // SAFETY: static callback with the documented ABI, no borrowed state.
    check(unsafe { SetConsoleCtrlHandler(Some(control), add.into()) })
}

struct Mode(HANDLE, u32);
impl Mode {
    fn finish<T>(&self, result: io::Result<T>) -> io::Result<T> {
        password_line::finish(
            result,
            || flush(self.0),
            || restore(self.0, self.1),
            || handler(false),
        )
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        let _ = self.finish(Ok(()));
    }
}

pub fn input(out: &mut [u8], prompt: impl FnOnce()) -> io::Result<usize> {
    let stdin = io::stdin();
    let handle = stdin.as_raw_handle();
    let mut mode = 0;
    // SAFETY: borrowed standard handle and writable mode output.
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        // SAFETY: query only. Refuse an unknown or inaccessible console.
        if !matches!(
            unsafe { GetFileType(handle) },
            FILE_TYPE_DISK | FILE_TYPE_PIPE
        ) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        // Avoid leaving a copy in Rust's shared buffered stdin.
        let mut file = std::fs::File::from(stdin.as_handle().try_clone_to_owned()?);
        for i in 0..out.len() {
            if file.read(&mut out[i..=i])? == 0 {
                return Ok(i);
            }
            if out[i] == b'\n' {
                return Ok(i + 1);
            }
        }
        return Ok(out.len());
    }
    let raw = password_line::raw_mode(mode);
    SAVED_MODE.store(mode, Ordering::Release);
    handler(true)?;
    let guard = password_line::prepare(
        || {
            // SAFETY: the same open console input handle and its modified mode.
            check(unsafe { SetConsoleMode(handle, raw) })
        },
        || flush(handle),
        || restore(handle, mode),
        || handler(false),
        || {
            let guard = Mode(handle, mode);
            prompt();
            guard
        },
    )?;
    let mut units = vec![0u16; out.len() + 1];
    let mut cr = false;
    let result = password_line::line(&mut units, out, |unit| {
        let mut count = 0;
        // SAFETY: one writable UTF-16 unit, separate count, no input control.
        check(unsafe {
            ReadConsoleW(
                handle,
                std::ptr::from_mut(unit).cast(),
                1,
                &mut count,
                null(),
            )
        })?;
        if count != 1 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        cr = *unit == 13;
        Ok(())
    })
    .and_then(|n| check_tail(handle, cr).map(|_| n));
    let result = guard.finish(result);
    std::mem::forget(guard);
    result
}
