# göz architecture
Scope: the viewer core and the nsxiv workflow (thumbnails, marks, pipes, scripts, slideshow). Binary and crate name: `goz`. Keys, screens, config and command line are covered in the UX design.

**Status:** milestones 1 to 6 are built. Items marked *measured* come from a throwaway test on a 4-core cloud machine; all other numbers are targets or defaults to tune.

## 1. Principles
1. The UI thread never decodes, reads directories, or waits for a script.
2. Every file becomes the same internal model, so all animated formats share one player.
3. A broken file shows an error for that file. It does not close the viewer.
4. Memory use does not grow with the folder size.

## 2. Dependencies
| Need | Choice | Reason |
|---|---|---|
| Window | `winit 0.30.13` | Wayland, X11 and Windows |
| Text | `ab_glyph 0.2.33` | See below |
| Drawing | `glow 0.17`, `glutin 0.32.3`, `glutin-winit 0.5` | See below |
| Common formats | `image 0.25.10` | GIF, WebP, PNG/APNG, JPEG, TIFF, BMP, ICO, QOI and others. No EXR: it adds 7 crates |
| JPEG XL | `jxl 0.8.0` | Used directly: the `image` integration returns one frame only. SSE4.2, AVX and NEON code only: AVX-512 was no faster |
| Colour | `moxcms 0.8` | Same line `image` uses; 0.9 would compile a second copy |
| Resize, Exif orientation | `image` | Its `thumbnail` function averages all pixels, and is quick next to decoding |
| Exif details | `kamadak-exif 0.6.2` | Brings one small crate; `image` only reads the orientation |
| Names of keys | `xkeysym 0.2.1` | Used by `winit` anyway |
| File changes, settings, scripts | none | See sections 7 and 11; the settings use a small part of TOML |

**Own text, not egui.** Each line is drawn on the CPU into an image that the same shader shows; badges in the grid use the same code. *Measured* as additions to our 109 crates and to a small winit program:

| Choice | Crates | Binary |
|---|---|---|
| `ab_glyph` (chosen) | +4 | +0.14 MB, and 0.11 MB for the font |
| `fontdue` | +8 | +0.11 MB, and the font; it parses whole fonts up front, which is slow for large ones |
| `egui`, `egui_glow`, `egui-winit` | +46 | +4.3 MB |

**Font.** We bundle a subset of Noto Sans (OFL 1.1, licence in `assets/`) with Latin, Greek and Cyrillic, so the bar looks the same everywhere and needs no setup. For any other character a thread asks `fc-match` for a system font that has it; without one a box is drawn. Text is not shaped: Arabic letters stay unjoined and in reading order from the left, and Indic marks may be misplaced. The window title, drawn by the desktop, is correct. Subset made with `pyftsubset --layout-features= --no-hinting --notdef-outline`.

**glow, not wgpu.** We draw textured rectangles, which OpenGL handles with fewer dependencies. Startup should also be quicker, but that is an expectation to check in milestone 1.

## 3. Modules
```
main        start-up, exit code, stdout output
args        command line
app         state, and reactions to events (keys: what keys and the pointer do; status: what the text says)
list        file list, marks, position history (scan: folders and stdin; slideshow: its clock)
decode      format detection, Decoder trait, one file per backend
model       ImageInfo, Frame, Pixels
loader      worker pool, priorities, cancellation, cache
player      animation clock and frame queue
runner      threads for a decoder, and its cancel flag (and color: conversion to sRGB)
render      GL textures, tiles, shader (zoom, rotate, gamma, brightness, contrast)
bar, text   status bar and messages; drawing text
grid        layout of thumbnail mode, and movement in it (thumbmode: what the mode shows and does)
thumbs      thumbnail generation and disk cache
script      key-handler, info and title scripts
watch       notices when the current file changes
config      settings file (bindings: actions, default keys, names of keys)
overlay     what the panel says, and the count of frames (photo: Exif data)
```

The worker queue is a `Mutex` and a `Condvar`, not a channel crate. `window` holds the OpenGL setup. What differs between systems is in `unix` and `windows`, which have the same names; `main` picks one as `platform`. The one for Windows also stands in for `script` and `desktop`. The command line has its own small parser, because grouped short flags with values must work as in nsxiv.

`app` ties the parts together. Everything with rules worth testing (list, grid, queue, player, slideshow, view, arguments, text) knows nothing of windows or threads.

## 4. Image model
```rust
struct ImageInfo {
    size: (u32, u32),          // after orientation
    format: Format,
    animation: Option<Loops>,  // Infinite or Times(n); None = still
    has_alpha: bool,
}
struct Frame { pixels: Arc<Pixels>, delay: Duration, warning: Option<Warning> }  // e.g. Incomplete
struct Pixels { size: (u32, u32), rgba8: Vec<u8> }   // sRGB, premultiplied alpha
```

- **Pixels are 8-bit sRGB RGBA** in this version. 16-bit and HDR sources are converted down. HDR output would need a new `Pixels` variant, which is why the type is kept separate.
- **Frames are whole canvases.** Backends handle partial frames and disposal.
- **Orientation is applied once, in the backend.** `jxl` already applies it by default, so Exif orientation must not be applied to JXL again.
- **Delays:** keep the file's value, except that delays of 10 ms or less become 100 ms, following common browser behaviour.

### Animation
Animations are streamed. A worker keeps a small queue of decoded frames ahead of the player.

- **Frames are kept as changes.** The decoding thread compares each whole frame with the one before, in squares of 32 px, and passes on only the squares that differ. Only those are kept and uploaded, whatever the format. If they fit in 128 MB, looping decodes nothing. Otherwise only the queue is held, and the file is decoded again at each loop. The player owns these frames; the cache holds an animation's first frame at most.
- *Measured* with software rendering on a 1920x1080 pixel-art GIF at 20 frames per second whose lights flicker: göz itself, without the driver's threads, went from 55% of a core to 3%, and 150 frames took about 90 MB instead of 1.2 GB. A GIF in which every pixel changes gains nothing: 800x600 past the limit still takes about 20% of a core to decode.
- Stepping backward in a streamed animation decodes again from the start (0.6 s for 39 frames of that GIF). `jxl` can seek to a frame, so JXL can improve on this later.
- If decoding falls behind, show frames late. Do not skip them. An animation in a hidden window waits: Wayland holds back redraws, and on X11 we ask whether the window is minimized, and while it is, four times a second whether it is back, because window managers need not ask for a redraw then. X11 does not tell of a window that is covered, or hidden without being marked as minimized.
- A GIF's loop count is the number of repeats after the first play, as in Firefox, Chrome and Safari; without one it plays once. The other formats store the total.

## 5. Decoding
```rust
trait Decoder: Send {
    fn info(&self) -> &ImageInfo;
    fn next_frame(&mut self, cancel: &Cancel) -> Result<Option<Frame>, DecodeError>;
}
fn open(source: Source, limits: Limits) -> Result<Box<dyn Decoder>, DecodeError>;
```

**Routing.** Read the first bytes and match the signature. The extension is only a fallback for formats with no reliable signature, such as TGA. A JXL file named `.png` therefore opens. SVG, AVIF, HEIC and RAW arrive later as new backends, with no change to the trait.

| Content | Backend |
|---|---|
| JXL codestream or container | `jxl` |
| GIF, WebP, APNG | `image` animation decoders |
| Everything else in scope | `image` still decoders |

**JPEG XL.** `jxl 0.8.0` offers frame durations, seeking and a hook for our own threads. Its **crop and reduced-size decoding exist only on the unreleased `main` branch**. Until a release has them, JXL thumbnails need a full decode. We will not depend on a git revision.

*Measured* with `jxl 0.8.0` on 4 cores, 4 runs each; threaded pixels were identical to single-threaded. A 23.7 MP photo took 1,462–1,743 ms on one thread and **418–456 ms on four**; a 28 MP file 550–941 and 189–282 ms; a 3.4 MP file 81–88 and 35–43 ms. A synthetic 4K lossless WebP took 43 ms and came back pixel-identical.

`flush_pixels` can also draw a progressive preview (tried on one file). It was not shown to help fast local files, so it is an option for slow storage, not part of this version.

### Truncated files
In the code, a still image is one function and an animation is an iterator of frames; the trait arrives with the first backend that needs it. A damaged file yields a `Frame` with `warning: Incomplete` where the published crate gives usable pixels, and an error otherwise. Read from the crate sources; then tested on truncated files of each format.

| Backend | Partial still image? |
|---|---|
| `jxl` | Yes if cut short: on `NeedMoreInput` at end of file, call `flush_pixels`. If it draws nothing, or the data is corrupt, show an error |
| JPEG | Yes, but `image` returns success with no signal. We mark it incomplete when the end marker is missing, so damage mid-file goes unmarked |
| PNG, uncompressed BMP | Yes: rows are written to our buffer before the error. The API does not promise this, so a test must guard it; 16-bit PNG rows also need our own byte swap |
| GIF (first frame) | Only when the frame spans the canvas width, through the still decoder |
| WebP | No: error. Lossless pixels are unfinished until the last step, and lossy ones are returned only when complete |
| Other formats | Not checked: error |

**Animations** (GIF, WebP, APNG, JXL): a broken frame is dropped, not shown in part. If at least one good frame came first, `next_frame` errors, and the player loops the good frames with a notice. Except in WebP: a file cut short does not open, and frames after a damaged one are dropped without a notice.

## 6. Safety against bad files
`jxl 0.8.0` decoded 72 of its 82 sample files, and two of the 10 failures were **panics** (`squeeze_1px_tiles_tall`, `squeeze_1px_tiles_wide`). Eight of the 10, including both panics, decode with the same code on unreleased `main`. One is invalid by design. The last, `large_header`, needs `max_profile_level = Main10`. We set that, because valid files use it and `sample_limit`, which counts every channel, still bounds memory. With these settings goz opens 74 of the 82, counting the first frame of the invalid one. Upgrade when a release contains the fixes; the guards below stay either way.

- Each decode call runs inside `catch_unwind`. A panic becomes `DecodeError::Crashed` and that decoder is dropped. Release builds must therefore keep `panic = "unwind"`.
- Check dimensions before allocating. Defaults: 65,535 px per side and 1 GB decoded per frame.
- Pass limits to the backend too: `set_limits` in `image`, `sample_limit` in `jxl`. The WebP decoder in `image` does not override `set_limits`, so our own check matters there.
- `catch_unwind` does not stop out-of-memory aborts or stack overflows. A separate decoding process would, and is left as a possible later change.

## 7. Loading
**Workers:** `max(2, cores - 1)` threads share one priority queue: the current image, then its neighbours (next first, following the direction of travel). In thumbnail mode it holds instead the visible thumbnails, then those one screen below and one above, 100 each way at most. Nothing else is made in advance, so a folder of 20,000 files causes no more work than a small one; `--update-cache` makes the rest. One worker is reserved for priority 1, so background work can never block opening an image.

**Sharing the CPU.** `jxl` decodes on one thread unless we pass a parallel runner:
- Background jobs (preloads, thumbnails) decode on one thread each. Together they use at most cores - 1.
- The current image's runner uses one thread per core. Jobs already under way may compete with it for a moment, which the operating system shares out; counting free cores ourselves was tried and brought no gain.
- No new background job starts while the current image is decoding. Helper threads are created per step: a 24 MP file takes four steps, so reusing them would gain nothing.

**Cancellation.** Every job carries a number and a cancel flag. Moving on raises the flag, which makes the job's next file read fail. JPEG XL also checks between its parts. A decoder that has already read the whole file, such as JPEG, runs to the end; a finished thumbnail is stored even then. Results of cancelled jobs are dropped.

**Stale results.** The UI shows a result only if its path is the current one and its job is newer than the last reload.

**Fast navigation.** While a key is held, decode only the image landed on. Key presses that arrive together cause one load, so slow uploads never leave a backlog to work through. Until it is ready, show its thumbnail scaled up, if it is in memory; reading one from disk is left to later. The bar shows a loading mark after 150 ms.

**Memory.** Decoded pixels are kept for the current image and its two neighbours only; the rest is dropped as soon as the user moves on, so memory use does not grow with the number of images seen. Going back further decodes again. The current image's pixels could go once they are on the GPU, but it becomes a neighbour with the next step, and would then need decoding again; they are dropped if there is no neighbour. An image over 128 MB (33 megapixels) is neither loaded in advance nor kept. Thumbnails are kept while they are on screen or nearby, as the disk cache has the rest.

Freed pixels must also go back to the system. By default glibc raises the size from which it does that, up to 32 MB, so `main` fixes it at 256 KB. That saved 20 to 45 MB with large GIFs and photos.

*Measured* with software rendering, where textures also use main memory. After 30 and after 200 images it was the same: 147 MB for 2 MP photos (757 before, with a 512 MB cache) and 510 MB for 24 MP ones (716 before). Those 510 MB are 275 for three images, about 120 for the texture and its mipmaps, and the rest for the program and driver. While moving quickly, decodes under way added up to 180 MB. The smallest thumbnails in a 1920x1080 window took 400 MB at first (570 before) and up to 500 while paging (1,240 before); in a 3840x2160 one, 1.2 GB. On a GPU the texture memory should move to the card; not yet tried.

**File changes.** Every 500 ms the window's own timer compares the modification time, size and inode (on Windows the creation time) of the current file with those it had when read. That also finds replaced files, works on network drives and needs no crate, unlike `notify`. A change counts if the next look finds nothing new. The old image stays until the new one is ready, and also if that is incomplete or broken. Zoom and position are kept if the size is the same.

**Frames per second** counts what was drawn in the last second. It never causes drawing, except once when it becomes "idle". *Measured* over the GIF of section 4, the open panel costs less than 1% of a core.

## 8. Drawing
- Upload once per frame of content. Zoom, pan, rotate, flip, gamma, brightness and contrast are shader inputs, so they never decode or upload again.
- **Large images** use one texture when the GPU allows it. Larger ones are split into tiles of 4096 px that share a one-pixel border to avoid seams. Milestone 1 uploads all tiles at once; uploading only visible ones, a few per frame, comes with the loader.
- When zoomed out, GPU mipmaps avoid shimmer. They are made only when first needed, so an animation at 100% or more never pays for them. A reduced copy made by a worker can replace them if tile uploads prove slow.
- Smooth filtering by default; nearest-neighbour when anti-aliasing is off.
- Alpha is premultiplied by the worker, because filtering straight alpha bleeds hidden colours. The shader adds the checkerboard or background colour.
- Redraw only on input, a new result, or the next animation frame. Idle CPU use should be near zero.

## 9. Colour
Workers convert from the embedded ICC profile to sRGB with `moxcms`. Files without a profile are treated as sRGB. A broken profile is ignored. RGB and grayscale profiles are applied; CMYK images are converted by the decoder without their profile. HDR JPEG XL is tone mapped through the profile the decoder supplies: highlights are compressed, not clipped. Display profiles and HDR output are out of scope for this version, so colours on wide-gamut screens may look oversaturated.

## 10. Thumbnails
- Location: `$XDG_CACHE_HOME/goz/`, on Windows `%LOCALAPPDATA%\goz`, with access for the user only. Entries are named by a hash (FNV-1a) of the resolved path, and the size.
- Each entry stores source path, size and modification time, and the size of the image, in the Exif chunk of the WebP file. A mismatch or a damaged entry means regenerate.
- Store as lossless WebP on the longest side at 256, 512 or 1024 px, written to a temporary file and then renamed. Use the smallest size that covers the cell in physical pixels. Larger ones are made only for visible cells when needed; until ready, the smaller one is scaled up. Cells stop at 1024 px, and images are never enlarged for storage. Images no larger than the thumbnail are not stored, as they open just as fast.
- A folder that cannot be written costs only speed; `--update-cache` reports it.
- `-c` looks only at regular files directly in the folder, and follows no links. It deletes a file only if it holds our notes, its name matches the path in them, and that path is gone. Images on a drive that is not mounted count as gone, as in nsxiv.
- The thumbnail that cameras embed in JPEGs is not used: at the usual 160x120 it is too small even for the smallest stored size. It could save the user most of the wait for a first, blurry picture (a 24 MP photo takes 250 ms, *measured*), but not the full decode.
- Private mode reads and writes nothing on disk. Directory allow and deny lists match nsxiv; a denied folder's thumbnails are not read either.
- The shared freedesktop thumbnail cache is not used, because nsxiv's rules differ from it.

## 11. Scripts
nsxiv stops responding until `key-handler` exits. göz does not.

- The script runs as a child process, with paths written to stdin from a helper thread.
- Meanwhile the window redraws and allows viewing. A second script call is refused with a message.
- On exit, modification times, sizes and inodes are compared and changed files reload. Deleted files leave the list.
- The argument format, stdin format and `NSXIV_USING_NULL` variable match nsxiv, so existing scripts run unchanged. Scripts that call X11 tools such as `xclip` still need X11 or XWayland.
- Info and title scripts run in the background, limited to one at a time each. Only the newest result is shown, and one that takes over 2 s is stopped.
- Their output, up to 4 KB, is read when they end, without waiting for its end: a child of the script may hold it open for long.
- Paths are passed as raw bytes and never through a shell.

## 12. Testing
| Kind | Covers |
|---|---|
| Unit | `app` actions, list and marks, zoom arithmetic, animation clock |
| Decode samples | Frame count, delays, loops, orientation, ICC, and pixel hashes per format |
| Bad files | Truncated (each row of the section 5 table), oversized, wrong extension, and the two `jxl` panic files |
| Concurrency | Late results never replace the current image; only near images stay in memory |
| Scripts | nsxiv's example handler format, names with spaces and newlines, slow script |
| Smoke | Open, navigate and quit under virtual X11 and Wayland displays |

**Targets** on a 4-core machine with files already in the disk cache:

| Measure | Target |
|---|---|
| Start to first pixels, 12 MP JPEG | under 250 ms |
| Next image, preloaded | under 16 ms to visible (measured for 24 MP: about 90–130 ms with software rendering: 50–60 to copy 96 MB into the texture, 30–40 for mipmaps, the rest drawing. A GPU makes mipmaps itself, but the copy may still exceed 16 ms; not yet tried) |
| Pan and zoom, 24 MP | 60 frames per second |
| 24 MP JXL as current image, 4 threads | under 500 ms (decoding alone: 418–456 ms). *Measured* from launch to shown with software rendering: 320–380 ms for a 24 MP lossy photo and 940–1,030 ms for a lossless one. A 24 MP HDR photo takes 760–840 ms: about 500 to decode, 110 to convert its colours, 100 to upload |
| 1,000 cached thumbnails | grid usable in under 300 ms (*measured* from launch with software rendering: 145–172 ms; 505 on the very first start, when the driver compiles its shaders). Without a cache, 18 JPEGs of 12 and 24 MP took 2.1 s and six 24 MP JXLs 2.8 s |
| Idle CPU | below 1% |
| Memory | under 200 MB for ordinary photos and GIFs, under 700 MB for 24 MP photos |

## 13. Risks
| Risk | Response |
|---|---|
| `jxl` is young: 0.8.0 fails on 8 sample files that `main` decodes | One backend file, pinned version, panic guard; upgrade when released |
| JXL thumbnails are slow for large photos | Low priority, disk cache; adopt reduced-size decoding once released |
| A decoder aborts the process | Limits first; separate process if it happens in practice |
| Missing or poor OpenGL drivers | Clear start-up error; test with Mesa software rendering |
| `winit` marks drag and drop as incomplete on Linux | Do not rely on it in this version |

## 14. Milestones
**1.** Window, one still image, zoom and pan. Check start-up time and the glow choice here. **2.** Loader, preloading, cache and every still format. **3.** GIF, WebP, APNG and JXL animation. **4.** File list, marks, pipes and slideshow. **5.** Thumbnail grid and cache. **6.** Scripts, reload on change, bad-file tests.
