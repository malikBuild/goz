# göz

A small, keyboard-driven image viewer in Rust, for Wayland and X11. The command is `goz`; *göz* is Turkish for "eye".

<img src="docs/screenshots/image.png" width="49%" alt="An image open in göz"> <img src="docs/screenshots/transparency.png" width="49%" alt="A transparent image over a checkerboard">

<img src="docs/screenshots/thumbnails.png" width="60%" alt="Thumbnails, one selected and one marked with a star">

**Status:** early. It browses images with zoom and pan, plays animations and slideshows, marks files, works in pipes and shows thumbnails. Scripts are planned.

**Formats:** JPEG XL, PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, QOI, TGA, PNM, Radiance HDR and farbfeld. Animated JPEG XL, GIF, WebP and PNG files play. HDR is shown as standard range.

## Build and run

Needs Rust 1.88 or newer and OpenGL drivers.

```bash
cargo build --release
```
```bash
./target/release/goz FILE|DIRECTORY...
```

Opening one file also lists the other images in its folder; `--siblings=no` turns that off. `goz -h` lists all flags, which follow nsxiv.

To pick files, mark them with `m` and quit. `-i` reads paths from stdin, `-o` prints the marked ones, and `-0` separates them with NUL, which is safe for any file name:

```bash
find . -name '*.jpg' -print0 | goz -0io | xargs -0 -r cp -t picked/
```

Thumbnails are kept in `~/.cache/goz` (or `$XDG_CACHE_HOME/goz`), readable only by you. `-p` keeps none, `--cache-deny` and `--cache-allow` choose by folder, `--update-cache` makes them in advance, and `-c` deletes those of missing files.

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
| `b` / `f` | Status bar / fullscreen |
| `q` / `Q` | Quit / quit, and with `-o` print the current file if none is marked |

Among thumbnails, `h` `j` `k` `l` or the arrows select, `Ctrl` with them scrolls a screen up or down, `+` and `-` change the size, `R` reloads all, and the right button marks.

## Dependencies

göz uses eight libraries directly. The number is how many more each one brings in; many are shared.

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
  gw --> winit
  gw --> glutin
  image --> moxcms
```

That is 112 crates in total on Linux, including build tools (0.5.0). See the full tree with `cargo tree -e normal,build`.

## Versions

Each milestone is `0.N.0`; the finished first version will be `1.0.0`. When CI passes on `main`, it tags a new version from `Cargo.toml`. Major versions also get a Linux x86_64 release (glibc 2.35 or newer). Build any other tag with `gh workflow run release.yml -f tag=v0.3.0`.

## Design

The bundled font is a subset of Noto Sans, under the [SIL Open Font License](assets/OFL.txt).

[Architecture](docs/architecture.md) · [Keys, scripts and behaviour](docs/ux.md)
