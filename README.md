# Muramasa

> **Status: In development — pre-release.**
>
> Muramasa is not yet released. Features, interfaces and supported targets may
> change, and there are no public downloads yet.

Muramasa is a desktop memory scanner, debugger and reverse-engineering
workbench. It gives you one window for inspecting a running process: search and
edit its memory, set breakpoints and watchpoints, follow disassembly and
registers, and automate repetitive work with scripts.

It is the GTK4 frontend for **black_box**, the reverse-engineering library that
does the actual process, memory, debugging and injection work. Muramasa presents
that functionality and forwards user intent; the low-level behaviour lives in
black_box.

## What it does

- Attach to a running process and inspect its modules and memory map.
- Scan for values, strings and byte patterns, then narrow results with rescans.
- Browse and edit memory in a paged hex view with multiple value formats.
- Debug with software and hardware breakpoints, watchpoints, stepping,
  disassembly, registers, a stack view and an instruction trace.
- Keep named address lists and cheat-style entries for quick navigation.
- Automate with the black_box script DSL, CE-style scripts, Rhai and WASM
  plugins.

Muramasa is developed primarily on Linux. A Windows backend exists; other
platforms depend on the corresponding black_box backend.

## Project status

Muramasa is early-stage, pre-release software. The source is published, but
there are no packaged releases yet. Public packages will appear once the first
release is ready.

## Building

For a local release build:

```bash
cargo build --release
```

You need a Rust toolchain, GTK4 development files, and the sibling `black_box`,
`kutility` and `gtk4_themes` working trees.

On Debian/Ubuntu, install GTK4 with:

```bash
sudo apt install libgtk-4-dev
```

On Windows with MSYS2 UCRT:

```bash
pacman -S mingw-w64-ucrt-x86_64-gtk4 \
          mingw-w64-ucrt-x86_64-toolchain \
          mingw-w64-ucrt-x86_64-pkg-config
```

## License

GPL-3.0
