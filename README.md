# göz

A small, keyboard-driven image viewer in Rust, for Wayland and X11. The command is `goz`; *göz* is Turkish for "eye".

<img src="docs/screenshots/image.png" width="49%" alt="An image open in göz"> <img src="docs/screenshots/transparency.png" width="49%" alt="A transparent image over a checkerboard">

**Status:** early. It opens one still image (PNG, JPEG, WebP, GIF, BMP) with zoom and pan. File lists, animation, JPEG XL, thumbnails and scripts are planned.

## Build and run

Needs Rust 1.88 or newer and OpenGL drivers.

```bash
cargo build --release
```
```bash
./target/release/goz FILE
```

## Keys

These follow nsxiv. Type a number first to give a count, such as `200=` for 200%.

| Key | Action |
|---|---|
| `+` `-`, wheel | Zoom |
| `=` | 100% |
| `w` `W` `F` `e` `E` | Fit down, fit, fill, fit width, fit height |
| `h` `j` `k` `l`, arrows, left drag | Pan |
| `H` `J` `K` `L`, `z` | Go to an edge, or the centre |
| `f` / `q` | Fullscreen / quit |

## Design

[Architecture](docs/architecture.md) · [Keys, scripts and behaviour](docs/ux.md)
