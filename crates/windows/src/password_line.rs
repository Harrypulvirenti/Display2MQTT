use std::io;

// Raw console mode delivers Ctrl+C as input. Keep echo disabled even on
// overflow until the user finishes or cancels the line.
pub(super) fn line(
    wide: &mut [u16],
    bytes: &mut [u8],
    next: impl FnMut(&mut u16) -> io::Result<()>,
) -> io::Result<usize> {
    use zeroize::Zeroize;
    let result = read(wide, bytes, next);
    wide.zeroize();
    result
}

fn read(
    wide: &mut [u16],
    bytes: &mut [u8],
    mut next: impl FnMut(&mut u16) -> io::Result<()>,
) -> io::Result<usize> {
    let mut len = 0;
    let mut overflow = false;
    loop {
        next(&mut wide[len])?;
        match wide[len] {
            3 => return Err(io::ErrorKind::Interrupted.into()),
            10 | 13 => break,
            _ if overflow => continue,
            8 => {
                len = len.saturating_sub(1);
                if len > 0
                    && (0xdc00..=0xdfff).contains(&wide[len])
                    && (0xd800..=0xdbff).contains(&wide[len - 1])
                {
                    len -= 1;
                }
            }
            _ if len + 1 == wide.len() => overflow = true,
            _ => len += 1,
        }
    }
    if overflow {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut used = 0;
    for c in char::decode_utf16(wide[..len].iter().copied()) {
        let c = c.map_err(|_| io::ErrorKind::InvalidData)?;
        if c.len_utf8() > bytes.len() - used {
            return Err(io::ErrorKind::InvalidData.into());
        }
        used += c.encode_utf8(&mut bytes[used..]).len();
    }
    Ok(used)
}

pub(super) fn raw_mode(mode: u32) -> u32 {
    use windows_sys::Win32::System::Console::*;
    mode & !(ENABLE_ECHO_INPUT
        | ENABLE_LINE_INPUT
        | ENABLE_PROCESSED_INPUT
        | ENABLE_VIRTUAL_TERMINAL_INPUT
        | ENABLE_MOUSE_INPUT
        | ENABLE_WINDOW_INPUT)
}

pub(super) fn prepare<T>(
    disable: impl FnOnce() -> io::Result<()>,
    flush: impl FnOnce() -> io::Result<()>,
    restore: impl FnOnce() -> io::Result<()>,
    remove: impl FnOnce() -> io::Result<()>,
    prompt: impl FnOnce() -> T,
) -> io::Result<T> {
    if let Err(e) = disable() {
        remove()?;
        return Err(e);
    }
    // Reading the console does not imply permission to discard queued input.
    if let Err(e) = flush() {
        return restore().and(remove()).and(Err(e));
    }
    Ok(prompt())
}

// Run all three steps even if the read or an earlier cleanup step failed.
// Never return a password when cleanup failed.
pub(super) fn finish<T>(
    result: io::Result<T>,
    flush: impl FnOnce() -> io::Result<()>,
    restore: impl FnOnce() -> io::Result<()>,
    remove: impl FnOnce() -> io::Result<()>,
) -> io::Result<T> {
    flush().and(restore()).and(remove()).and(result)
}

// A CR may be followed by the LF of the same line ending.
pub(super) fn tail(cr: bool, mut chars: impl Iterator<Item = (u16, u16)>) -> io::Result<()> {
    match chars.next() {
        None => Ok(()),
        Some((10, 1)) if cr && chars.next().is_none() => Ok(()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

// Physical Ctrl+C arrives as character 3 in raw mode. A control
// signal must not terminate the process while echo is disabled.
pub(super) fn keep_alive(event: u32) -> bool {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    matches!(event, CTRL_BREAK_EVENT | CTRL_C_EVENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wipe_after_console_input() {
        for end in [3, 13] {
            let mut input = [65, 66, end].into_iter();
            let mut wide = [0; 5];
            let _ = line(&mut wide, &mut [0; 5], |u| {
                *u = input.next().unwrap();
                Ok(())
            });
            assert!(wide.iter().all(|u| *u == 0));
        }
    }

    #[test]
    fn console_edit_cancel_and_limit() {
        let mut bytes = [0; 6];
        let mut run = |s: &str| {
            let mut input = s.encode_utf16();
            line(&mut [0; 8], &mut bytes, |unit| {
                *unit = input.next().ok_or(io::ErrorKind::UnexpectedEof)?;
                Ok(())
            })
        };
        assert_eq!(
            run("ab\u{3}").unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(run("123456789\r").is_err());
        assert!(run("🙂🙂\r").is_err());
        assert_eq!(run("a🙂\u{8}é\r").unwrap(), 3);
        assert!(bytes[..3] == *"aé".as_bytes());
    }
    #[test]
    fn break_keeps_prompt_alive() {
        use windows_sys::Win32::System::Console::*;
        assert!(keep_alive(CTRL_BREAK_EVENT));
        assert!(keep_alive(CTRL_C_EVENT));
        assert!(!keep_alive(CTRL_CLOSE_EVENT));
    }

    #[test]
    fn quiet_console_mode() {
        use windows_sys::Win32::System::Console::*;
        let unwanted = ENABLE_ECHO_INPUT
            | ENABLE_LINE_INPUT
            | ENABLE_PROCESSED_INPUT
            | ENABLE_VIRTUAL_TERMINAL_INPUT
            | ENABLE_MOUSE_INPUT
            | ENABLE_WINDOW_INPUT;
        assert_eq!(raw_mode(unwanted | ENABLE_INSERT_MODE), ENABLE_INSERT_MODE);
    }

    #[test]
    fn before_prompt_order() {
        use std::cell::RefCell;
        for (fail, expected) in [
            ("flush", &["disable", "flush", "restore", "remove"][..]),
            ("restore", &["disable", "flush", "restore", "remove"][..]),
            ("disable", &["disable", "remove"][..]),
            ("none", &["disable", "flush", "prompt"][..]),
        ] {
            let calls = RefCell::new(Vec::new());
            let step = |name| {
                calls.borrow_mut().push(name);
                if name == fail || (fail == "restore" && name == "flush") {
                    Err(io::Error::other("fixture"))
                } else {
                    Ok(())
                }
            };
            let result = prepare(
                || step("disable"),
                || step("flush"),
                || step("restore"),
                || step("remove"),
                || calls.borrow_mut().push("prompt"),
            );
            assert_eq!(calls.into_inner(), expected);
            assert_eq!(result.is_ok(), fail == "none");
        }
    }

    #[test]
    fn cleanup_order() {
        use std::cell::RefCell;
        for read in [
            Ok(1),
            Err(io::ErrorKind::InvalidData),
            Err(io::ErrorKind::Interrupted),
            Err(io::ErrorKind::UnexpectedEof),
        ] {
            for failure in ["none", "flush", "restore", "remove"] {
                let calls = RefCell::new(Vec::new());
                let step = |name| {
                    calls.borrow_mut().push(name);
                    if failure == name {
                        Err(io::Error::other("fixture"))
                    } else {
                        Ok(())
                    }
                };
                let result = finish(
                    read.map_err(io::Error::from),
                    || step("flush"),
                    || step("restore"),
                    || step("remove"),
                );
                assert_eq!(calls.into_inner(), ["flush", "restore", "remove"]);
                assert_eq!(result.is_ok(), read.is_ok() && failure == "none");
            }
        }
    }

    #[test]
    fn reject_paste_tail() {
        assert!(tail(false, std::iter::empty()).is_ok());
        assert!(tail(true, [(10, 1)].into_iter()).is_ok());
        for rest in [
            vec![(65, 1)],
            vec![(10, 1), (65, 1)],
            vec![(10, 2)],
            vec![(13, 1)],
        ] {
            assert!(tail(true, rest.into_iter()).is_err());
        }
        assert!(tail(false, [(10, 1)].into_iter()).is_err());
    }
}
