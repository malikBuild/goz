mod app;
mod args;
mod bar;
mod color;
mod decode;
mod grid;
mod jxl;
mod keys;
mod list;
mod loader;
mod player;
mod render;
mod runner;
mod scan;
mod slideshow;
mod status;
mod text;
mod thumbmode;
mod thumbs;
mod view;
mod window;

use std::{
    io::{Write, stderr, stdout},
    process::ExitCode,
};

fn main() -> ExitCode {
    let options = match args::parse(std::env::args_os().skip(1)) {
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
