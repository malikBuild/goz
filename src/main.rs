// Otherwise a double click would open a terminal too. See `platform::prepare`.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod args;
mod bar;
mod bindings;
mod color;
mod config;
mod decode;
#[cfg(unix)]
mod desktop;
mod grid;
mod jxl;
mod keys;
mod list;
mod loader;
mod overlay;
mod photo;
#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod platform;
mod player;
mod render;
mod runner;
mod scan;
#[cfg(unix)]
mod script;
mod slideshow;
mod status;
mod text;
mod thumbmode;
mod thumbs;
mod view;
mod watch;
mod window;

#[cfg(windows)]
use platform::{desktop, script};

use std::{
    io::{Write, stderr, stdout},
    process::ExitCode,
};

fn main() -> ExitCode {
    platform::prepare();
    let args = || std::env::args_os().skip(1);
    // The flags name the settings file, and then count for more than it.
    let options = match &args().collect::<Vec<_>>()[..] {
        [only] if only == "--set-default" => Err(desktop::run(true)),
        [only] if only == "--unset-default" => Err(desktop::run(false)),
        _ => args::parse(args(), args::Options::usual())
            .and_then(|first| args::parse(args(), config::load(first.config)?)),
    };
    let options = match options {
        Ok(options) => options,
        Err((code, text)) => {
            // Nothing can be done if even this fails.
            let _ = match code {
                0 => stdout().write_all(text.as_bytes()),
                _ => stderr().write_all(text.as_bytes()),
            };
            return code.into();
        }
    };
    match app::run(options) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(stderr(), "goz: {e}");
            ExitCode::FAILURE
        }
    }
}
