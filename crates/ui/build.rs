#![forbid(unsafe_code)]

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        println!("cargo::rerun-if-changed=src/icon.ico");
        let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("icon.res");
        let ico = fs::read("src/icon.ico").unwrap();
        fs::write(&path, icon_resources(&ico)).unwrap();
        println!(
            "cargo::rustc-link-arg-bin=display2mqtt-ui={}",
            path.display()
        );
    }
}

// RESOURCEHEADER with ordinal type and name, neutral language, DWORD padding.
// https://learn.microsoft.com/windows/win32/menurc/resourceheader
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32_u32.to_le_bytes());
    for word in [0xffff, kind, 0xffff, id] {
        out.extend(word.to_le_bytes());
    }
    out.extend([0; 16]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn icon_resources(ico: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    resource(&mut out, 0, 0, &[]); // Win32 .res signature
    assert_eq!(&ico[..4], &[0, 0, 1, 0]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    // GRPICONDIR replaces each ICO file offset with the RT_ICON ordinal.
    // https://devblogs.microsoft.com/oldnewthing/20120720-00/?p=7083
    let (entries, _) = ico[6..6 + 16 * usize::from(count)].as_chunks::<16>();
    for (id, entry) in (1..=count).zip(entries) {
        let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        resource(&mut out, 3, id, &ico[offset..offset + size]);
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    resource(&mut out, 14, 1, &group);
    out
}
