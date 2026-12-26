//! Makes thumbnails, and keeps them on disk.

use crate::{
    args::Options,
    decode::{Frame, Picture, decode, guard},
    platform::{self, CACHE, SEPARATOR},
    runner::Runner,
    scan::home,
};
use image::{
    ImageDecoder, ImageEncoder, RgbaImage,
    codecs::webp::{WebPDecoder, WebPEncoder},
    imageops,
};
use std::{
    fs::{self, DirBuilder, File},
    io::{self, BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::{Duration, UNIX_EPOCH},
};

/// The longest sides that thumbnails are kept at.
pub const SIDES: [u32; 3] = [256, 512, 1024];

/// Starts the notes in a cache file. Then come the width and height of the
/// source, its size and modification time, and its path.
const MAGIC: &[u8] = b"goz1";
/// Where the notes tell the size, and the path.
const SOURCE_AT: usize = 4 + 4 + 4;
const PATH_AT: usize = SOURCE_AT + 8 + 16;

pub struct Thumbs {
    /// `None` if nothing may be read or written.
    dir: Option<PathBuf>,
    /// Folders, and whether to include those inside them.
    rules: Vec<(PathBuf, bool)>,
    deny: bool,
}

/// The folder of all cache files.
pub fn cache_dir() -> Option<PathBuf> {
    Some(home(CACHE)?.join("goz"))
}

/// The name for a path, the same in every version (FNV-1a).
fn file_name(path: &[u8], side: u32) -> String {
    let hash = path.iter().fold(0xcbf2_9ce4_8422_2325, |hash: u64, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{hash:016x}-{side}.webp")
}

/// Opens a cache file and reads its notes.
fn open(file: &Path) -> Option<(WebPDecoder<BufReader<File>>, Vec<u8>)> {
    let mut webp = WebPDecoder::new(BufReader::new(File::open(file).ok()?)).ok()?;
    let notes = webp.exif_metadata().ok()??;
    (notes.starts_with(MAGIC) && notes.len() > PATH_AT).then_some((webp, notes))
}

/// Reads a cache file, if its notes from `SOURCE_AT` are as given.
fn load(file: &Path, side: u32, source: &[u8]) -> Option<Picture> {
    let (webp, notes) = open(file)?;
    let (w, h) = webp.dimensions();
    if notes[SOURCE_AT..] != *source || w.max(h) > side {
        return None;
    }
    let mut pixels = vec![0; webp.total_bytes() as usize];
    webp.read_image(&mut pixels).ok()?;
    let number = |at| Some(u32::from_le_bytes(*notes[at..].first_chunk()?));
    let size = (number(4)?, number(8)?);
    let frame = Frame::new(RgbaImage::from_raw(w, h, pixels)?, Duration::ZERO);
    Some(Picture {
        size,
        ..Picture::new(frame, None, false)
    })
}

/// Writes a cache file. Readers see the old one or the new one, never half.
fn store(file: &Path, picture: &Picture, source: &[u8]) -> io::Result<()> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let temporary = file.with_file_name(format!("{}-{count}.tmp", process::id()));

    let (w, h) = picture.size;
    let notes = [MAGIC, &w.to_le_bytes(), &h.to_le_bytes(), source].concat();
    let mut bytes = Vec::new();
    let mut encoder = WebPEncoder::new_lossless(&mut bytes);
    // WebP can hold these.
    let _ = encoder.set_exif_metadata(notes);
    let image = &picture.frame.image;
    let encoded = image.write_with_encoder(encoder);
    encoded.map_err(io::Error::other)?;

    let dir = file.parent().unwrap_or(file);
    let mut folder = DirBuilder::new();
    // On Windows it lies in the folder of the user, which others cannot read.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.recursive(true).create(dir)?;
    let written = File::create_new(&temporary)
        .and_then(|mut file| file.write_all(&bytes))
        .and_then(|()| fs::rename(&temporary, file));
    if written.is_err() {
        let _ = fs::remove_file(temporary);
    }
    written
}

/// Shrinks a picture until its longest side fits. Never enlarges it.
fn shrink(picture: Picture, side: u32) -> Picture {
    let (w, h) = picture.size;
    let longest = w.max(h);
    if longest <= side {
        return picture;
    }
    let to = |v: u32| (u64::from(v) * u64::from(side) / u64::from(longest)).max(1) as u32;
    let image = imageops::thumbnail(&picture.frame.image, to(w), to(h));
    let frame = Frame::new(image, Duration::ZERO);
    Picture {
        size: (w, h),
        ..Picture::new(frame, None, picture.incomplete)
    }
}

pub fn clean_cache() -> Result<(), String> {
    let dir = cache_dir().ok_or_else(|| {
        let variable = if cfg!(windows) { CACHE[0] } else { "HOME" };
        format!("no cache folder: {variable} is not set")
    })?;
    clean(&dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// Whether `store` was interrupted here more than a day ago.
fn is_leftover(file: &fs::DirEntry) -> Option<bool> {
    let name = file.file_name().into_string().ok()?;
    let (process, count) = name.strip_suffix(".tmp")?.split_once('-')?;
    let numbers = [process, count].map(|text| text.parse::<u32>().is_ok());
    let age = file.metadata().ok()?.modified().ok()?.elapsed().ok()?;
    Some(numbers == [true; 2] && age.as_secs() > 24 * 60 * 60)
}

/// Deletes our own cache files whose source is gone, and nothing else.
fn clean(dir: &Path) -> io::Result<()> {
    let files = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        files => files?,
    };
    for file in files {
        let file = file?;
        // This does not follow links.
        if !file.file_type()?.is_file() {
            continue;
        }
        if is_leftover(&file) != Some(true) {
            let notes = guard(|| Ok(open(&file.path()).map(|(_, notes)| notes)));
            let Ok(Some(notes)) = notes else { continue };
            let path = &notes[PATH_AT..];
            let ours = |side| file.file_name() == *file_name(path, side);
            // Other errors do not tell whether it exists.
            let error = fs::symlink_metadata(platform::path(path.into())).err();
            let error = error.map(|e| e.kind());
            let gone = matches!(error, Some(ErrorKind::NotFound | ErrorKind::NotADirectory));
            if !gone || !SIDES.into_iter().any(ours) {
                continue;
            }
        }
        match fs::remove_file(file.path()) {
            // Another goz was faster.
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            removed => removed?,
        }
    }
    Ok(())
}

impl Thumbs {
    pub fn new(dir: Option<PathBuf>, o: &Options) -> Result<Self, String> {
        let rules = o.cache_rules.split(|&b| b == SEPARATOR);
        let rules = rules.filter(|rule| !rule.is_empty()).map(|rule| {
            let path = rule.strip_prefix(b"*");
            let given = platform::path(path.unwrap_or(rule).into());
            let real = fs::canonicalize(&given);
            let real = real.map_err(|e| format!("cache rule {}: {e}", given.display()))?;
            Ok((real, path.is_some()))
        });
        Ok(Thumbs {
            dir: dir.map(|dir| fs::canonicalize(&dir).unwrap_or(dir)),
            rules: rules.collect::<Result<_, String>>()?,
            deny: o.cache_deny,
        })
    }

    fn allows(&self, path: &Path) -> bool {
        let folder = path.parent().unwrap_or(path);
        let matches = self.rules.iter().any(|(rule, inside)| match inside {
            true => folder.starts_with(rule),
            false => folder == rule,
        });
        self.rules.is_empty() || matches != self.deny
    }

    /// The cache file for an image, if there may be one, and what its notes
    /// must say.
    fn entry(&self, path: &Path, side: u32) -> Option<(PathBuf, Vec<u8>)> {
        let dir = self.dir.as_ref()?;
        let path = fs::canonicalize(path).ok()?;
        if !self.allows(&path) || path.starts_with(dir) {
            return None;
        }
        let about = fs::metadata(&path).ok()?;
        let time = about.modified().ok()?.duration_since(UNIX_EPOCH);
        let time = time.map_or_else(
            |before| -(before.duration().as_nanos() as i128),
            |after| after.as_nanos() as i128,
        );
        let path = path.as_os_str().as_encoded_bytes();
        let source = [&about.len().to_le_bytes(), &time.to_le_bytes()[..], path].concat();
        Some((dir.join(file_name(path, side)), source))
    }

    /// Reads a thumbnail from disk, or else makes and stores it. Also tells
    /// whether storing worked.
    pub fn get(
        &self,
        path: &Path,
        side: u32,
        runner: Runner,
    ) -> Result<(Picture, io::Result<()>), String> {
        // Taken before decoding, so that a later change is noticed.
        let entry = self.entry(path, side);
        if let Some((file, source)) = &entry
            && let Ok(Some(picture)) = guard(|| Ok(load(file, side, source)))
        {
            return Ok((picture, Ok(())));
        }
        let picture = shrink(decode(path, runner)?, side);
        // Small images open as fast as their thumbnail would.
        let (w, h) = picture.size;
        let stored = match entry {
            Some((file, source)) if w.max(h) > side => store(&file, &picture, &source),
            _ => Ok(()),
        };
        Ok((picture, stored))
    }

    /// Makes the missing thumbnails of all files. Returns whether any file
    /// could be opened.
    pub fn update(&self, files: &[PathBuf], report: impl Fn(String) + Sync) -> bool {
        let (next, good) = (AtomicUsize::new(0), AtomicBool::new(false));
        let work = || {
            while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                let made = self.get(path, SIDES[0], Runner::default());
                good.fetch_or(made.is_ok(), Ordering::Relaxed);
                let stored = made.and_then(|(_, stored)| stored.map_err(|e| format!("cache: {e}")));
                if let Err(e) = stored {
                    report(format!("{}: {e}", path.display()));
                }
            }
        };
        let cores = thread::available_parallelism().map_or(1, usize::from);
        thread::scope(|s| (0..cores).for_each(|_| drop(s.spawn(work))));
        good.into_inner()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::{env, time::SystemTime};

    /// A folder with images, and a cache folder next to it that does not exist.
    fn folder(name: &str) -> (PathBuf, PathBuf) {
        let dir = env::temp_dir().join(format!("goz-thumbs-{}-{name}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        (dir.clone(), dir.join("cache"))
    }

    fn thumbs(cache: &Path) -> Thumbs {
        Thumbs::new(Some(cache.into()), &Options::default()).unwrap()
    }

    fn save(path: &Path, color: [u8; 4]) {
        let image = RgbaImage::from_pixel(600, 300, Rgba(color));
        image.save(path).unwrap();
    }

    fn color(thumbs: &Thumbs, path: &Path, side: u32) -> [u8; 4] {
        let (picture, stored) = thumbs.get(path, side, Runner::default()).unwrap();
        stored.unwrap();
        assert_eq!(picture.size, (600, 300));
        let image = &picture.frame.image;
        assert_eq!(image.dimensions(), (side.min(600), side.min(600) / 2));
        image.get_pixel(5, 5).0
    }

    fn names(dir: &Path) -> Vec<String> {
        let names = fs::read_dir(dir).unwrap();
        let names = names.map(|f| f.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn set_time(path: &Path, seconds: u64) {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }

    #[test]
    fn names_never_change() {
        assert_eq!(file_name(b"/a", 256), "07d66707b49cd92d-256.webp");
        assert_ne!(file_name(b"/a", 256), file_name(b"/b", 256));
    }

    #[test]
    fn a_change_of_time_or_size_makes_a_new_one() {
        let (dir, cache) = folder("stale");
        let name = if cfg!(windows) {
            "ı ş.png"
        } else {
            "ı\n.png"
        };
        let (file, thumbs) = (dir.join(name), thumbs(&cache));
        save(&file, [200, 0, 0, 128]);
        set_time(&file, 1000);
        assert_eq!(color(&thumbs, &file, 256), [100, 0, 0, 128]);
        let length = fs::metadata(&file).unwrap().len();
        // Garbage of the same size and time shows that the cache is used.
        fs::write(&file, vec![0; length as usize]).unwrap();
        set_time(&file, 1000);
        assert_eq!(color(&thumbs, &file, 256), [100, 0, 0, 128]);
        assert!(thumbs.get(&file, 512, Runner::default()).is_err());
        set_time(&file, 1001);
        assert!(thumbs.get(&file, 256, Runner::default()).is_err());
        fs::write(&file, vec![0; length as usize + 1]).unwrap();
        set_time(&file, 1000);
        assert!(thumbs.get(&file, 256, Runner::default()).is_err());

        save(&file, [0, 0, 200, 255]);
        assert_eq!(color(&thumbs, &file, 256), [0, 0, 200, 255]);
        assert_eq!(color(&thumbs, &file, 512), [0, 0, 200, 255]);
        assert_eq!(names(&cache).len(), 2, "one for each size, and no others");
        // At this size nothing would be saved.
        color(&thumbs, &file, 1024);
        assert_eq!(names(&cache).len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn survives_bad_entries_and_folders() {
        let (dir, cache) = folder("bad");
        let (file, thumbs) = (dir.join("a.png"), thumbs(&cache));
        save(&file, [9, 90, 200, 255]);
        color(&thumbs, &file, 256);
        let (entry, source) = thumbs.entry(&file, 256).unwrap();
        let good = fs::read(&entry).unwrap();
        let other = dir.join("b.png");
        save(&other, [1, 1, 1, 255]);
        color(&thumbs, &other, 256);
        // Another file's entry, as if both paths had the same hash.
        let foreign = fs::read(thumbs.entry(&other, 256).unwrap().0).unwrap();
        for bytes in [&b""[..], b"text", &good[..good.len() / 2], &foreign] {
            fs::write(&entry, bytes).unwrap();
            assert!(load(&entry, 256, &source).is_none());
            assert_eq!(color(&thumbs, &file, 256), [9, 90, 200, 255]);
            let replaced = load(&entry, 256, &source);
            assert!(replaced.is_some());
        }
        for i in 0..good.len() {
            let mut bytes = good.clone();
            bytes[i] ^= 0xFF;
            fs::write(&entry, bytes).unwrap();
            let _ = guard(|| Ok(load(&entry, 256, &source)));
        }
        // A file where the folder should be: root could write anywhere else.
        let blocked = Thumbs::new(Some(file.clone()), &Options::default()).unwrap();
        let (picture, stored) = blocked.get(&other, 256, Runner::default()).unwrap();
        assert!(stored.is_err() && picture.size == (600, 300));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rules_choose_what_is_kept() {
        let (dir, cache) = folder("rules");
        fs::create_dir_all(dir.join("in/deep")).unwrap();
        fs::create_dir_all(dir.join("inner")).unwrap();
        #[cfg(unix)]
        symlink(dir.join("in"), dir.join("link")).unwrap();
        let link = if cfg!(windows) { "in/" } else { "link/" };
        let kept = |rules: String, deny| {
            let options = Options {
                cache_rules: rules.into_bytes(),
                cache_deny: deny,
                ..Default::default()
            };
            let thumbs = Thumbs::new(Some(cache.clone()), &options).unwrap();
            ["a", "in/a", "in/deep/a", "inner/a"].map(|file| thumbs.allows(&dir.join(file)))
        };
        let at = |name: &str| dir.join(name).display().to_string();
        let both = [at(""), at("in/deep")].join(&char::from(SEPARATOR).to_string());
        let root = dir.ancestors().last().unwrap().display();
        for (rules, expected) in [
            (at("in"), [false, true, false, false]),
            (format!("*{}", at(link)), [false, true, true, false]),
            (both, [true, false, true, false]),
            (format!("*{root}"), [true; 4]),
        ] {
            assert_eq!(kept(rules.clone(), false), expected, "{rules}");
            assert_eq!(kept(rules, true), expected.map(|kept| !kept));
        }
        assert_eq!(kept(String::new(), true), [true; 4]);
        let options = Options {
            cache_rules: b"/no/such/folder".into(),
            ..Default::default()
        };
        assert!(Thumbs::new(None, &options).is_err());

        let inside = cache.join("x.png");
        fs::create_dir_all(&cache).unwrap();
        save(&inside, [0; 4]);
        assert!(thumbs(&cache).entry(&inside, 256).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cleaning_deletes_only_our_orphans() {
        let (dir, cache) = folder("clean");
        let thumbs = thumbs(&cache);
        assert!(clean(&cache).is_ok(), "no cache yet");
        let [kept, gone] = ["kept.png", "gone.png"].map(|name| dir.join(name));
        for file in [&kept, &gone] {
            save(file, [5, 5, 5, 255]);
            color(&thumbs, file, 256);
            color(&thumbs, file, 512);
        }
        let [orphan, orphan2] = [256, 512].map(|side| thumbs.entry(&gone, side).unwrap().0);
        fs::remove_file(&gone).unwrap();

        // Everything here looks like an orphan at first sight.
        let outside = dir.join("outside");
        fs::create_dir(&outside).unwrap();
        let name = orphan.file_name().unwrap();
        fs::copy(&orphan, outside.join(name)).unwrap();
        #[cfg(unix)]
        symlink(&outside, cache.join("folder")).unwrap();
        fs::create_dir(cache.join("sub")).unwrap();
        fs::copy(&orphan, cache.join("sub").join(name)).unwrap();
        fs::copy(&orphan, cache.join("renamed.webp")).unwrap();
        fs::write(cache.join("0123456789abcdef-256.webp"), "mine").unwrap();
        save(&cache.join("photo.png"), [0; 4]);
        fs::rename(&orphan2, outside.join("target")).unwrap();
        #[cfg(unix)]
        symlink(outside.join("target"), &orphan2).unwrap();
        for name in ["12-0.tmp", "12-1.tmp", "12-2.tmp", "mine-3.tmp", "12.tmp"] {
            fs::write(cache.join(name), "").unwrap();
            if name != "12-2.tmp" {
                set_time(&cache.join(name), 1000);
            }
        }

        let before = names(&cache);
        clean(&cache).unwrap();
        let after = names(&cache);
        let deleted: Vec<_> = before.iter().filter(|n| !after.contains(n)).collect();
        let name = name.to_str().unwrap();
        assert_eq!(deleted.len(), 3, "{deleted:?}");
        let is_deleted = |name: &str| deleted.iter().any(|n| *n == name);
        assert!([name, "12-0.tmp", "12-1.tmp"].into_iter().all(is_deleted));
        assert_eq!(names(&outside).len(), 2);
        assert_eq!(names(&cache.join("sub")).len(), 1);
        assert_eq!(color(&thumbs, &kept, 256), [5, 5, 5, 255]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn updates_all_files_and_reports_bad_ones() {
        let (dir, cache) = folder("update");
        let thumbs = thumbs(&cache);
        let mut files: Vec<_> = (0..9).map(|i| dir.join(format!("{i}.png"))).collect();
        files.iter().for_each(|file| save(file, [7; 4]));
        fs::write(&files[3], "bad").unwrap();
        let problems = AtomicUsize::new(0);
        let report = |_| {
            problems.fetch_add(1, Ordering::Relaxed);
        };
        assert!(thumbs.update(&files, report));
        assert_eq!((names(&cache).len(), problems.into_inner()), (8, 1));
        files = files.split_off(3);
        files.truncate(1);
        assert!(!thumbs.update(&files, |_| {}));
        fs::remove_dir_all(dir).unwrap();
    }
}
