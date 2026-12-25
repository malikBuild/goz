//! The user's scripts, with the same names and arguments as in nsxiv.

use crate::{
    app::{App, Event, Status},
    bindings::x_name,
    list::lines,
    scan::home,
    watch::stamp,
};
use std::{
    ffi::OsString,
    fs,
    io::{Read, Write, pipe},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

/// The longest an info script may take.
const LIMIT: Duration = Duration::from_secs(2);

/// The scripts that describe the current file: the first two in the bar, for an
/// image and for a thumbnail, and the last in the title.
const INFO: [&str; 3] = ["image-info", "thumb-info", "win-title"];

#[derive(Default)]
pub struct Scripts {
    /// What each script of `INFO` was last asked, and its answer.
    asked: [Vec<OsString>; 3],
    pub said: [Option<String>; 3],
    /// Stops the last run.
    cancel: [Arc<AtomicBool>; 3],
    /// How many images were shown. A file read anew may hold another one.
    pub shows: usize,
    /// The next key goes to key-handler.
    pub prefix: bool,
    /// Set while key-handler runs. Its end tells that all paths were written.
    pub unwritten: Option<Receiver<()>>,
}

/// Looks for a script of our own, then for one of nsxiv.
fn find(config: &Path, name: &str) -> Option<PathBuf> {
    let paths = ["goz", "nsxiv"].map(|program| config.join(program).join("exec").join(name));
    paths.into_iter().find(|path| path.is_file())
}

fn command(name: &str, null: bool) -> Option<Command> {
    let mut command = Command::new(find(&home("XDG_CONFIG_HOME", ".config")?, name)?);
    let null = if null { "1" } else { "0" };
    command.envs([("NSXIV_USING_NULL", null), ("GOZ_USING_NULL", null)]);
    Some(command)
}

/// Runs key-handler to its end. `written` is dropped once it has all paths, or
/// takes no more. Returns the files that changed or are gone, and any problem.
fn handle(
    mut script: Command,
    mut files: Vec<PathBuf>,
    input: &[u8],
    written: Sender<()>,
) -> (Vec<PathBuf>, Option<String>) {
    let before: Vec<_> = files.iter().map(|file| stamp(file)).collect();
    let ended = script.stdin(Stdio::piped()).spawn().and_then(|mut child| {
        // It need not read them all.
        let _ = child.stdin.take().map(|mut stdin| stdin.write_all(input));
        drop(written);
        child.wait()
    });
    let problem = match ended {
        Ok(status) => (!status.success()).then(|| status.to_string()),
        Err(e) => Some(e.to_string()),
    };
    let mut before = before.into_iter();
    files.retain(|file| before.next() != Some(stamp(file)));
    (files, problem)
}

/// The output of an info script, or why there is none. It is stopped by
/// `cancel`, or after `LIMIT`.
fn ask(script: &mut Command, cancel: &AtomicBool) -> Result<String, String> {
    let started = pipe().and_then(|(output, mut input)| {
        // With something in it, reading never waits. A child of the script may
        // keep the pipe open.
        input.write_all(b" ")?;
        let script = script.stdin(Stdio::null()).stdout(input);
        Ok((script.spawn()?, output))
    });
    let (mut child, mut output) = started.map_err(|e| e.to_string())?;
    let end = Instant::now() + LIMIT;
    while let Ok(None) = child.try_wait() {
        if cancel.load(Ordering::Relaxed) || Instant::now() > end {
            // It may have ended just now.
            let _ = child.kill();
            let _ = child.wait();
            return Err("stopped".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let mut said = [0; 4096];
    let length = output.read(&mut said).map_err(|e| e.to_string())?;
    // Many scripts end with a test that fails.
    if length < 2 && !status.success() {
        return Err(status.to_string());
    }
    let said = String::from_utf8_lossy(&said[1..length]);
    Ok(said.replace(char::is_control, " ").trim_end().into())
}

impl App {
    /// Has the scripts describe what is shown, if that has changed.
    pub fn describe(&mut self) {
        let Some(path) = self.list.current().map(OsString::from) else {
            return;
        };
        let ready = !self.in_grid && matches!(self.status, Status::Ready { .. });
        let view = self.view.as_ref().filter(|_| ready);
        let numbers = view.map(|v| [v.img[0], v.img[1], (v.zoom * 100.0).round()]);
        let numbers = numbers.map(|n| n.map(|n| OsString::from(n.to_string())));
        let [w, h, zoom] = numbers.unwrap_or_default();
        if self.show_bar && (ready || self.in_grid) {
            let args = vec![path.clone(), w.clone(), h.clone(), path.clone()];
            self.start(usize::from(self.in_grid), args, 3);
        }
        let place = [self.list.number(), self.list.len()];
        let [number, total] = place.map(|n| n.to_string().into());
        self.start(2, vec![path, number, total, w, h, zoom], 0);
    }

    /// Runs a script of `INFO`. One of its arguments is a path to resolve.
    fn start(&mut self, which: usize, mut args: Vec<OsString>, resolve: usize) {
        let scripts = &mut self.scripts;
        let asked = [&args[..], &[scripts.shows.to_string().into()]].concat();
        if scripts.asked[which] == asked {
            return;
        }
        scripts.asked[which] = asked;
        scripts.cancel[which].store(true, Ordering::Relaxed);
        if which < 2 {
            scripts.said[which] = None;
        }
        let cancel = Arc::<AtomicBool>::default();
        scripts.cancel[which] = cancel.clone();
        let Some(mut command) = command(INFO[which], self.options.null) else {
            return;
        };
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            if let Ok(path) = fs::canonicalize(&args[resolve]) {
                args[resolve] = path.into();
            }
            let said = ask(command.args(args), &cancel);
            // This fails only if the window has already closed.
            let _ = proxy.send_event(Event::Said(which, said, cancel));
        });
    }

    pub fn said(&mut self, which: usize, said: Result<String, String>, cancel: &AtomicBool) {
        if !cancel.load(Ordering::Relaxed) {
            let said = said.map_err(|e| self.warn(format!("{}: {e}", INFO[which])));
            self.scripts.said[which] = said.ok();
            self.refresh();
        }
    }

    /// Starts key-handler with the marked files, or the current one.
    pub fn send_key(&mut self, key: &str) {
        let Some(mut command) = command("key-handler", self.options.null) else {
            return self.warn("there is no script goz/exec/key-handler".into());
        };
        command.arg(x_name(key));
        let files = match self.in_grid {
            true => self.list.marked(true),
            false => self.list.current().into_iter().collect(),
        };
        let input = lines(&files, self.options.end());
        let files = files.into_iter().map(Path::to_path_buf).collect();
        let (written, unwritten) = channel();
        self.scripts.unwritten = Some(unwritten);
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            let (files, problem) = handle(command, files, &input, written);
            let _ = proxy.send_event(Event::Handled(files, problem));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};

    /// A config folder with these scripts.
    fn folder(name: &str, scripts: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("goz-script-{}-{name}", std::process::id()));
        for (path, text) in scripts {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    #[test]
    fn our_own_scripts_come_first() {
        let scripts = ["goz/exec/a", "nsxiv/exec/a", "nsxiv/exec/b"].map(|path| (path, ""));
        let dir = folder("find", &scripts);
        assert_eq!(find(&dir, "a"), Some(dir.join("goz/exec/a")));
        assert_eq!(find(&dir, "b"), Some(dir.join("nsxiv/exec/b")));
        assert_eq!(find(&dir, "c"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn answers_do_not_wait_for_children_or_slow_scripts() {
        let dir = folder(
            "ask",
            &[
                ("child", "echo a; sleep 5 & echo \"b $1\""),
                ("silent", "sleep 5 &"),
                ("fail", "exit 3"),
                ("test", "echo c; false"),
                ("slow", "exec sleep 5"),
            ],
        );
        let run = |name, cancel| {
            let mut command = Command::new(dir.join(name));
            command.arg(OsString::from_vec(b"x\n\xFF".into()));
            ask(&mut command, &AtomicBool::new(cancel))
        };
        let start = Instant::now();
        assert_eq!(run("child", false), Ok("a b x \u{FFFD}".into()));
        assert_eq!(run("silent", false), Ok("".into()));
        assert_eq!(run("fail", false), Err("exit status: 3".into()));
        assert_eq!(run("test", false), Ok("c".into()));
        assert!(run("missing", false).unwrap_err().contains("os error 2"));
        assert!(run("slow", true).is_err());
        assert!(start.elapsed() < LIMIT);
        assert!(run("slow", false).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tells_what_key_handler_changed() {
        let text = "cd \"$(dirname \"$0\")\"; cat > got; echo new > b; rm c; exit 4";
        let dir = folder("handle", &[("run", text), ("deaf", "exit 0")]);
        let files = ["a", "b", "c"].map(|name| dir.join(name));
        files.iter().for_each(|file| fs::write(file, "").unwrap());
        let run = |name, input: &[u8]| {
            let (written, unwritten) = channel();
            let handled = handle(Command::new(dir.join(name)), files.to_vec(), input, written);
            assert!(unwritten.recv().is_err());
            handled
        };
        let (changed, problem) = run("run", b"a b\0\xFF\n");
        assert_eq!(changed, files[1..]);
        assert_eq!(problem.as_deref(), Some("exit status: 4"));
        assert_eq!(fs::read(dir.join("got")).unwrap(), b"a b\0\xFF\n");
        // More than a pipe holds, for a script that reads nothing.
        assert_eq!(run("deaf", &[b'x'; 1 << 20]), (vec![], None));
        assert!(run("missing", b"").1.is_some());
        fs::remove_dir_all(dir).unwrap();
    }
}
