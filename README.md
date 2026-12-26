# göz

A small, keyboard-driven image viewer in Rust, for Wayland, X11 and Windows. The command is `goz`; *göz* is Turkish for "eye".

<a href="https://0rwx.com"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/ai-x-dark.svg"><img src="docs/ai-x-light.svg" height="48" alt="0rwx AI X: made by AI"></picture></a>

<img src="docs/screenshots/image.png" width="49%" alt="An image open in göz"> <img src="docs/screenshots/transparency.png" width="49%" alt="A transparent image over a checkerboard">

<img src="docs/screenshots/thumbnails.png" width="60%" alt="Thumbnails, one selected and one marked with a star">

<img src="docs/screenshots/info.png" width="60%" alt="Details of a file and a photo, drawn over the image">

**Status:** early. It browses images with zoom and pan, plays animations and slideshows, marks files, works in pipes, shows thumbnails and photo details, and runs your scripts.

**Formats:** JPEG XL, PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, QOI, TGA, PNM, Radiance HDR and farbfeld. Animated JPEG XL, GIF, WebP and PNG files play. HDR is shown as standard range.

## Build and run

Needs Rust 1.88 or newer and OpenGL drivers. For a program that also runs on older systems, see [Versions](#versions).

```bash
cargo build --release
```
```bash
./target/release/goz FILE|DIRECTORY...
```

Opening one file also lists the other images in its folder; `--siblings=no` turns that off. `Ctrl-r` or `-r` adds all subfolders. `goz -h` lists all flags, which follow nsxiv.

To make goz the default app for the images it can open, or to undo that and return to the app before it:

```bash
goz --set-default
goz --unset-default
```

If you move the program, run `--set-default` again. Some versions of `xdg-open` cannot start programs whose path has spaces or other special characters.

To pick files, mark them with `m` and quit. `-i` reads paths from stdin, `-o` prints the marked ones, and `-0` separates them with NUL, which is safe for any file name:

```bash
find . -name '*.jpg' -print0 | goz -0io | xargs -0 -r cp -t picked/
```

Thumbnails are kept in `~/.cache/goz` (or `$XDG_CACHE_HOME/goz`), readable only by you. `-p` keeps none, `--cache-deny` and `--cache-allow` choose by folder, `--update-cache` makes them in advance, and `-c` deletes those of missing files.

## Windows

For Windows 10 and 11 on x86_64: unpack `goz.exe` from the release; it needs nothing else but an OpenGL 3.3 driver. It is not signed, so Windows may warn at the first start. Everything here applies but the scripts, `key-handler`, `--set-default` and `-e`. To open images with goz, choose it in *Open with*.

- Settings are in `%APPDATA%\goz\config.toml`, thumbnails in `%LOCALAPPDATA%\goz`. In the settings, write paths with `/`, as in `"C:/Users"`. Rules for `--cache-allow` and `--cache-deny` are separated by `;`.
- `font` is a file in the fonts folder of Windows, such as `"arial.ttf"`, or just `"arial"`.
- `cmd` and PowerShell pass on `*.jpg` as it is. Name a folder instead, or in PowerShell use `goz (Get-ChildItem *.jpg).FullName`.
- `-i` and `-o` use UTF-8. For `cmd`, run `chcp 65001` first. For PowerShell, set `$OutputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new()`.
- A terminal does not wait for goz unless its output goes to a pipe, so messages can follow the next prompt; `start /wait goz ...` waits in `cmd`. Ctrl-C in that terminal, or closing it, ends goz.

## Keys

These follow nsxiv. Type a number first to give a count, such as `200=` for 200%.

| Key | Action |
|---|---|
| `Return`, right click | Thumbnails; there, `Return` or a double click opens a file |
| `n` `Space`, click on the right | Next image |
| `p` `Backspace`, click on the left | Previous image |
| `]` / `[` | 10 images forward / back |
| `g` / `G` | First / last image, or image number *count* |
| `Ctrl-6` | Previously viewed image |
| `m` / `M` | Mark or unmark / repeat that for all files since the last one |
| `Ctrl-m` / `Ctrl-u` | Invert / clear marks |
| `N` / `P` | Next / previous marked image |
| `s` | Slideshow on or off, or with *count* seconds |
| `r` / `D` | Reload / remove from the list (never deletes the file) |
| `Ctrl-r` | Subfolders on or off; off returns to the folder of the current image |
| `+` `-`, wheel | Zoom |
| `=` | 100% |
| `w` `W` `F` `e` `E` | Fit down, fit, fill, fit width, fit height |
| `h` `j` `k` `l`, arrows, left drag | Pan |
| `H` `J` `K` `L`, `z` | Go to an edge, or the centre |
| `<` `>` `?`, <code>&#124;</code> `_` | Turn left, right, around; flip sideways, upside down (view only) |
| `{` `}`, `Ctrl-[` `Ctrl-]`, `(` `)` | Gamma (`Ctrl-g` resets), brightness, contrast |
| `a` / `A` | Smooth scaling / checkerboard on or off |
| `Ctrl-a` `Ctrl-Space` | Play / stop an animation |
| `Ctrl-n` / `Ctrl-p` | Next / previous frame, and pause |
| `i` | File details, zoom, frames per second and photo (Exif) data; the GPS position is not shown |
| `F1` | All keys, as they are set now. In a small window the same key turns the page; `Esc` closes it |
| `Ctrl-x`, then any key | Pass that key to your `key-handler` script |
| `b` / `f` | Status bar / fullscreen |
| `q` / `Q` | Quit / quit, and with `-o` print the current file if none is marked |

Among thumbnails, `h` `j` `k` `l` or the arrows select, `Ctrl` with them scrolls a screen up or down, `+` and `-` change the size, `R` reloads all, and the right button marks.

## Settings

All are optional. `~/.config/goz/config.toml`, or the file given with `--config`:

```toml
[window]
background = "#1a1a1a"
size = "1200x800"

[bar]
font = "DejaVu Sans"
font-size = 16

[view]
fit = "whole"

[keys.image]
"C-s" = "slideshow"
x = "next"
s = "none"

[mouse]
wheel-up = "previous"
wheel-down = "next"
```

[All settings and actions](docs/ux.md#9-configuration). A line göz does not understand is reported with its number and skipped. Command-line flags win.

## Scripts

Scripts for nsxiv work unchanged: `key-handler`, `image-info`, `thumb-info` and `win-title`, in `~/.config/goz/exec/` or else `~/.config/nsxiv/exec/`. You can go on browsing while `key-handler` runs. Files it changes are shown anew, and so is the current file whenever another program changes it. [Details](docs/ux.md#8-script-compatibility)

## Dependencies

göz uses ten libraries directly. The number is how many more each one brings in; many are shared.

```mermaid
graph LR
  goz([goz])
  goz --> winit["winit +58<br/>window and input"]
  goz --> gw["glutin-winit<br/>joins the two"]
  goz --> glutin["glutin +12<br/>OpenGL setup"]
  goz --> glow["glow +0<br/>OpenGL drawing"]
  goz --> image["image +32<br/>most formats"]
  goz --> jxl["jxl +14<br/>JPEG XL"]
  goz --> moxcms["moxcms +2<br/>colour profiles"]
  goz --> ab["ab_glyph +3<br/>text"]
  goz --> exif["kamadak-exif +1<br/>photo details"]
  goz --> xkeysym["xkeysym +0<br/>key names"]
  gw --> winit
  gw --> glutin
  winit --> xkeysym
  image --> moxcms
```

That is 114 crates in total on Linux, including build tools. See the full tree with `cargo tree -e normal,build`.

## Versions

Each milestone is `0.N.0`; the finished first version will be `1.0.0`. When CI passes on `main`, it tags a new version from `Cargo.toml`. Major versions also get a release for Linux and Windows, x86_64. Build any other tag with `gh workflow run release.yml --ref v0.9.0 -f tag=v0.9.0`; those from v0.6.1 to v0.8.1 are for Linux only.

The download for Linux needs glibc 2.17 (2012) or newer, and the system's X11 or Wayland and OpenGL libraries, from about 2017 or newer. It is not fully static, because a static program cannot load those libraries, and the OpenGL driver must match your system. To build it, with [zig](https://ziglang.org) and [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) installed:

```bash
cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.17
```

The one for Windows is built on Linux with mingw-w64: `cargo build --release --target x86_64-pc-windows-gnu`.

## Design

[Architecture](docs/architecture.md) · [Keys, scripts and behaviour](docs/ux.md)

## Licence

Copyright (C) 2026 malikBuild. göz is free software under the [GNU General Public License, version 3](LICENSE) (GPL-3.0).

The bundled font, a subset of Noto Sans, and the sample files keep their own licences: [assets/OFL.txt](assets/OFL.txt) and [testdata/LICENSE](testdata/LICENSE).
