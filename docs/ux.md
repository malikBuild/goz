# göz: UX spec (viewer core + nsxiv workflow)

Command, crate, app id: `goz`. Display name: göz, Turkish for "eye".
Rule: an nsxiv user's keys, pipes and scripts work unless listed under **Differences**.
Baseline: the nsxiv(1) man page, checked against nsxiv's source (commit a15c627).
Windows: no scripts, `key-handler`, `--set-default`, `--unset-default` (exit 2 with a message) or `-e`, and `-N` does nothing. Other differences are marked **Windows** below.

## 1. Modes

**Image mode** (default)
```
+--------------------------------------------------+
|                                        :.........|
|                                        : panel   |
|                  image                 : space   |
|                                        : (later) |
|                                        :.........|
+--------------------------------------------------+
| holiday/cat.jxl  1920x1080     > 3/12  85%  * 4/210 |
+--------------------------------------------------+
```
**Thumbnail mode** (`Return` toggles; keeps the selection)
```
+--------------------------------------------------+
|  +------+  +======+  +------+  +------+          |
|  | img  |  | img  |  | img *|  |      |          |
|  +------+  +======+  +------+  +------+          |
|             selected   marked    loading         |
+--------------------------------------------------+
| cat.jxl                                * 1  2/210 |
+--------------------------------------------------+
```
- Names appear only in the status bar. Images smaller than a cell are not enlarged. Marks are a `*` in a coloured square at the corner.
- The right side is reserved for the later metadata/histogram panel. It is empty and takes no width until then. Fit modes use the area left over.

## 2. Status bar
- Left: path as given and size in pixels, or the output of `image-info` / `thumb-info`. The window title holds the file name only.
- Right: count being typed, `recursive` if subfolders are included, `scanning` while files are being looked for, slideshow delay, gamma/brightness/contrast if changed, frame `3/12` with play/pause, zoom, mark `*`, position `4/210`. When narrow, the left text shortens first, from its start.
- Notices replace the left text for 4 seconds. A file that cannot be shown has its error in the middle of the window for as long as it is current.

## 3. Default keys
A number typed first is the *count* `n`. `Esc` clears it. Without a count, `n` is 1 unless stated.

**Both modes**
| Key | Action |
|---|---|
| `q` / `Q` | Quit / quit, and with `-o` print the current file if none are marked |
| `Return` | Switch mode / open selection |
| `f` / `b` | Fullscreen / status bar |
| `Ctrl-x` *key* | Send *key* to the key-handler |
| `g` / `G` | First / last, or image `n` |
| `r` / `D` | Reload / remove from list (**never** deletes the file) |
| `Ctrl-r` | **Added:** subfolders on / off, see section 7 |
| `Ctrl-h j k l`, `Ctrl-arrows` | Scroll one screen (in thumbnail mode only up and down) |
| `+` / `-` | Zoom in / out (in thumbnail mode, cell size, up to 1024 px) |
| `m` / `M` | Toggle mark / apply to range since last mark |
| `Ctrl-m` / `Ctrl-u` | Invert marks / clear marks |
| `N` / `P` | `n` marked images forward / back |
| `{` `}` `Ctrl-g` | Gamma down / up / reset |
| `Ctrl-[` `Ctrl-]` | Brightness down / up |
| `(` `)` | Contrast down / up |

**Thumbnail mode:** `h j k l` or arrows move `n` cells; `R` reloads all thumbnails, and makes those anew whose file changed. The selection always stays on screen. Keys of image mode do nothing here.

**Image mode**
| Key | Action |
|---|---|
| `n` `Space` / `p` `Backspace` | `n` images forward / back, starting at the top-left corner |
| `]` / `[` | `n`x10 images forward / back |
| `Ctrl-6` | Previously viewed image |
| `Ctrl-n` / `Ctrl-p` | `n` frames forward / back |
| `Ctrl-a` `Ctrl-Space` | Play / stop animation |
| `h j k l`, arrows | Pan 1/5 window, or `n` pixels |
| `H J K L` / `z` | Go to left, bottom, top, right edge / centre |
| `=` | 100%, or `n`% |
| `w` `W` `F` `e` `E` | Fit down / fit / fill / width / height |
| `<` `>` `?` | Rotate left / right / 180° (view only) |
| <code>&#124;</code> / `_` | Flip horizontally / vertically (view only) |
| `a` / `A` | Anti-aliasing / checkerboard for transparency |
| `s` | Slideshow on/off, or start with `n` seconds |

**Added:** `Esc` cancels count, prefix or help, and otherwise does nothing. `i` and `F1` open a panel over the image; only one is open at a time.

- **`i` details:** name, position, format, pixels, file size, zoom, frames drawn in the last second ("idle" if none), the frame and rate of an animation, and from Exif the camera, lens, date, exposure, aperture, ISO and focal length. What is unknown is left out, and the GPS position is never shown. It follows the current image and is hidden among thumbnails. Not found: Exif data that a JPEG XL file keeps compressed or after the image.
- **`F1` help:** the keys in effect for the current mode.
- If a panel does not fit, the same key turns to the next page, and closes it after the last.

**Reserved for editing tools** (unbound now; pressing one does nothing):
`I` histogram, `o` overview, `c` crop, `C` resize, `S` save as, `u` undo, `y` copy, `/` filter, `t` sort, `F2` rename, `Delete` trash, `Alt-0..5` rating.

## 4. Mouse
| Input | Image mode | Thumbnail mode |
|---|---|---|
| Left click | Right third next, left third previous, middle nothing | Select; double-click opens |
| Left drag | Pan (**added**) | - |
| Ctrl + left drag | Pan | - |
| Middle hold | Not built: pan by pointer position | - |
| Right | Thumbnail mode | Toggle mark; drag marks several |
| Wheel | Zoom, centred on the pointer | Scroll a row; with Ctrl, a page |

Left click acts on release and only if the pointer moved under 4 px, so a drag never changes image.

## 5. Animation
- GIF, WebP, APNG and JXL share the same controls and use the file's own delays and loop count.
- Stepping a frame pauses playback. Changing image and returning restarts at frame 1.
- While paused, the bar shows the pause state, so a still frame isn't mistaken for a still image.
- Slideshow waits for its delay only, from the moment an image is shown, and starts over after the last one; it does not wait for an animation to finish. Bad files are skipped after that delay.

## 6. Marks and pipes
- Marks belong to the list, not to disk, and survive mode changes and reloads.
- `-i` or the file name `-` reads **paths** from stdin, not image data. `-o` prints marked paths in list order at exit, exactly as they were given.
- `-0` uses NUL for all three: `-i` input, `-o` output, and the list sent to key-handler.
- Only paths go to stdout. All messages go to stderr.
- **Windows:** paths in pipes are UTF-8, and lines read may end in CR LF. Names that are not valid Unicode can be opened, but not passed through a pipe.
- Exit codes: 0 normal, 1 nothing could be opened, 2 bad usage.

Typical filter: `find . -name '*.jxl' -print0 | goz -0iot | xargs -0 ...`

## 7. Command line
| Status | Flags |
|---|---|
| Kept | `-A -a -b -c -f -G -g -H -h -i -N -n -o -p -q -r -S -s -t -v -Z -z -0`, their long forms, `--bar`, `--no-bar`, `--anti-alias`, `--alpha-layer`, `--assume-files`, `--cache-allow`, `--cache-deny`, `--update-cache` |
| X11 only | `-e/--embed`: uses XWayland if there is one, otherwise exit 2 with a message |
| Partial on Wayland | `-g`: size is used; position is ignored with a warning |
| Added | `--config FILE`, `--no-animate`, `--siblings[=no]`, `--recursive=no`, `--set-default`, `--unset-default`. No nsxiv flag is dropped |

`-p` also stops goz from reading and writing caches. Scripts still run and may write their own files. `--cache-allow` and `--cache-deny` with a folder that does not exist: exit 1, as in nsxiv. `-c` also works with `-p`.

`--set-default` writes `$XDG_DATA_HOME/applications/goz.desktop` and puts goz first in `$XDG_CONFIG_HOME/mimeapps.list` for the types it can open; apps named there stay after it. `--unset-default` takes goz out again, which brings those back, and deletes `goz.desktop` if goz wrote it. The list is then as it was, unless goz was in it before. Both work without a display and must be the only argument, otherwise exit 2; exit 1, with nothing changed, if a file cannot be changed or the path of the program has `=` or `%`, which a desktop entry cannot start.

**Which files are listed:** several files or stdin: exactly those. A directory: its images. One single file: the rest of its folder too, starting at that file. This last rule is off with `-i`, `-o`, `-n`, or `--siblings=no`; `--siblings` turns it on again. Paths from stdin appear as they arrive, before files named on the command line.

**Windows:** files with the hidden attribute are hidden too, `*` is not expanded, and `;` separates the folders of `--cache-allow` and `--cache-deny`.

**Recursive mode:** `Ctrl-r`, `-r`, or `recursive = true` in the settings, which `--recursive=no` overrides. goz does not write its settings, so `Ctrl-r` lasts until it quits.
- **On:** all subfolders of the folders given or, after one file or after switching off, of the current image's folder. A folder's own images come first, then its subfolders in natural order, each the same way. Files appear while the scan goes on.
- **Off:** only the folder of the current image, so you can step into a subfolder and stay there. This also ends a scan.
- **Kept both ways:** the image with its zoom, the selection, and marks. Files taken off with `D` stay off. `Ctrl-6` starts anew.
- **Marked files never leave the list.** Those from elsewhere move to its end, with a notice, so `-o` prints no file that is not listed, and loses none. `Ctrl-u` before `Ctrl-r` lets them go.
- With several named files or stdin, `Ctrl-r` only gives a notice, and `-r` applies to folders named among them.
- Links to folders are not followed, as they can form loops. Folders that cannot be read are skipped, and hidden ones too without `-H`. There is no limit: 200,000 files take about 30 MB, depending on the length of their paths.

## 8. Script compatibility
Look-up order: `$XDG_CONFIG_HOME/goz/exec/`, then `$XDG_CONFIG_HOME/nsxiv/exec/`. Existing scripts are found without copying.

| Script | Arguments | When |
|---|---|---|
| `key-handler` | `$1` key; paths on stdin | After `Ctrl-x` |
| `image-info` | path, width, height, resolved path | Image loaded |
| `thumb-info` | path, empty, empty, resolved path | Selection changes |
| `win-title` | resolved path, number, total, width, height, zoom (last three empty in thumbnail mode) | Any of these change |

- **Stdin to key-handler:** all marked files if in thumbnail mode with marks; otherwise the current file. Paths are as given, not resolved.
- **Environment:** `NSXIV_USING_NULL` is `1` with `-0`, otherwise `0`. `GOZ_USING_NULL` has the same value.
- **Key names:** `[C-][M-][S-]KEY` with X keysym names on X11 **and** Wayland: `comma`, `period`, `slash`, `Delete`. `S-k` becomes `K`; `S-Delete` stays. Shifted symbols send only the resulting name: `exclam`, not `S-1` or `S-exclam`. Plain `Escape` cancels and is never sent. Dead keys have no name here and are ignored.
- **While it runs:** browsing continues and the bar shows "running key-handler". A second call is refused with a message. Quitting goz leaves the script running; goz only stays, without a window, until the script has taken all paths.
- **Afterwards:** changed files from that call are reloaded with their thumbnails, keeping zoom and position if the size is unchanged. Deleted files leave the list.
- **Info scripts** never block. A newer image cancels an older script; only its last result is shown.
- No `key-handler`, or a script that is not executable: a notice. Failing script: a notice with its exit code; stderr passed through. If an info script printed something, that is shown instead, whatever its exit code, as in nsxiv.
- `win-title` sets the whole title. The bar shows the output of the other two when they end, with line breaks as spaces. After 2 s they are stopped.
- Scripts are looked up at each use. `image-info` and `thumb-info` do not run while the bar is hidden.

**Scripts that need edits**
| Script uses | Change |
|---|---|
| `xclip`, `xsel` on Wayland | Use `wl-copy` |
| `xdotool`, `wmctrl`, `xprop` on Wayland | No general replacement; use the compositor's own tool |
| Calls to `nsxiv` | Replace with `goz` |
| Window rules matching `Nsxiv` | Match `goz` (X11 class, Wayland app id). `-N` sets the instance name or app id |
| `~/.cache/nsxiv` paths | Use `~/.cache/goz` |
| `Nsxiv.*` X resources | Move to the config file below |

The stock example key-handler needs only the clipboard edit, and only on Wayland.

## 9. Configuration
`$XDG_CONFIG_HOME/goz/config.toml`, on **Windows** `%APPDATA%\goz\config.toml`. Optional: every setting has a default. Command-line flags win.

| Section | Settings |
|---|---|
| `[window]` | background, foreground, fullscreen, size |
| `[bar]` | visible, font, font-size, background, foreground |
| `[mark]` | foreground |
| `[view]` | fit (down, whole, fill, width, height), anti-alias, checkerboard, animate, siblings, recursive, slideshow-delay (seconds) |
| `[thumbnails]` | size, cache-allow, cache-deny |
| `[keys.image]`, `[keys.thumbnail]`, `[mouse]` | binding = action name, or "none" to unbind |

- Colours are `"#rrggbb"`, sizes `"800x600"`; thumbnails take the next larger of their cell sizes. `font` is a family name, on **Windows** a file in its fonts folder; characters it lacks come from other fonts. `[window] foreground` is the frame around the selection. The panels use the colours and font of the bar.
- **Keys** are the character itself (`"+"`, `K`) or an X keysym name (`Return`, `F5`, `KP_Add`), after `C-`, `M-` (Alt) and `S-` in this order, as in `"C-["`. A name that is not only letters, digits, `-` and `_` needs quotes. Digits are always the count, and `Escape` first closes panels.
- **Mouse:** `left`, `middle`, `right`, `back`, `forward`, `wheel-up`, `wheel-down`, with the same prefixes. Only what differs from section 4 needs a line. A button set here acts when pressed, and `left` then no longer drags.
- **Actions in both modes:** `first`, `last`, `switch-mode`, `left`, `down`, `up`, `right`, `screen-down`, `screen-up`, `zoom-in`, `zoom-out`, `mark`, `mark-range`, `invert-marks`, `clear-marks`, `next-marked`, `previous-marked`, `reload`, `remove`, `recursive`, `gamma-down`, `gamma-up`, `gamma-reset`, `brightness-down`, `brightness-up`, `contrast-down`, `contrast-up`, `fullscreen`, `bar`, `key-handler`, `help`, `quit`, `pick-and-quit`.
- **Only for images:** `next`, `previous`, `next-10`, `previous-10`, `last-viewed`, `screen-left`, `screen-right`, `edge-left`, `edge-down`, `edge-up`, `edge-right`, `center`, `zoom-100`, `fit-down`, `fit-whole`, `fit-fill`, `fit-width`, `fit-height`, `turn-left`, `turn-right`, `turn-around`, `mirror`, `flip`, `play`, `next-frame`, `previous-frame`, `slideshow`, `anti-alias`, `checkerboard`, `info`. **Only for thumbnails:** `reload-all`.
- Of TOML, tables, strings in `"` without backslashes, numbers and `true` or `false` are read. Anything else counts as a bad value.
- X resources and nsxiv's compile-time `config.h` are not read; this file replaces both. A bad value gives the line number on stderr and in the bar, and that setting falls back to its default. goz still starts.

## 10. States
| State | What the user sees |
|---|---|
| Loading under 150 ms | Previous image stays, no flicker |
| Loading longer | The thumbnail scaled up if it is in memory, plus "loading" in the bar. At once when opened from thumbnail mode |
| Thumbnail not ready | Grey tile |
| User moves on | Old load is dropped; keys always respond |
| Corrupt or unsupported file | Centred file name and short reason; navigation still works; the file stays in the list |
| Truncated still image | The decoded part where the format allows it, otherwise the corrupt-file state. The bar says "incomplete" when damage is detected; a JPEG damaged mid-file may go unmarked |
| Broken animation frame | Never shown in part. Loop the good frames before it, with a notice; if there are none, the corrupt-file state |
| Over the memory limit | "Too large", with dimensions |
| File changes on disk | The current file reloads by itself within about a second, keeping zoom and position if the size is unchanged. A change that cannot be shown, such as a half-written file, leaves the old image with a notice. If deleted: "file is gone", and the image stays; `r` removes it from the list |
| Empty folder or no input | Message on stderr, no window, exit 1 |
| The file named cannot be opened | The corrupt-file state above if its folder has other images; otherwise a message on stderr, exit 1 |
| List emptied by `D` | Exit normally |
| Bad thumbnail | Broken-image tile that can still be selected and marked |


## 11. Accessibility
- Everything works from the keyboard; every key can be rebound. No flashing effects.
- Selection and marks differ by shape (thick border, `*`), not only by colour.
- Default bar and text contrast is at least 4.5:1. Bar font and size are configurable and follow display scaling.
- With `animate = false`, animations open paused.

## 12. Differences from nsxiv
| Difference | Reason |
|---|---|
| Animations play without `-a` | Expected by users; `--no-animate`, `-A 0` or config turns it off |
| One file also loads its folder | Matches nomacs; can be turned off |
| Plain left-drag pans | Common habit; click still navigates |
| Wheel zoom follows the pointer | Easier to inspect detail |
| Corrupt files stay in the list | nsxiv removes them, and exits with an error if none are left; staying shows what failed |
| Browsing continues during key-handler | nsxiv freezes and discards input until the script ends |
| With `-r`, a folder's own images come before its subfolders | Same order as in recursive mode, so files can appear during the scan |
| Info scripts can be cancelled | Slow scripts can't delay browsing |
| TOML replaces X resources | Must work on Wayland |
