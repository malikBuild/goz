//! What Windows does in its own way. `unix` has the same names.

use crate::args::Options;
use std::{
    env,
    ffi::c_void,
    fs::{DirBuilder, DirEntry, Metadata},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use winit::{
    event_loop::{ActiveEventLoop, EventLoopBuilder},
    window::WindowAttributes,
};

pub const CONFIG: [&str; 2] = ["APPDATA", "AppData/Roaming"];
pub const CACHE: [&str; 2] = ["LOCALAPPDATA", "AppData/Local"];
/// A colon follows the letter of a drive.
pub const SEPARATOR: u8 = b';';

/// Fonts of Windows that have most writing systems between them.
const FONTS: [&str; 10] = [
    "segoeui.ttf",
    "msyh.ttc",
    "YuGothR.ttc",
    "msgothic.ttc",
    "msjh.ttc",
    "malgun.ttf",
    "Nirmala.ttc",
    "Nirmala.ttf",
    "LeelawUI.ttf",
    "seguisym.ttf",
];

/// Writes to the terminal that goz was started from. Windows gives none to a
/// program with windows only, and would open a new one for any other.
pub fn prepare() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
        fn GetFileType(handle: *mut c_void) -> u32;
        fn GetStdHandle(stream: i32) -> *mut c_void;
        fn SetStdHandle(stream: i32, handle: *mut c_void) -> i32;
    }
    const PARENT: u32 = u32::MAX;
    // SAFETY: these take any value, and no other thread runs yet.
    unsafe {
        // Input, output and errors.
        let given = [-10, -11, -12].map(|stream| (stream, GetStdHandle(stream)));
        AttachConsole(PARENT);
        // That may have replaced pipes and files.
        for (stream, handle) in given {
            if GetFileType(handle) != 0 {
                SetStdHandle(stream, handle);
            }
        }
    }
}

/// A path in UTF-8. Lines end in CR LF here, and no name can hold a CR.
pub fn path(bytes: Vec<u8>) -> PathBuf {
    let text = String::from_utf8_lossy(&bytes);
    text.trim_end_matches('\r').into()
}

pub fn file_id(about: &Metadata) -> u64 {
    about.creation_time()
}

pub fn is_hidden(entry: &DirEntry) -> bool {
    const HIDDEN: u32 = 2;
    entry.file_name().as_encoded_bytes().starts_with(b".")
        || entry
            .metadata()
            .is_ok_and(|about| about.file_attributes() & HIDDEN != 0)
}

/// They are, in the folder of the user.
pub fn keep_private(_: &mut DirBuilder) {}

/// The font of a file, with or without its ending, or else those of Windows.
pub fn fonts(family: &str, _: char) -> Vec<(PathBuf, u32)> {
    let dir = env::var_os("WINDIR").unwrap_or_default();
    let dir = Path::new(&dir).join("Fonts");
    let paths = match family {
        "sans-serif" => FONTS.map(|name| dir.join(name)).to_vec(),
        _ => vec![dir.join(family), dir.join(format!("{family}.ttf"))],
    };
    paths.into_iter().map(|path| (path, 0)).collect()
}

pub fn use_x11<T>(_: &mut EventLoopBuilder<T>) -> bool {
    false
}

pub fn is_wayland(_: &ActiveEventLoop) -> bool {
    false
}

pub fn window(attributes: WindowAttributes, _: &Options) -> WindowAttributes {
    attributes
}

/// Not there yet.
pub mod desktop {
    use crate::args::Stop;

    pub fn run(_: bool) -> Stop {
        let text = "goz: --set-default and --unset-default are for Linux only\n\
            Use 'Open with' in the menu of a file, or Default apps in the settings of Windows.\n";
        (2, text.into())
    }
}

/// Not there yet: nothing runs, and nothing is said.
pub mod script {
    use crate::app::App;
    use std::sync::mpsc::Receiver;

    #[derive(Default)]
    pub struct Scripts {
        pub said: [Option<String>; 3],
        pub shows: usize,
        pub prefix: bool,
        pub unwritten: Option<Receiver<()>>,
    }

    impl App {
        pub fn describe(&mut self) {}
        pub fn send_key(&mut self, _: &str) {}
    }
}
