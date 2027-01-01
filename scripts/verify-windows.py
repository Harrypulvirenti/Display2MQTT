"""Check the release binary against the PE32+ layout and our static CRT policy.

Scope is limited to our linker output. General PE validation is out of scope.
https://learn.microsoft.com/windows/win32/debug/pe-format
"""
from pathlib import Path
import struct
import sys

SYSTEM = {
    "api-ms-win-core-synch-l1-2-0.dll",
    "advapi32.dll",  # User SID, state ACLs and legacy crypto context release.
    "crypt32.dll",   # Certificate stores and chain validation.
    "ncrypt.dll",    # SChannel key handle cleanup (NCryptFreeObject).
    "secur32.dll",   # SSPI handshake and TLS record encryption.
    "wtsapi32.dll",   # Session change notifications for the hidden daemon window.
    "ws2_32.dll",    # Broker name resolution and TCP sockets.
    "bcrypt.dll", "bcryptprimitives.dll",
    "gdi32.dll", "kernel32.dll", "ntdll.dll", "ole32.dll", "oleaut32.dll",
    "shell32.dll", "user32.dll", "userenv.dll",
}


UI_SYSTEM = {
    "dwrite.dll", "imm32.dll",  # Fonts and input methods.
    "dwmapi.dll", "uxtheme.dll", "comctl32.dll", "shlwapi.dll",  # Desktop UI.
    "uiautomationcore.dll",  # AccessKit.
    "combase.dll", "api-ms-win-core-winrt-error-l1-1-0.dll",  # COM and WinRT.
}


def verify_icon(resources, base, ico):
    # PE resource directories are indexed by type, id and language. Directory
    # offsets are relative to the root, but leaf data addresses are RVAs.
    def directory(offset, children=True):
        named, count = struct.unpack_from("<HH", resources, offset + 12)
        entries = {}
        for i in range(count):
            key, ptr = struct.unpack_from("<II", resources, offset + 16 + 8 * (named + i))
            if bool(ptr >> 31) != children or key in entries:
                raise ValueError("invalid resource directory entry")
            entries[key] = ptr & 0x7fffffff
        return entries

    def payload(offset):
        languages = directory(offset, children=False)
        if len(languages) != 1:
            raise ValueError("expected one icon language")
        address, size = struct.unpack_from("<II", resources, next(iter(languages.values())))
        start = address - base
        if start < 0 or start + size > len(resources):
            raise ValueError("icon outside resource directory")
        return resources[start:start + size]

    types = directory(0)
    if 14 not in types or 3 not in types:
        raise ValueError("missing icon group or images")
    groups, images = directory(types[14]), directory(types[3])
    sizes = (16, 20, 24, 32, 40, 48, 64, 256)
    if set(groups) != {1} or len(images) != len(sizes):
        raise ValueError("expected icon group 1 and eight images")
    group = payload(groups[1])
    header = struct.pack("<HHH", 0, 1, len(sizes))
    if len(group) != 6 + 14 * len(sizes) or group[:6] != header or ico[:6] != header:
        raise ValueError("invalid icon group")
    for i, size in enumerate(sizes):
        entry = 6 + 16 * i
        length, offset = struct.unpack_from("<II", ico, entry + 8)
        width = size % 256
        expected = struct.pack("<BBBBHHI", width, width, 0, 0, 1, 32, length)
        info, ident = struct.unpack_from("<12sH", group, 6 + 14 * i)
        if info != expected or ident not in images:
            raise ValueError(f"invalid {size}px icon entry")
        png = payload(images.pop(ident))
        if (len(png) != length or png != ico[offset:offset + length]
                or struct.unpack_from(">II", png, 16) != (size, size)):
            raise ValueError(f"wrong {size}px icon pixels")


def imports(data, subsystem, icon=None):
    def read(fmt, offset):
        return struct.unpack_from("<" + fmt, data, offset)

    pe, = read("I", 60)
    signature, machine, count, size, flags = read("4sHH12xHH", pe)
    if data[:2] != b"MZ" or signature != b"PE\0\0" or machine != 0x8664:
        raise ValueError("expected PE x86-64")
    opt = pe + 24
    if not flags & 2 or flags & 0x2000 or size < 128 or read("H", opt) != (0x20B,):
        raise ValueError("expected PE32+ executable")
    if read("H", opt + 68) != (subsystem,):
        raise ValueError("unexpected PE subsystem")
    directories, = read("I", opt + 108)
    if not 2 <= directories <= (size - 112) // 8:
        raise ValueError("bad directory count")
    if directories > 13 and read("II", opt + 112 + 13 * 8) != (0, 0):
        raise ValueError("delay imports are unsupported")

    # Map an RVA only to bytes backed by the file, never virtual padding.
    sections = [read("IIII", opt + size + 40 * i + 8) for i in range(count)]

    def section(rva):
        for virtual_size, start, length, offset in sections:
            delta = rva - start
            if 0 <= delta < min(virtual_size, length) and offset + length <= len(data):
                return offset + delta, offset + length
        raise ValueError("unmapped PE address")

    if icon is not None:
        rva, length = read("II", opt + 128)
        if not rva or not length:
            raise ValueError("missing icon resource directory")
        pos, end = section(rva)
        if pos + length > end:
            raise ValueError("truncated resource directory")
        verify_icon(data[pos:pos + length], rva, icon.read_bytes())

    # IMAGE_LOAD_CONFIG_DIRECTORY64.DependentLoadFlags (winnt.h).
    if directories <= 10:
        raise ValueError("missing load configuration")
    rva, length = read("II", opt + 112 + 10 * 8)
    pos, end = section(rva)
    if length < 80 or pos + length > end or not 80 <= read("I", pos)[0] <= length:
        raise ValueError("truncated load configuration")
    if read("H", pos + 78) != (0x800,):
        raise ValueError("expected /DEPENDENTLOADFLAG:0x800")

    rva, length = read("II", opt + 120)
    pos, end = section(rva)
    if pos + length > end:
        raise ValueError("truncated import directory")
    names = []
    for entry in range(pos, pos + length - 19, 20):
        descriptor = read("5I", entry)
        if not any(descriptor):
            if not names:
                raise ValueError("no imports")
            return names
        start, limit = section(descriptor[3])
        stop = data.find(b"\0", start, limit)
        if stop <= start:
            raise ValueError("bad import name")
        names.append(data[start:stop].decode("ascii").lower())
    raise ValueError("unterminated import directory")


if __name__ == "__main__":
    try:
        exe = Path(sys.argv[1])
        ui = exe.name == "display2mqtt-ui.exe"
        if ui and exe.stat().st_size > 20_000_000:
            raise ValueError("UI exceeds 20 MB")
        subsystem = 2 if ui or exe.name == "display2mqtt-launcher.exe" else 3
        icon = Path(sys.argv[2]) if len(sys.argv) > 2 else None
        if ui and icon is None:
            raise ValueError("UI requires a reference icon")
        dlls = imports(exe.read_bytes(), subsystem, icon)
        for dll in dlls:
            if dll not in SYSTEM and not (ui and dll in UI_SYSTEM):
                raise ValueError(f"unexpected DLL {dll!r}")
        print("PE x86-64 imports:", ", ".join(sorted(set(dlls))))
    except (OSError, ValueError, struct.error) as error:
        sys.exit(f"invalid Windows build: {error}")
