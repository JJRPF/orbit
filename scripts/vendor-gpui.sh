#!/usr/bin/env bash
# Recreates vendor/zed: Zed's repository at the pinned revision, with the
# patches below applied. Orbit Browser builds gpui from there.
#
# patches/gpui-bgra-surfaces.patch teaches gpui's surface element to draw
# 32-bit BGRA CVPixelBuffers with rounded corners, so CEF's IOSurface frames
# can be drawn without a copy.
#
# patches/gpui-ztracing-stub.patch points Zed's workspace dependency on
# `ztracing` at crates/ztracing-stub. gpui and sum_tree use ztracing, and it
# and its zlog and ztracing_macro are GPL-3.0-or-later. The stub dates from
# when the browser was under MIT OR Apache-2.0 and could not link them; it is
# kept because it is less to build. Ours is a no-op, as theirs is in any build
# without `--cfg ztracing`.
#
# patches/gpui-bare-popups.patch opens a pop-up that has no title bar as a
# borderless panel, where gpui gives it a hidden title bar. macOS keeps a
# titled window out from under the menu bar, so the panels laid over the
# browser window (the command bar) came out too low over a fullscreen one.
#
# patches/gpui-touchpad-scroll-phases.patch gives a touchpad's scroll on
# Wayland its phases: TouchPhase::Started when the fingers go down (a hold
# gesture, or the first scroll after they lifted) and TouchPhase::Ended when
# they lift (wl_pointer.axis_stop). gpui sent every one as Moved, so nothing
# could tell a scroll had ended: the page's fling and the sidebar's swipe
# between spaces need to.
#
# patches/gpui-portal-color-scheme.patch makes the Linux light/dark setting
# reliable: it retries the settings portal if it is not up yet when the app
# starts (gpui gave up after one try and stayed light), and falls back to
# GTK's color-scheme, and follows its changes, where the portal has no
# preference.
set -euo pipefail

ZED_REV=ef075910c99ce2c8fd07da4174e7c3bb71513f35
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/vendor/zed"

if [[ -d "$DEST" ]]; then
  echo "vendor/zed already exists; delete it first to recreate it" >&2
  exit 1
fi

mkdir -p "$ROOT/vendor"
git clone --filter=blob:none --no-checkout https://github.com/zed-industries/zed "$DEST"
git -C "$DEST" checkout --quiet "$ZED_REV"
git -C "$DEST" apply "$ROOT/patches/gpui-bgra-surfaces.patch"
git -C "$DEST" apply "$ROOT/patches/gpui-ztracing-stub.patch"
git -C "$DEST" apply "$ROOT/patches/gpui-bare-popups.patch"
git -C "$DEST" apply "$ROOT/patches/gpui-touchpad-scroll-phases.patch"
git -C "$DEST" apply "$ROOT/patches/gpui-portal-color-scheme.patch"
echo "vendor/zed ready at $ZED_REV with the gpui patches applied"
