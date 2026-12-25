<div align="center">

<img src="assets/io.github.radioactiverm.MaterialBoard.svg" width="112" alt="">

# MaterialBoard, built in Rust

A fast soundboard and voice changer for Linux and, as a test version, Windows.

[![Built in Rust](https://img.shields.io/badge/built_in-Rust-b7410e?logo=rust)](https://www.rust-lang.org)
[![Release](https://img.shields.io/github/v/release/Radioactiverm/MaterialBoard?color=6750a4)](https://github.com/Radioactiverm/MaterialBoard/releases/latest)
[![Licence: GPL-3.0-or-later](https://img.shields.io/badge/licence-GPL--3.0--or--later-6750a4)](LICENSE)

<img src="docs/screenshots/board.png" alt="The board with sounds, and the microphone controls on the right">

</div>

On Linux, MaterialBoard adds a microphone called **MaterialBoard Mic** to your computer. On Windows it uses the free VB-CABLE driver for that. The microphone carries your voice and your sounds, so it works in Discord, games, OBS, browsers and anything else that can pick a microphone.

## Built in Rust

The whole app is [Rust](https://www.rust-lang.org), from the window to the audio engine. There is no browser inside and no Electron: one program of 25 to 35 MB that starts right away and keeps your voice flowing while everything else is busy. The audio thread never waits for memory, locks or files.

## What it does

- **Soundboard.** Play sounds with a click, a global hotkey or a command. Others and your own headphones have separate volumes.
- **Better mic.** Boost a quiet microphone by up to 30 dB, or let the app listen to you for five seconds and choose. A 5-band equaliser shapes it and a limiter keeps it from clipping.
- **Voice effects.** Deep, Chipmunk, Monster, Robot, Radio, Echo and Cave.
- **Audio and video.** Add either; only the sound of a video is kept, with all its audio tracks. Trim it, set the volume of each track, or listen to one alone. Edits never touch the original, so they can always be undone.
- **Sounds from the internet.** Search [Freesound](https://freesound.org) (needs a free key, which the app helps you get), or paste a [MyInstants](https://www.myinstants.com) link.
- **Ducking.** Lower your voice while a sound plays, as much as you like.
- **Material 3.** Follows your desktop's light or dark mode and accent colour, or use your own.

<table>
<tr>
<td><img src="docs/screenshots/editor.png" alt="Trimming a sound"></td>
<td><img src="docs/screenshots/settings.png" alt="Settings in light mode"></td>
</tr>
</table>

## Install

### Linux

You need a desktop with **PipeWire** (the default on current versions of most distributions), plus `ffmpeg` and `pactl`. If either is missing, the app shows the command that installs it.

Download the file for your distribution from the [latest release](https://github.com/Radioactiverm/MaterialBoard/releases/latest), then run the command in the folder you saved it to. All of them are for 64-bit Intel and AMD processors.

| Distribution | File | Install |
| --- | --- | --- |
| Debian 12, Ubuntu 24.04, Mint 22 or newer, Pop!_OS | `.deb` | `sudo apt install ./materialboard_*.deb` |
| Fedora 40 or newer | `.rpm` | `sudo dnf install ./materialboard-*.rpm` |
| openSUSE Tumbleweed, Leap 16 | `.rpm` | `sudo zypper install --allow-unsigned-rpm ./materialboard-*.rpm` |
| Arch, CachyOS, Manjaro, EndeavourOS | `.pkg.tar.zst` | `sudo pacman -U materialboard-*.pkg.tar.zst` |
| Any other with glibc 2.34 or newer | `.tar.gz` | unpack it and run `./install.sh` |

The packages are not signed. If `dnf` refuses for that reason, add `--no-gpgchecks`; `SHA256SUMS` in the release lets you check the download.

On Arch you can also build the newest code with `makepkg -si` in `packaging/arch`. Alpine and other musl systems, ARM computers and NixOS need to [build it](#build-it-yourself).

### Windows

> [!WARNING]
> The Windows version is new. It was built and tested on Linux with Wine, and nobody has confirmed it on a real Windows computer yet. Get it from the [test release](https://github.com/Radioactiverm/MaterialBoard/releases/tag/windows-test-1), and please [report](https://github.com/Radioactiverm/MaterialBoard/issues) what works and what doesn't.

It is made for 64-bit Windows 10 and 11. Download the file that ends in `-setup.exe` and open it: it installs MaterialBoard for you only, without an administrator, and adds it to the Start menu. To update, run a newer one. Uninstalling keeps your sounds and settings. If you'd rather not install anything, the other `.exe` is the program itself and runs from any folder.

Windows doesn't let an ordinary program create a microphone, so you need two more things. The app checks for both on the first start:

1. **[VB-CABLE](https://vb-audio.com/Cable/)**, a free virtual audio driver. Unpack it, run `VBCABLE_Setup_x64.exe` as administrator and restart the computer.
2. **FFmpeg**, which reads your sound files. Run `winget install Gyan.FFmpeg` in Terminal.

Then pick **CABLE Output** as the microphone in your apps. Neither the installer nor the program is signed, so Windows may warn you the first time you open them.

### Build it yourself

#### On Linux

Install [Rust](https://rustup.rs) 1.95 or newer and the build packages:

| Distribution | Command |
| --- | --- |
| Debian 13, Ubuntu 24.04 or newer | `sudo apt install build-essential pkg-config libclang-dev libpipewire-0.3-dev libfontconfig-dev ffmpeg pulseaudio-utils` |
| Fedora | `sudo dnf install gcc gcc-c++ clang-devel pipewire-devel fontconfig-devel ffmpeg-free pulseaudio-utils` |
| Arch | `sudo pacman -S --needed base-devel clang libpipewire fontconfig ffmpeg libpulse` |

Then:

```bash
git clone https://github.com/Radioactiverm/MaterialBoard.git
cd MaterialBoard
./install.sh
```

This installs into `~/.local` for your user only. `./install.sh --uninstall` removes it and leaves your sounds and settings.

#### On Windows

Install [Rust](https://rustup.rs) with the Visual Studio C++ build tools it offers, then run `cargo build --release` in the folder with the code. The program is `target\release\materialboard.exe`.

To build it on Linux instead, see [CONTRIBUTING.md](CONTRIBUTING.md#the-windows-version).

## Using it

The first start shows you around: it checks your system, finds your microphone and sets the boost. After that, pick **MaterialBoard Mic** (on Windows: **CABLE Output**) as the input device in your app.

Closing the window keeps the mic available. Quit from the icon in the tray, or change this in the settings.

| Keys | |
| --- | --- |
| `Ctrl+F` | Search your sounds |
| `Ctrl+O` | Add files |
| `Ctrl+,` | Settings |
| `Esc` | Close a dialog |

### From a terminal or a script

```bash
materialboard play "air horn"   # part of the name is enough
materialboard add sound.mp3 clip.mkv
materialboard list
materialboard stop
materialboard mute
```

### Global hotkeys

On Windows, press **Set hotkeys** and choose the keys in the app.

On Linux, MaterialBoard asks your desktop for hotkeys through the [GlobalShortcuts portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html), which KDE Plasma, GNOME 48 and newer, and Hyprland support. Elsewhere, bind `materialboard play NAME` to a key in your desktop's own settings.

## Questions

**Others can't hear me.** Check that the app you talk in uses MaterialBoard Mic (on Windows: CABLE Output), that the bar in MaterialBoard moves when you speak, and that the round mic button isn't muted. On Windows, also try **Keep the mic always on** in the settings.

**Others hear an echo of my sounds.** They reach your real microphone through your speakers. Use headphones, or lower "Sounds, in my headphones".

**The sounds are cut off or crackle in Discord.** Turn off its noise suppression and echo cancellation; they remove everything that isn't a voice.

**Where are my files?** Sounds are in `~/.local/share/materialboard/sounds`, settings in `~/.config/materialboard`. On Windows both are in `%APPDATA%\materialboard`.

**Does it send anything anywhere?** Only when you use **Find online**: your search goes to Freesound, and links you paste are fetched from MyInstants. There are no statistics and no accounts.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), and [docs/overview.md](docs/overview.md) for how it works inside.

## Licence

[GPL-3.0-or-later](LICENSE). The interface is made with [Slint](https://slint.dev), under its GPLv3 option. The icons are Google's [Material Icons](https://github.com/google/material-design-icons) (Apache-2.0).

Sounds you find online have their own licences. MaterialBoard shows them; please respect them.
