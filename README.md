# Muramasa

> **Status: In development — pre-1.0, no releases.**
>
> Muramasa is early-stage, pre-1.0 software. There are no releases and nothing
> to download — build from source. Interfaces and supported targets may change.

A modern cross-platform GUI for the black_box reverse-engineering framework.

Muramasa gives you one window to inspect and edit memory, scan for values
and byte patterns, follow disassembly and registers, set breakpoints and
watchpoints, capture instruction traces, and automate repetitive work with
scripts.

It is built on **black_box**, the universal, cross-platform reverse-engineering framework
written in Rust that does the actual process, memory, debugging and injection work.
Muramasa presents that functionality and forwards user intent; the low-level
behaviour lives in black_box.

## Dependencies

Muramasa is not a standalone repository build. It depends on these sibling
Game Hacking Dojo projects (cloned next to it and consumed from source):

- [`black_box`](https://github.com/GameHackingDojo/black_box) — the
  reverse-engineering framework Muramasa is built on (process, memory, debugging,
  injection, scripting). Required.
- [`kutility`](https://github.com/GameHackingDojo/kutility) — shared Rust/GTK4
  helpers (hex formatting, files, dialogs, workers, etc.). Required.
- [`gtk4_themes`](https://github.com/GameHackingDojo/gtk4_themes) — shared GTK4
  theme resources and theme-loading API. Required.

These are libraries/resources with no releases of their own; build Muramasa
against their source.

## What it does

- Attach to a running process and inspect its modules and memory map.
- Scan for values, strings and byte patterns, then narrow results with rescans.
- Browse and edit memory in a paged hex view with multiple value formats.
- Debug with software and hardware breakpoints, watchpoints, stepping,
  disassembly, registers, a stack view and an instruction trace.
- Keep named address lists and cheat-style entries for quick navigation.
- Automate with the black_box script DSL, CE-style scripts, Rhai and WASM
  plugins.

Muramasa is cross-platform: Linux, Windows and macOS are all targets. Linux is
furthest along today; the Windows and macOS backends are present and being
filled in.

## Screenshots

| | |
| --- | --- |
| ![Screenshot 1](screenshots/01.png) | ![Screenshot 2](screenshots/02.png) |
| ![Screenshot 3](screenshots/03.png) | ![Screenshot 4](screenshots/04.png) |
| ![Screenshot 5](screenshots/05.png) | ![Screenshot 6](screenshots/06.png) |
| ![Screenshot 7](screenshots/07.png) | |

## Project status

Muramasa is early-stage, pre-1.0 software. The source is public, but there are
**no releases and no prebuilt binaries to download**. Build from source (below)
to run the current tree. Expect rough edges.

## Building

Clone Muramasa and its sibling dependencies side by side:

```bash
mkdir ghd && cd ghd
git clone https://github.com/GameHackingDojo/black_box.git
git clone https://github.com/GameHackingDojo/kutility.git
git clone https://github.com/GameHackingDojo/gtk4_themes.git
git clone https://github.com/GameHackingDojo/muramasa.git
```

Then build:

```bash
cd muramasa
cargo build --release
```

You need a Rust toolchain and GTK4 development files.

On Debian/Ubuntu, install GTK4 with:

```bash
sudo apt install libgtk-4-dev
```

On macOS with Homebrew:

```bash
brew install gtk4 pkg-config
```

On Windows with MSYS2 UCRT:

```bash
pacman -S mingw-w64-ucrt-x86_64-gtk4 \
          mingw-w64-ucrt-x86_64-toolchain \
          mingw-w64-ucrt-x86_64-pkg-config
```

## License

GPL-3.0-or-later (GPLv3+). See [LICENSE](LICENSE).
