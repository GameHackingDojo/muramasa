# Packaging

Everything is generated from one manifest: [`package.toml`](package.toml).
`upkgm` reads it, renders the desktop entry, stages the install tree, and emits
every artifact. Do not hand-edit files inside `dist/`.

## Artifacts

| Format | File | Output owner |
| --- | --- | --- |
| Debian | `muramasa_<ver>-<rel>_amd64.deb` | `upkgm` (`distro/deb.rs`) |
| RPM | `muramasa-<ver>-<rel>.x86_64.rpm` | `upkgm` (`distro/rpm.rs`) |
| Arch | `muramasa-<ver>-<rel>-x86_64.pkg.tar.zst` | `upkgm` (`distro/arch.rs`) |
| AppImage | `muramasa-<ver>-<rel>-x86_64.AppImage` | `upkgm` + `appimagetool` |
| Portable | `muramasa-<ver>-x86_64.tar.gz` | `upkgm` (`distro/tarball.rs`) |

The tarball is the AUR `muramasa-bin` source and the generic Linux fallback.

## Build

Requirements: GTK 4.22+ (`gtk4` dev package), Rust, `git`, `zstd`.
`appimagetool` is only needed for the AppImage target.

```sh
pkg/build.sh
```

Useful environment variables:

- `VERSION=1.2.3` — override the version (a `v` prefix is stripped).
- `PKGREL=2` — override the release number.
- `SKIP_BUILD=1` — reuse `target/release/Muramasa`.
- `APPIMAGETOOL=/path/to/appimagetool` — explicit AppImage tool.
- `UPKGM=/path/to/upkgm` — use a prebuilt builder instead of
  `cargo run --manifest-path ../upkgm/Cargo.toml`.
- `OUT_DIR=dist` — artifact directory.

## Release automation

Two tag-driven workflows exist:

- `.gitea/workflows/release.yml` — builds in an `archlinux` container, uploads
  workflow artifacts, and attaches packages to the Gitea release.
- `.github/workflows/release.yml` — same build, published with
  `softprops/action-gh-release`.

Both trigger on `v*` tags and on manual dispatch. Sibling repositories
(`black_box`, `kutility`, `gtk4_themes`, `upkgm`) are checked out next to
Muramasa; the workflows read `secrets.SIBLING_TOKEN` for private checkouts.
GitHub mirrors are assumed to live under `KenMasters/*`; change
`SIBLING_OWNER` if the organisation differs.

## Install and uninstall

```sh
sudo apt install ./muramasa_<ver>-<rel>_amd64.deb
sudo apt remove muramasa
```

```sh
sudo dnf install ./muramasa-<ver>-<rel>.x86_64.rpm
sudo dnf remove muramasa
```

```sh
sudo pacman -U muramasa-<ver>-<rel>-x86_64.pkg.tar.zst
sudo pacman -R muramasa
```

The AppImage runs without installation. The tarball installs into `/usr`:

```sh
sudo tar -xzf muramasa-<ver>-x86_64.tar.gz -C /
```

Application listing comes from the installed `.desktop` file, the hicolor
icons, and the AppStream metainfo (`pkg/*.metainfo.xml`).

## AUR

`aur/` contains the `muramasa-bin` recipe. For each release:

1. Bump `pkgver` in `aur/PKGBUILD`.
2. Update `sha256sums` from the published tarball.
3. Run `makepkg --printsrcinfo > .SRCINFO` in `aur/`.
4. Push to the AUR repository.

## Distribution targets

Native packages target current distro releases. AppImage, the portable
tarball, and future Flatpak/Windows/macOS bundles carry their own GTK where the
host toolkit is older than 4.22.

Planned next steps:

- Flatpak manifest built from source for Flathub.
- NSIS installer and portable ZIP for Windows.
- `.app`/DMG once the macOS backend is ready.
- Signed apt/rpm/pacman repositories, AppImageHub listing, and Flathub
  submission.
