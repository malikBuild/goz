//! What Linux does in its own way. `windows` has the same names.

use crate::args::Options;
use std::{
    env,
    ffi::OsString,
    fs::{DirBuilder, DirEntry, Metadata},
    os::unix::{
        ffi::OsStringExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::PathBuf,
    process::Command,
};
use winit::{
    event_loop::{ActiveEventLoop, EventLoopBuilder},
    platform::{
        wayland::{ActiveEventLoopExtWayland, WindowAttributesExtWayland},
        x11::{EventLoopBuilderExtX11, WindowAttributesExtX11},
    },
    window::WindowAttributes,
};

/// Where settings and caches are: a variable, and else a place in the home folder.
pub const CONFIG: [&str; 2] = ["XDG_CONFIG_HOME", ".config"];
pub const CACHE: [&str; 2] = ["XDG_CACHE_HOME", ".cache"];
/// Stands between the folders of a cache rule.
pub const SEPARATOR: u8 = b':';

/// Has memory for pixels go back to the system as soon as it is freed. By
/// default glibc begins to hold on to it, for each thread, after the first use.
pub fn prepare() {
    #[cfg(target_env = "gnu")]
    {
        use std::ffi::c_int;
        unsafe extern "C" {
            fn mallopt(param: c_int, value: c_int) -> c_int;
        }
        const M_MMAP_THRESHOLD: c_int = -3;
        // SAFETY: this is the function of glibc, and no other thread runs yet.
        unsafe { mallopt(M_MMAP_THRESHOLD, 256 << 10) };
    }
}

/// A path from a pipe, an option or our cache.
pub fn path(bytes: Vec<u8>) -> PathBuf {
    OsString::from_vec(bytes).into()
}

/// Tells a file from one that takes its place.
pub fn file_id(about: &Metadata) -> u64 {
    about.ino()
}

pub fn is_hidden(entry: &DirEntry) -> bool {
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

/// Has new folders open to the user only.
pub fn keep_private(folder: &mut DirBuilder) {
    folder.mode(0o700);
}

/// Asks fontconfig for a font with a character: the file, and which font in it.
pub fn fonts(family: &str, c: char) -> Option<(PathBuf, u32)> {
    let output = Command::new("fc-match")
        .args(["-f", "%{index} %{file}"])
        .arg(format!("{family}:charset={:x}", u32::from(c)))
        .output()
        .ok()?;
    let output = String::from_utf8(output.stdout).ok()?;
    let (index, file) = output.split_once(' ')?;
    // The upper half of the index chooses a variation.
    Some((file.into(), index.parse::<u32>().ok()? & 0xFFFF))
}

/// Chooses X11, which can open in the window of another program, if it is there.
pub fn use_x11<T>(builder: &mut EventLoopBuilder<T>) -> bool {
    let there = env::var_os("DISPLAY").is_some();
    if there {
        builder.with_x11();
    }
    there
}

pub fn is_wayland(event_loop: &ActiveEventLoop) -> bool {
    event_loop.is_wayland()
}

pub fn window(attributes: WindowAttributes, o: &Options) -> WindowAttributes {
    let attributes = match o.embed {
        Some(id) => attributes.with_embed_parent_window(id),
        None => attributes,
    };
    let attributes = WindowAttributesExtX11::with_name(attributes, "goz", &o.name);
    WindowAttributesExtWayland::with_name(attributes, &o.name, "goz")
}
