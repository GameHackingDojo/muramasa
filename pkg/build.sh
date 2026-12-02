#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

VERSION="${VERSION:-}"
PKGREL="${PKGREL:-}"
OUT_DIR="${OUT_DIR:-dist}"
STAGE_DIR="$OUT_DIR/stage"
UPKGM="${UPKGM:-../upkgm}"

if [[ ! "$VERSION" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
fi
VERSION="${VERSION#v}"

version_args=("--pkgver" "$VERSION")
if [[ -n "$PKGREL" ]]; then
  version_args+=("--pkgrel" "$PKGREL")
fi

if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
  cargo build --release
fi

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"
install -m755 target/release/Muramasa "$STAGE_DIR/muramasa"
install -m644 LICENSE "$STAGE_DIR/LICENSE"
install -m644 pkg/com.gamehackingdojo.Muramasa.metainfo.xml "$STAGE_DIR/"
cp -a pkg/icons "$STAGE_DIR/icons"

rm -f "$OUT_DIR"/*.deb "$OUT_DIR"/*.rpm "$OUT_DIR"/*.pkg.tar.zst "$OUT_DIR"/*.AppImage "$OUT_DIR"/*.tar.gz

if [[ -f "$UPKGM" && -x "$UPKGM" ]]; then
  upkgm_cmd=("$UPKGM")
else
  upkgm_cmd=(cargo run --quiet --release --manifest-path "$UPKGM/Cargo.toml" --)
fi

"${upkgm_cmd[@]}" \
  --template pkg/package.toml \
  --sources "$STAGE_DIR" \
  --output "$OUT_DIR" \
  "${version_args[@]}"
