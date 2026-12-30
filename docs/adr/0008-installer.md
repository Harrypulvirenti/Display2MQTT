# ADR 0008 · A per-user installer alongside the portable ZIP

**Status — Accepted.** The maintainer chose Inno Setup for the Windows 11 x64
per-user installer. Keep the portable ZIP available alongside it. The installer uses the tray and maintenance controls.

## What a ZIP alone gives up

A ZIP needs no packaging tool on Windows, can be unpacked in a user-owned folder and
works for people who prefer to manage the files themselves. It can include exactly the
same three programs and open the same setup window. It does not register a Start menu
shortcut or Installed apps entry. Users must find a permanent directory, stop the right
processes between switches, replace all three files together, correct sign-in after a
move and restart what was running. Deleting the directory leaves registration, settings,
recovery state, stored credentials and retained discovery behind. A ZIP alone provides
no guided cleanup or recovery from a partial update. It also leaves downloaded executables
subject to Windows trust checks.

## Options and licences

These are documented capabilities. Native installation and recovery still require Windows tests.

| Option | Per-user installation and update | Windows CI and licence | WinGet type |
| --- | --- | --- | --- |
| Inno Setup | One EXE. [Lowest privileges](https://jrsoftware.org/ishelp/topic_setup_privilegesrequired.htm), [user Programs and Start menu](https://jrsoftware.org/ishelp/topic_consts.htm), [script events](https://jrsoftware.org/ishelp/topic_scriptevents.htm) for lifecycle and removal choices. | [ISCC](https://jrsoftware.org/ishelp/topic_compilercmdline.htm). The [Inno Setup License](https://raw.githubusercontent.com/jrsoftware/issrc/main/license.txt) permits commercial use and requires preserving notices on redistribution. The authors [request commercial purchases](https://jrsoftware.org/inno-setup/purchase). | inno |
| WiX 7 | One MSI with [perUser scope](https://docs.firegiant.com/wix/schema/wxs/packagescopetype/). Windows Installer transaction support is attractive. Coordinating the hold, prompts and broker operations requires additional custom actions and UI. | [WiX build tools](https://docs.firegiant.com/wix/) with .NET. Microsoft Reciprocal License for source. [Binary maintenance fee](https://docs.firegiant.com/wix/osmf/) for revenue-generating use at or above USD 10,000 annual gross revenue under v7 terms. | wix or msi |
| MSIX | [Per-user registration, normally WindowsApps](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes). Managed deployment complicates sharing portable state and interactive removal. [Unsigned executable packages](https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package) require administrator installation for all users. | [MakeAppx](https://learn.microsoft.com/en-us/windows/win32/appxpkg/make-appx-package--makeappx-exe-) under Microsoft Windows SDK terms. The separate [MSIX SDK](https://github.com/microsoft/msix-packaging/blob/master/LICENSE) is MIT. | msix |

The [WinGet schema](https://github.com/microsoft/winget-cli/blob/master/schemas/JSON/manifests/v1.10.0/manifest.installer.1.10.0.json)
recognises all three. See [releasing](../releasing.md) for publication, provenance and WinGet.
Inno fits our existing unpackaged programs and gives us explicit interaction before file changes.
Pin and verify the [official Inno Setup 7.1.1 x64 download](https://jrsoftware.org/inno-setup/downloads)
on a Windows builder. End users need no compiler. No automatic application updates.

An unsigned EXE or MSI can trigger a [SmartScreen reputation warning](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation).
Policy can block execution. [Smart App Control](https://support.microsoft.com/en-us/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions)
can block an unsigned program it cannot confidently classify as safe, including an installed
or unpacked executable. There is no per-app exception. A checksum cannot identify the publisher.
Signing does not guarantee immediate reputation. These checks are independent of elevation.

## Portable build contract

Run `python3 scripts/package-release.py STAGE OUTPUT` with an existing staging directory
and a fresh output directory name under an existing parent. The trusted build job
must supply exactly these files from a clean build of one revision.

- `display2mqtt.exe`, `display2mqtt-launcher.exe` and `display2mqtt-ui.exe`.
- A nonempty `THIRD-PARTY-NOTICES.txt` from `python3 scripts/notices.py STAGE`
  covering third-party code in all three programs. Unapproved notices stop staging.
- One record beside each executable, named by appending `.build` to the complete filename.
  Each record is one ASCII line starting with the exact executable filename including
  `.exe`, followed by the producing package's stable Cargo version
  (three decimal components), full 40-digit Git commit and SHA-256 of that executable,
  separated by single spaces. Both hashes use lowercase hex. LF and CRLF are accepted.

Capture each record at build time. The CLI and launcher share the app package version.
The UI has its own package. Both cross-build modes emit records only after verification
with a clean tree and unchanged HEAD. See [release inputs](../development.md#release-inputs).
The packager checks filenames, version and commit agreement, verifies each digest
and refuses identical executables. It relies on
the build job for provenance because the three programs lack a common embedded version
interface. A record created later from arbitrary files cannot establish their origin.

The packager runs the existing PE checks against a private copy of each input without
executing it. Use the same checkout for the repository's LICENSE,
config/example.toml and packaging/MICROSOFT-TERMS.txt.
The ZIP root contains the three programs, LICENSE, example.toml, THIRD-PARTY-NOTICES.txt,
MICROSOFT-TERMS.txt and SHA256SUMS covering those seven files. Every member passes the first-run kit's
local path and account check before PE inspection. The outer SHA256SUMS covers
Display2MQTT-&lt;version&gt;-windows-x86_64.zip.
Fixed metadata, ordering and uncompressed entries make identical input bytes produce
identical archives at the cost of download size. Compiler output can still vary.
A failed run never authorises reuse of an earlier output directory.

## Installer lifecycle and failure boundaries

The builder verifies the complete ZIP before selecting the three programs,
LICENSE, Microsoft terms and third-party notices. It adds the version marker and Inno licence.
The window provides setup, so the example and its checksum list stay in the ZIP.
Any `example.toml` and `SHA256SUMS` in the installation folder belong to the user.
Excluding them from all installer operations protects edits made while Setup waits.

Install together under `{userpf}\Display2MQTT` with a stable application ID,
current-user shortcut and Installed apps entry. Open setup on fresh interactive install.
Leave sign-in opt-in. Disable [automatic process closing](https://jrsoftware.org/ishelp/topic_setup_closeapplications.htm)
and automatic restarting. Invoke only known sibling programs by absolute path.

1. Stage and verify the complete incoming set. Preserve registration separately from
   the running daemon's configuration. Reuse roaming settings, local state and Credential
   Manager on ZIP migration. Leave the ZIP directory alone. Migrate only a
   recognised Run entry with its original configuration override. Leave an
   absent entry absent. Refuse an ambiguous registration. Windows Startup apps can still
   disable a registered entry ([ADR 0005](0005-startup.md)).
2. For updates and removal, use the [tray controls](../development.md#tray-launch-and-shutdown)
   to request quit first. Record whether the tray was running. If “Keep this layout?”
   is open, the tray refuses. Stop there and leave the test alone.
3. Request the [maintenance hold](../cli.md#installer-maintenance)
   from a temporary copy. It waits for remaining transitions and timed tests, stops the
   daemon, then reports ready with its previous running state and configuration.
   Ask the tray to quit again once ready. Remember either positive response.
   If refused, restart the tray if it was running and leave the files untouched.
   Change files only while the hold is ready and alive.
4. On update, keep a recoverable old set and registration through replacement.
   Repoint any migrating Run entry to the installed launcher. Verify all new files
   before committing. Release the hold, resume the daemon with its previous configuration,
   wait for startup readiness independently of broker connectivity, then resume the tray.
   Restore only what ran, including a daemon without a tray.
5. Before shutdown, cancellation leaves the old installation running. After shutdown but
   before commit, restore and verify the previous set and registration before resuming
   stopped components. If restoration fails, keep repair material and refuse mixed launches.
   After commit, keep the complete new set and report any failed restart. After a crash, rerun
   the same or a newer installer to repair. There is no phase journal or automatic
   reconciliation. Refuse downgrades before shutdown. See
   [Inno's rollback boundary](https://jrsoftware.org/ishelp/topic_installorder.htm).
6. On removal, offer three independent choices, each defaulting to No. These cover
   [discovery](https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery),
   the selected device's password, and default settings together with local state.
   Silent removal keeps all three. Show the broker and topic before consent.
   Attempt discovery first. Acknowledgement confirms receipt only. If an optional
   step fails, report it, skip subsequent optional steps and continue removing the
   programs. Completed deletions cannot be undone. Preserve custom files and
   unrelated credentials. Remove only owned registration, shortcuts, installed
   programs and known free empty locks.

Inno owns the wizard, shortcut, Installed apps registration and uninstaller.
A temporary copy of the CLI owns the payload and calls the existing maintenance
logic. Its hidden commands return an exit code and a short message. No fourth
program ships. Installation, update and repair redirect recognised sign-in entries
to the installed launcher even if the old folder is gone. An entry already pointing
there stays unchanged. Undo restores a redirected entry. Removal clears only the
installed launcher’s entry.

The Mac tests cover the ZIP, installer inputs and simulated maintenance failures.
The [hosted Windows test](../development.md#installer-build-and-windows-job) covers silent installation,
idle and daemon-only updates, repair, downgrade refusal, ZIP migration and silent removal.
See the [Windows results](../hardware-validation.md) for supervised tests and outstanding checks.
