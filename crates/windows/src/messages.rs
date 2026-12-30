use windows_sys::Win32::UI::WindowsAndMessaging::*;
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Allow,
    Stop,
    Refresh,
    Handled,
    Default,
}
pub(crate) fn action(msg: u32, param: usize) -> Action {
    use Action::*;
    match msg {
        WM_QUERYENDSESSION => Allow,
        WM_ENDSESSION if param != 0 => Stop,
        WM_ENDSESSION | WM_CLOSE => Handled,
        WM_DISPLAYCHANGE | WM_DEVICECHANGE | WM_WTSSESSION_CHANGE => Refresh,
        WM_POWERBROADCAST => match param as u32 {
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Refresh,
            PBT_APMSUSPEND => Handled,
            _ => Default,
        },
        _ => Default,
    }
}
#[test]
fn shutdown_and_notifications() {
    use Action::*;
    assert_eq!(action(WM_QUERYENDSESSION, 0), Allow);
    assert_eq!(action(WM_ENDSESSION, 0), Handled);
    assert_eq!(action(WM_ENDSESSION, 1), Stop);
    for msg in [WM_DISPLAYCHANGE, WM_DEVICECHANGE, WM_WTSSESSION_CHANGE] {
        assert_eq!(action(msg, 0), Refresh);
    }
    assert_eq!(
        action(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC as usize),
        Refresh
    );
    assert_eq!(action(WM_POWERBROADCAST, PBT_APMSUSPEND as usize), Handled);
}

pub(crate) fn handled_result(msg: u32) -> isize {
    isize::from(matches!(msg, WM_DEVICECHANGE | WM_POWERBROADCAST))
}
#[test]
fn grant_device_changes() {
    assert_eq!(handled_result(WM_DEVICECHANGE), 1);
    assert_eq!(handled_result(WM_POWERBROADCAST), 1);
    assert_eq!(handled_result(WM_DISPLAYCHANGE), 0);
}
