# Windows display backend

`WindowsBackend` implements the synchronous core trait. The engine owns transition ordering,
verification, retries after an apply, snapshots and recovery. Tests use synthetic calls on macOS and read-only probes on Windows.

## Win32 contracts

The links below point to Microsoft Learn unless marked SDK. The field mappings and flags
are documented. Driver acceptance still requires hardware validation.

* [Sizing](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdisplayconfigbuffersizes)
  and [query](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-querydisplayconfig)
  use QDC_ALL_PATHS, no virtual flags and a null topology ID. Repeat both calls on
  ERROR_INSUFFICIENT_BUFFER, at most four attempts as in the trial. Use returned counts.
* [Path flags](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_path_info),
  [source](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_path_source_info)
  and [target](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_path_target_info)
  define active bit 1, availability, adapter and endpoint IDs, full-width legacy indices
  and the invalid index 0xffffffff. Check both endpoints against the
  [mode tag and owner](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_mode_info).
  Keep alternate routes internally. A single target produces a single output.
* [Source mode](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_source_mode)
  supplies position, desktop size and [pixel format](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_pixelformat).
  The desktop at the origin is primary. Preserve [rotation](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_rotation)
  and [scaling](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_scaling).
  Core has no custom scaling representation, so an unsupported value stops the read.
  [Target mode](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_target_mode)
  contains [signal fields](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_video_signal_info)
  including both sync ratios, pixel clock, active and total size, standard and
  [scan order](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_scanline_ordering).
  Target vSync takes precedence over path refresh. The v1 codec stores named fields in
  the order in timing.rs, including desktop dimensions and preferences. It rejects
  incompatible or malformed stored values. A captured signal must also fit the effective
  rotation, scaling and desktop. Its pixel clock and horizontal rate must agree with
  the reported refresh and total dimensions within 0.5%. This covers nominal 60 Hz
  reduced blanking at 138.5 MHz with totals of 2080 by 1111.
  Interlaced signals may use field rates with full-frame totals. Both clocks must agree
  on the convention. Core's requested refresh comparison remains unchanged.
  An observed desktop with an unusable capture remains visible with no timing.
  Windows validates actual driver support.
* [Device info](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-displayconfiggetdeviceinfo)
  uses a [typed header](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_device_info_header)
  for [adapter](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_adapter_name),
  [target](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_target_device_name)
  and [source](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_source_device_name).
  [EDID validity](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_target_device_name_flags)
  is bit 2. Learn does not specify byte order. The tested assumption is a swapped manufacturer
  WORD and native product WORD. Suppress conflicting IDs when a seven-character path component
  is available. Confirm on hardware. No serial query or diagnostic printing.
* [Request types](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_device_info_type)
  and the [Windows SDK header](https://github.com/microsoft/win32metadata/blob/main/generation/WinSDK/RecompiledIdlHeaders/um/wingdi.h#L2983-L3016)
  define GET_ADVANCED_COLOR_INFO_2 (15) and active mode SDR, WCG or HDR.
  windows-sys 0.61 lacks this packet. Use its 36-byte C layout, returning unknown
  on any color query failure. The older advanced-color bit alone cannot distinguish WCG.
* [EnumDisplaySettingsW](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumdisplaysettingsw)
  indexes from zero to the first false result. [DEVMODEW](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-devmodew)
  gives integer Hz only. Include the exact current rational separately. An inactive target
  has no reliable GDI source, so its list is unknown.
* [SetDisplayConfig](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setdisplayconfig)
  uses USE_SUPPLIED_DISPLAY_CONFIG with VALIDATE (0x60) or APPLY (0xa0).
  Only a saved apply adds SAVE_TO_DATABASE. Only a missing target mode adds ALLOW_CHANGES
  and requests a rational path rate. CCD calls return the error directly.
  APPLY with TOPOLOGY_EXTEND requires null arrays and zero counts. With no saved extended
  entry Windows computes a topology and modes. The missing-entry failure for TOPOLOGY_SUPPLIED
  concerns a different flag. No second choice is needed for an absent entry. Propagate
  failures including ERROR_BAD_CONFIGURATION. The engine polls for up to five seconds
  to verify extension under ADR 0002 rule 7. The backend returns the call result immediately.
* [Process](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getcurrentprocessid)
  and [session](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-processidtosessionid)
  must match the [physical console](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-wtsgetactiveconsolesessionid).
  Reject zero, a detached console and [remote sessions](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetrics).
  ProcessIdToSessionId returns a Boolean. On failure immediately retain the calling
  thread's [GetLastError](https://learn.microsoft.com/en-us/windows/win32/api/errhandlingapi/nf-errhandlingapi-getlasterror)
  code.
  Let validation decide on a locked desktop.

## Differences from Test C

The trial required two known active outputs, checked an unchanged control and both
single-output layouts, then reused baseline routes, raw arrays and fixed geometry.
Here every operation resolves current routes from all paths, including inactive outputs.
Core selects identities, primary, layout and rational rates. Active wanted routes stay
fixed. Other targets can move between free sources on the same adapter or use distinct
adapters. A changed plan binding stops submission. Capture fields travel without IDs.
Every active observation reports rotation, scaling and pixel format. Explicit plan
preferences win even when restoring an inactive output. Unknown preferences use
the capture, then identity rotation, preferred scaling and 32-bit pixels as defaults.
Validation, temporary application and saving use this same rule. The engine saves
the verified observation. A live signal must match the requested mode and fit the
selected rotation and scaling. Live clock checks are skipped even with incomplete
totals. Otherwise a valid capture supplies the signal. With neither a matching live signal nor
a capture, the driver selects a timing for the requested rate. Saving and
extend recovery are new. Refresh-only selection, saving, HDR, EDID decoding, session
behaviour and extension need Windows checks.

The trial logged identifiers and process context, used fixed KVM prompts, tones, a timed
controller, named events, a separate watchdog and up to 31 restoration attempts with
a single-display fallback. This crate has no operator workflow, token inspection,
diagnostic log, lock, controller or retry policy for mutations. Core and the application
own those transition and recovery decisions. Core compares observed Windows state.
The backend exposes desktop dimensions and signal refresh, with physical signal details
in the timing payload. It cannot verify panel input, USB routing or FreeSync activity.
