# Contributing

Bug reports, ideas and pull requests are welcome. For anything bigger than a fix, open an issue first so we can agree on the approach.

## Building

Install the [build packages](README.md#build-it-yourself) for your distribution and [Rust](https://rustup.rs), then:

```bash
cargo run --release
```

Only one copy of the app runs at a time. Quit an installed one first (`materialboard quit`), or your new build only opens the old window. A development build uses the same settings and sounds; set `XDG_CONFIG_HOME` and `XDG_DATA_HOME` to other folders to keep yours out of it.

## Before you open a pull request

```bash
cargo fmt
cargo clippy --release --all-targets
cargo test --release
```

The same checks run on Ubuntu, Fedora and Arch for every pull request. The tests need `ffmpeg`.

## The Windows version

On Windows, `cargo build --release` is enough. To build it on Linux, install clang, lld, llvm, [NSIS](https://nsis.sourceforge.io) and [cargo-xwin](https://github.com/rust-cross/cargo-xwin), then:

```bash
rustup target add x86_64-pc-windows-msvc
cargo xwin clippy --release --all-targets --target x86_64-pc-windows-msvc
packaging/windows.sh
```

The installer, the program alone and a zip end up in `dist/`. The installer is described in `packaging/windows.nsi`; `-setup.exe /S` installs without asking anything, and `/D=C:\Some folder` at the very end picks the folder. cargo-xwin fetches Microsoft's headers and libraries, and using it means accepting Microsoft's licence for them.

Wine runs the program, but it cannot confirm everything: there, a program sees only its own audio sessions, so the app never notices that another one is recording (turn on "Keep the mic always on"), and devices that come or go while it runs are not seen.

## Finding your way

[docs/overview.md](docs/overview.md) explains how the parts fit together. Three rules matter most:

- **Never wait on the audio thread.** The mixer in `src/engine.rs` and the callbacks in `src/linux/audio.rs` and `src/windows/audio.rs` must not allocate, lock, or touch files. Settings reach them through atomics, commands through a lock-free queue, and finished clips are freed elsewhere.
- **Keep the systems apart.** Whatever only Linux or only Windows has lives in `src/linux/` or `src/windows/`. Both offer the same functions, and the rest of the code calls them as `os::…`.
- **Keep the interface in Slint and the state in Rust.** Colours come from `ui/theme.slint`, never as fixed values, so light, dark and every accent colour keep working.

## Making a release

Raise the version in `Cargo.toml`, add it to `CHANGELOG.md` and the metainfo file, commit, then run `packaging/release.sh` on Arch. It tests the app and puts the packages for every distribution into `dist/`. Run `packaging/windows.sh` after it to add the Windows one.

## Licence

By contributing you agree that your work is released under the GPL, version 3 or later, like the rest of MaterialBoard.
