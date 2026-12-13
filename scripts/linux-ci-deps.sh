#!/usr/bin/env bash
# Installs what building and smoke testing the Linux bundle needs on Ubuntu
# (24.04, x86_64 or arm64), as the CI and release workflows run it:
#
#   bash scripts/linux-ci-deps.sh
#
# Build: gpui's X11 and Wayland backends and fonts, and the cmake and ninja
# cef-dll-sys builds CEF's C++ wrapper with. Run: the libraries libcef.so loads
# (`ldd libcef.so`), Xvfb for a display, lavapipe for gpui's Vulkan, and xdotool,
# which presses Ctrl+Q for the smoke test's quit check.
set -euo pipefail

build=(
  build-essential clang cmake ninja-build pkg-config
  libasound2-dev libfontconfig-dev libfreetype-dev libssl-dev
  libvulkan-dev libwayland-dev libx11-xcb-dev libxcb1-dev
  libxkbcommon-dev libxkbcommon-x11-dev libzstd-dev
)
run=(
  libatk-bridge2.0-0t64 libatk1.0-0t64 libcups2t64 libdrm2 libgbm1 libgtk-3-0t64
  libnss3 libpango-1.0-0 libxcomposite1 libxdamage1 libxrandr2 libxshmfence1
  libasound2t64 libvulkan1 mesa-vulkan-drivers
  xvfb xauth xdotool
)

sudo apt-get update -q
sudo apt-get install -y -q --no-install-recommends "${build[@]}" "${run[@]}"
