#![forbid(unsafe_code)]

//! Build script: compiles the Slint user interface and gives the Windows
//! executable its icon.

use std::error::Error;
use std::path::PathBuf;
use std::{env, fs};

const ICON: &str = "assets/framelet.ico";
/// Resource types `RT_ICON` and `RT_GROUP_ICON`.
const PICTURE: u16 = 3;
const GROUP: u16 = 14;

fn main() -> Result<(), Box<dyn Error>> {
    slint_build::compile("ui/main.slint")?;
    println!("cargo:rerun-if-changed={ICON}");
    let target = |name| env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        let resources = icon_resources(&fs::read(ICON)?).ok_or("the icon file is damaged")?;
        let path = PathBuf::from(env::var("OUT_DIR")?).join("framelet.res");
        fs::write(&path, resources)?;
        println!("cargo:rustc-link-arg-bins={}", path.display());
    }
    Ok(())
}

/// Translates an icon file into a compiled resource file, which the Windows
/// linker accepts like an object file. An own translation of these two small
/// formats avoids a dependency and the search for a resource compiler.
fn icon_resources(icon: &[u8]) -> Option<Vec<u8>> {
    // An empty entry marks the file as a 32-bit resource file.
    let mut file = resource(0, 0, &[])?;
    let count = u16::from_le_bytes(icon.get(4..6)?.try_into().ok()?);
    let mut group = icon.get(..6)?.to_vec();
    for (id, entry) in (1..=count).zip(icon.get(6..)?.as_chunks::<16>().0) {
        let number = |at: usize| -> Option<usize> {
            let bytes = entry.get(at..at.checked_add(4)?)?.try_into().ok()?;
            usize::try_from(u32::from_le_bytes(bytes)).ok()
        };
        let (length, offset) = (number(8)?, number(12)?);
        let picture = icon.get(offset..offset.checked_add(length)?)?;
        file.extend(resource(PICTURE, id, picture)?);
        // The same description, with the resource in place of the offset.
        group.extend(entry.get(..12)?);
        group.extend(id.to_le_bytes());
    }
    file.extend(resource(GROUP, 1, &group)?);
    Some(file)
}

fn resource(kind: u16, id: u16, data: &[u8]) -> Option<Vec<u8>> {
    const HEADER_BYTES: u32 = 32;
    /// Moveable, pure, discardable: what the resource compiler writes.
    const FLAGS: u16 = 0x1010;
    let mut bytes = Vec::new();
    bytes.extend(u32::try_from(data.len()).ok()?.to_le_bytes());
    bytes.extend(HEADER_BYTES.to_le_bytes());
    for number in [kind, id] {
        bytes.extend(u16::MAX.to_le_bytes()); // A number follows, not a name.
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend([0; 4]);
    bytes.extend(if kind == 0 { 0 } else { FLAGS }.to_le_bytes());
    bytes.extend([0; 10]); // Language, version, characteristics.
    bytes.extend(data);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    Some(bytes)
}
