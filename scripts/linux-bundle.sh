#!/usr/bin/env bash
# Assembles target/bundle-linux/ for Linux (aarch64 or x86_64): the browser, its
# helper, `orbit` and the CEF files Chromium looks for beside the executable.
#
#   scripts/linux-bundle.sh            # dev profile
#   scripts/linux-bundle.sh --release  # release profile
#   scripts/linux-bundle.sh --release --archive
#                                      # also target/orbit-linux-<arch>.tar.gz
#
# The bundle runs from wherever it is put: `target/bundle-linux/orbit-browser`.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
export CEF_PATH="${CEF_PATH:-$HOME/.local/share/cef}"

profile=debug
cargo_flags=()
archive=0
for arg in "$@"; do
  case "$arg" in
    --release) profile=release; cargo_flags+=(--release) ;;
    --archive) archive=1 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

cargo build "${cargo_flags[@]}" -p orbit-browser -p orbit-agent

# The CEF cef-dll-sys built against (it downloads one into $CEF_PATH on the first
# build, as on macOS).
cef_dir="$(dirname "$(find "$CEF_PATH" -name libcef.so -print -quit 2>/dev/null)")"
if [[ ! -f "$cef_dir/libcef.so" ]]; then
  echo "no CEF found under $CEF_PATH" >&2
  exit 1
fi

out=target/bundle-linux
rm -rf "$out"
mkdir -p "$out"

for binary in orbit-browser orbit-browser_helper orbit; do
  [[ -f target/$profile/$binary ]] && cp "target/$profile/$binary" "$out/"
done

cp "$cef_dir"/libcef.so "$cef_dir"/icudtl.dat "$cef_dir"/v8_context_snapshot.bin "$out/"
# CEF's libcef.so comes with its debug info: 2.4 GB of a 2.7 GB bundle, and
# 280 MB without. A release goes without; nothing on Linux reads it.
if [[ $profile == release ]]; then
  strip --strip-unneeded "$out/libcef.so"
fi
cp "$cef_dir"/*.pak "$out/"
cp -r "$cef_dir"/locales "$out/"
for optional in libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json libEGL.so libGLESv2.so; do
  [[ -f "$cef_dir/$optional" ]] && cp "$cef_dir/$optional" "$out/"
done

# What `install.sh` puts in place: a release archive unpacks to orbit/ and
# `orbit/install.sh` installs it (docs/linux.md).
cp scripts/linux-install.sh "$out/install.sh"
install -D -m 644 scripts/linux/com.browsewithorbit.app.desktop \
  "$out/share/applications/com.browsewithorbit.app.desktop"
install -D -m 644 app/assets/app-icons/mono.svg \
  "$out/share/icons/hicolor/scalable/apps/com.browsewithorbit.app.svg"

echo "bundle ready: $out/orbit-browser"

if [[ $archive == 1 ]]; then
  tarball="target/orbit-linux-$(uname -m).tar.gz"
  tar -C target -czf "$tarball" --transform 's,^bundle-linux,orbit,' bundle-linux
  echo "archive ready: $tarball"
fi
