# göz

A small, keyboard-driven image viewer in Rust, for Wayland and X11. The command is `goz`; *göz* is Turkish for "eye".

<img src="docs/screenshots/image.png" width="49%" alt="An image open in göz"> <img src="docs/screenshots/transparency.png" width="49%" alt="A transparent image over a checkerboard">

**Status:** early. It browses still images with zoom and pan, and loads the next and previous ones in advance. Animation, JPEG XL, thumbnails, marks and scripts are planned.

**Formats:** PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, QOI, TGA, PNM, Radiance HDR and farbfeld. Animated files show their first frame.

## Build and run

Needs Rust 1.88 or newer and OpenGL drivers.

```bash
cargo build --release
```
```bash
./target/release/goz FILE|DIRECTORY...
```

Opening one file also lists the other images in its folder; `--siblings=no` turns that off.

## Keys

These follow nsxiv. Type a number first to give a count, such as `200=` for 200%.

| Key | Action |
|---|---|
| `n` `Space`, click on the right | Next image |
| `p` `Backspace`, click on the left | Previous image |
| `]` / `[` | 10 images forward / back |
| `g` / `G` | First / last image, or image number *count* |
| `Ctrl-6` | Previously viewed image |
| `r` / `D` | Reload / remove from the list (never deletes the file) |
| `+` `-`, wheel | Zoom |
| `=` | 100% |
| `w` `W` `F` `e` `E` | Fit down, fit, fill, fit width, fit height |
| `h` `j` `k` `l`, arrows, left drag | Pan |
| `H` `J` `K` `L`, `z` | Go to an edge, or the centre |
| `f` / `q` | Fullscreen / quit |

## Design

[Architecture](docs/architecture.md) · [Keys, scripts and behaviour](docs/ux.md)
