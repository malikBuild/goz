# göz

A small, keyboard-driven image viewer in Rust, for Wayland and X11. The command is `goz`; *göz* is Turkish for "eye".

<img src="docs/screenshots/image.png" width="49%" alt="An image open in göz"> <img src="docs/screenshots/transparency.png" width="49%" alt="A transparent image over a checkerboard">

**Status:** early. It browses images with zoom and pan, plays animations, and loads the next and previous files in advance. Thumbnails, marks and scripts are planned.

**Formats:** JPEG XL, PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, QOI, TGA, PNM, Radiance HDR and farbfeld. Animated JPEG XL, GIF, WebP and PNG files play. HDR is shown as standard range.

## Build and run

Needs Rust 1.88 or newer and OpenGL drivers.

```bash
cargo build --release
```
```bash
./target/release/goz FILE|DIRECTORY...
```

Opening one file also lists the other images in its folder; `--siblings=no` turns that off. `--no-animate` opens animations paused.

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
| `Ctrl-a` `Ctrl-Space` | Play / stop an animation |
| `Ctrl-n` / `Ctrl-p` | Next / previous frame, and pause |
| `f` / `q` | Fullscreen / quit |

## Versions

Each milestone is `0.N.0`; the finished first version will be `1.0.0`. When CI passes on `main`, it tags a new version from `Cargo.toml`. Major versions also get a Linux x86_64 release (glibc 2.35 or newer). Build any other tag with `gh workflow run release.yml -f tag=v0.3.0`.

## Design

[Architecture](docs/architecture.md) · [Keys, scripts and behaviour](docs/ux.md)
