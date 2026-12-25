# FerroFiles

Dual-pane file manager for Linux, written in Rust with GTK4 (gtk-rs).

> Status: early development. The window opens; panes and file operations are not implemented yet.

## Requirements

- Rust stable (installed with `rustup`), with `rustfmt` and `clippy`
- GTK **4.20 or newer** with development headers, plus `pkg-config`
  - Arch / CachyOS: `sudo pacman -S gtk4 pkgconf base-devel`
  - Fedora: `sudo dnf install gtk4-devel pkgconf-pkg-config gcc`
  - Debian / Ubuntu: `sudo apt install libgtk-4-dev pkg-config build-essential`
    (check that your release ships GTK ≥ 4.20)

Check your GTK version: `pkg-config --modversion gtk4`

## Build and run

```sh
cargo run              # debug build
cargo build --release  # optimized binary in target/release/ferrofiles
```

## Checks

```sh
cargo fmt --all -- --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
```
