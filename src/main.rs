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

/// Has memory for pixels go back to the system as soon as it is freed. By
/// default glibc begins to hold on to it, for each thread, after the first use.
fn return_memory() {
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

fn main() -> ExitCode {
    return_memory();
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
