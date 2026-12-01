<img src="docs/images/banner-en.webp" width="100%"
     alt="Glance: a system monitor at the edge of your screen. Push the
     pointer there. Move away and it's gone. Beside the name, the panel's CPU
     lane in frosted glass, over the desktop.">


[![License: MIT](https://img.shields.io/badge/license-MIT-green)](#licence)
[![Release](https://img.shields.io/github/v/release/lulu-loopp/glance?label=release&color=blue)](https://github.com/lulu-loopp/glance/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/lulu-loopp/glance/total?label=downloads&color=pink)](https://github.com/lulu-loopp/glance/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-8a2be2)](#install)

Glance is a free, open-source desktop tool for Windows that stays out of the
way. Push the pointer against the edge of the screen and a panel slides out
with what your PC is doing, the files and notes you reach for, and the song
that is playing. Move away and it slides back. Each component goes on
whichever edge you give it, or onto the desktop as a widget.

[Try it in the browser](https://glancepc.com/en/#desk) · [Website](https://glancepc.com/en/) · [Guide](docs/guide.md) · [中文说明](README.zh-CN.md) · [Download](https://github.com/lulu-loopp/glance/releases/latest)

![Glance's three components on one desktop in the frosted-glass look: the workbench at the left edge, the monitor at the right, and music as a strip of lyrics](docs/images/desktop-en.webp)

## Features

- **Monitor**: usage, temperatures, power and fans of the CPU, graphics, memory, network, drives, motherboard and battery, the temperatures read from the hardware's own sensors. While a fullscreen game runs, its frame rate, 1% low and frame times.
- **Workbench**: the station, recently copied, recent files, notes, to-dos and quick launch. Notes are Markdown files.
- **Search and quick look**: Win+Alt+Space finds apps, settings and files on every NTFS drive, and Ctrl+Q previews a file without opening a program.
- **Music**: the cover, playback controls and lyrics lit word by word, full screen if you like.
- **AI usage**: the limits, reset times and tokens of AI coding tools such as Claude Code and Codex, and your balance on API platforms.
- **Disk Organizer**: a map of blocks shows the space each folder takes, lists the largest and oldest files, and moves what you gather to the Recycle Bin.
- **Nearby sharing**: compatible with LocalSend, to send files and text to and from phones and other computers, also to devices added by IP address.
- **Multiple PCs**: pair with another PC running Glance to switch the panel and widgets to its readings, playback and volume, search its files with yours and fetch them, and look at its drives in Disk Organizer.
- **Devices and sound**: the battery of wireless headphones, mice, keyboards and controllers, the output device switched, and each app's volume set.
- **Phone remote**: turn off the screens and lights, set the volume and brightness from the Android app or an iPhone's browser.
- **Widgets and overlay**: drag any panel onto the desktop as a widget, and see the frame rate over a game in the overlay.
- **AI tools**: Claude Code and other AI tools can read Glance's readings and file index over MCP. Read only, off until turned on.

The [guide](docs/guide.md) tells each in detail, and how to use it.

![The AI usage widget: today's tokens, Claude's and ChatGPT's limits, tokens by model, DeepSeek's balance and the latest sessions (made-up data)](docs/images/ai-en.webp)

![The Disk Organizer: drive C: as a map of blocks coloured by kind of file, the largest files beside it (made-up data)](docs/images/disk-en.webp)

## Three looks

Chart paper, frosted glass and Windows 11, light or dark, or following the
brightness of your wallpaper. Chinese or English.

![The three looks, dark: chart paper, frosted glass, Windows 11](docs/images/looks-en.webp)

## Install

1. Download `Glance_<version>_x64-setup.exe` from the
   [latest release](https://github.com/lulu-loopp/glance/releases/latest) and run it
   (the same installer is mirrored on [Gitee](https://gitee.com/lulu-loopp/glance/releases)
   for mainland China).
2. The installer carries no Microsoft signature for now, so Windows shows its
   publisher as unknown, and SmartScreen may say "Windows protected your PC":
   choose **More info**, then **Run anyway**. `SHA256SUMS.txt` on the release
   lists each file's checksum.
3. Glance asks for administrator rights once, on its first start: reading
   temperatures, power and fans needs them, through the signed
   [PawnIO](https://github.com/namazso/PawnIO) driver the installer sets up.
   After that it starts without asking.

Glance looks for a new version once a day, and installs only one that
carries Glance's own signature.

## Privacy

No account, no ads, and nothing personal collected. Glance goes online only
to look for updates, look up lyrics, fetch files when first needed and send
the reports you choose to send, and for what you turn on yourself: the phone
remote, nearby sharing, and asking platforms for your AI limits and balances.
See the [guide](docs/guide.md#network-and-privacy).

## Hardware

| | Supported | Tried on real hardware |
|---|---|---|
| CPU | AMD Ryzen (Zen and later), Intel Core | AMD Ryzen 9 9950X |
| Motherboard sensors | ITE and Nuvoton (NCT67xx, and the NCT6683/6686/6687 on most MSI boards) Super I/O chips | ITE IT8689E |
| Memory temperature | DDR4 and DDR5 modules with a sensor | DDR5 |
| Graphics power | NVIDIA (NVML), AMD (ADL) discrete cards, Intel Arc (Intel's driver library) | NVIDIA RTX 5070 Ti |
| VRAM temperature | NVIDIA cards with GDDR6X or GDDR7 memory (NVAPI), and AMD and Intel cards whose driver reports it | NVIDIA RTX 5080, RTX 5060 Ti |
| Everything else | through Windows (the sources Task Manager uses) | |

On laptops, fans and board temperatures belong to the laptop's embedded
controller and are not shown, except an ASUS laptop's fans. If a reading is
wrong or missing, send the diagnostics from **Settings → General →
Diagnostics**, or copy them into an issue.

## Build

```
cargo build --release
makensis installer\glance.nsi
```

`scripts\release.ps1` does both, and builds the phone remote (`remote\`, a
crate of its own). The Android app is in `android\` (`gradlew
assembleRelease`, JDK 17). A debug build runs without asking for
administrator rights, and so without the driver's sensors. The pictures here
are drawn by Glance itself (`--features studio`).

## Licence

Glance is released under the MIT licence ([LICENSE](LICENSE)). It ships with
and builds in third-party software under its own licences: the PawnIO driver
setup (GPL-2.0 with an exception, its source attached to every release),
the PawnIO modules (LGPL-2.1, with their source in `pawnio-modules/source`),
the Archivo and Inter fonts (OFL 1.1) and Rust crates. See
[licenses/THIRD-PARTY.txt](licenses/THIRD-PARTY.txt).
