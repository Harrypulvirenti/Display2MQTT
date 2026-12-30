//! Process startup and the interactive user's Run key.
use crate::security::wide;
use std::{io, os::windows::process::CommandExt, process::Command};
use windows_sys::Win32::{
    Foundation::*,
    System::{Console::*, Registry::*, Threading::CREATE_NO_WINDOW},
};

const STANDARD: [STD_HANDLE; 3] = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];

/// Call once before starting threads or children. Even a child with null
/// stdio would otherwise inherit the caller's pipe writers as extra handles.
pub fn isolate_stdio() -> io::Result<()> {
    for id in STANDARD {
        // SAFETY: query only the three standard slots. The process owns the handles.
        clear_inheritance(unsafe { GetStdHandle(id) })?;
    }
    Ok(())
}

fn clear_inheritance(handle: HANDLE) -> io::Result<()> {
    // A windowed program can start without associated standard handles.
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Ok(());
    }
    // SAFETY: Windows checks the handle value. Change only the inheritance
    // bit without closing or replacing the process's standard stream.
    match crate::security::check(unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) }) {
        // GetStdHandle does not validate the slot. A stale value cannot be inherited.
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_HANDLE as i32) => Ok(()),
        result => result,
    }
}

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Display2MQTT";

pub fn hide(command: &mut Command) {
    command.creation_flags(CREATE_NO_WINDOW);
}
pub fn read() -> io::Result<Option<String>> {
    let key = wide(KEY.as_ref())?;
    let name = wide(NAME.as_ref())?;
    let mut data = [0u16; 261];
    let mut bytes = size_of_val(&data) as u32;
    // SAFETY: terminated names, writable aligned buffer and its capacity in bytes.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match rc {
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS if bytes >= 2 && bytes.is_multiple_of(2) => {
            let value = &data[..bytes as usize / 2 - 1];
            if !value.contains(&0) {
                return String::from_utf16(value)
                    .map(Some)
                    .map_err(io::Error::other);
            }
            Err(io::ErrorKind::InvalidData.into())
        }
        _ => Err(io::Error::from_raw_os_error(rc as i32)),
    }
}
pub fn write(value: Option<&str>) -> io::Result<()> {
    let key = wide(KEY.as_ref())?;
    let name = wide(NAME.as_ref())?;
    let rc = if let Some(value) = value {
        let data = wide(value.as_ref())?;
        if data.len() > 261 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: all buffers live and terminated, byte count includes the NUL.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        }
    } else {
        // SAFETY: only the named value is removed. Both names live through the call.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    };
    if rc == ERROR_SUCCESS || (value.is_none() && rc == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(rc as i32))
    }
}

/// Resolve both spellings through the filesystem, including case-sensitive directories.
pub fn same_file(registered: &std::path::Path, current: &std::path::Path) -> io::Result<bool> {
    use std::{fs::File, os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };

    fn identity(file: &File) -> io::Result<(u64, [u8; 16])> {
        let mut id = FILE_ID_INFO::default();
        // SAFETY: the open file outlives the query and FileIdInfo fills exactly FILE_ID_INFO.
        crate::security::check(unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut id).cast(),
                size_of_val(&id) as u32,
            )
        })?;
        Ok((id.VolumeSerialNumber, id.FileId.Identifier))
    }
    let a = File::open(registered)?;
    let b = File::open(current)?;
    Ok(identity(&a)? == identity(&b)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        process::Stdio,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn absent_standard_handles_are_harmless() {
        clear_inheritance(std::ptr::null_mut()).unwrap();
        clear_inheritance(INVALID_HANDLE_VALUE).unwrap();
    }

    #[test]
    fn stale_standard_handle_is_harmless() {
        // A synthetic value, never opened or closed by this test.
        let stale = std::ptr::without_provenance_mut(0x7fff_fffc);
        let mut flags = 0;
        // SAFETY: Windows checks the handle value and flags is writable.
        let error =
            crate::security::check(unsafe { GetHandleInformation(stale, &mut flags) }).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(ERROR_INVALID_HANDLE as i32));
        clear_inheritance(stale).unwrap();
    }

    fn helper(role: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "startup::tests::pipe_helper", "--nocapture"])
            .env("DISPLAY2MQTT_PIPE_TEST", role);
        cmd
    }

    // Only the isolated helper changes its process's standard handles.
    #[test]
    fn pipe_helper() {
        let role = std::env::var("DISPLAY2MQTT_PIPE_TEST");
        match role.as_deref() {
            Err(_) => return,
            Ok("flags") => {
                let flags = || {
                    STANDARD.map(|id| {
                        let mut value = 0;
                        // SAFETY: this helper owns the three open pipes throughout the query.
                        crate::security::check(unsafe {
                            GetHandleInformation(GetStdHandle(id), &mut value)
                        })
                        .unwrap();
                        value
                    })
                };
                let before = flags();
                assert!(before.iter().all(|f| f & HANDLE_FLAG_INHERIT != 0));
                isolate_stdio().unwrap();
                assert_eq!(flags(), before.map(|f| f & !HANDLE_FLAG_INHERIT));
                println!("checked all three standard handles");
                return;
            }
            Ok("cli") => isolate_stdio().unwrap(),
            Ok("unfixed") | Ok("launcher") => (),
            Ok("daemon") => {
                let port: u16 = std::env::var("DISPLAY2MQTT_PIPE_PORT")
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(20)))
                    .unwrap();
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                stream.write_all(&byte).unwrap();
                return;
            }
            _ => panic!("unexpected helper role"),
        }
        let launcher = role.as_deref() == Ok("launcher");
        let mut cmd = helper(if launcher { "daemon" } else { "launcher" });
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if launcher {
            // The test controls this detached Windows process over the loopback socket.
            drop(cmd.spawn().unwrap());
        } else {
            assert!(cmd.status().unwrap().success());
        }
    }

    #[test]
    fn only_inheritance_is_cleared_on_all_three_pipes() {
        let out = helper("flags").stdin(Stdio::piped()).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("checked all three standard handles")
        );
    }

    #[test]
    fn piped_command_reaches_eof_with_live_grandchild() {
        // Same process tree both times. Without isolation EOF must wait for
        // the grandchild, even though its own standard output goes to NUL.
        assert!(!eof_while_alive("unfixed"));
        assert!(eof_while_alive("cli"), "grandchild retained a pipe writer");
    }

    fn eof_while_alive(role: &str) -> bool {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut child = helper(role)
            .env(
                "DISPLAY2MQTT_PIPE_PORT",
                listener.local_addr().unwrap().port().to_string(),
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < end => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("grandchild did not connect: {e}"),
            }
        };
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "command did not exit");
            thread::sleep(Duration::from_millis(10));
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        let result = rx.recv_timeout(Duration::from_secs(3));
        // Prove the grandchild was alive at EOF, then let it exit even on failure.
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.write_all(&[1]).unwrap();
        let mut reply = [0];
        stream.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [1]);
        let early = result.is_ok();
        let out = result
            .unwrap_or_else(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap())
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        early
    }
}
