# Linux

Orbit builds and runs on Linux (tested on aarch64, Arch-based Omarchy, Hyprland
and Wayland; X11 is built in too).

```sh
scripts/linux-bundle.sh                       # dev build into target/bundle-linux/
scripts/linux-bundle.sh --release --archive   # release build and target/orbit-linux-<arch>.tar.gz
target/bundle-linux/orbit-browser
```

CEF is downloaded into `$CEF_PATH` (default `~/.local/share/cef`) on the first
build, as on macOS. The bundle is `orbit-browser`, its helper
`orbit-browser_helper`, `orbit`, `libcef.so` and CEF's data files in one folder;
the binaries find `libcef.so` through an `$ORIGIN` rpath.

## How it differs from macOS

- **Pages are always off-screen.** CEF paints BGRA frames and gpui draws them
  as an image. There are no native views, no IOSurface sharing and no WebKit
  fallback. Chromium paints at one pixel per view pixel whatever scale it is
  told, so on a HiDPI screen the view is made as big as the window is in
  device pixels, and the page is zoomed to match (`Shared::view_scale`,
  `zoom_base`). Mouse and popup positions are scaled the same way.
- **Extension popups are popovers in the browser window**, not windows of
  their own (`window_chrome::popups_in_window`). Wayland cannot put a window
  under its button, Omarchy gives every floating window a title bar, and focus
  that follows the pointer took the focus back, closing the popup, as soon as
  the pointer moved. A click outside or Escape closes one.
- **Shortcuts.** Command is Control: `cmd-` in a keymap becomes `ctrl-`
  (`gpui_cef::native_keystroke`). Word movement in text fields is Ctrl-arrows.
- **Folders** follow XDG: the profile is `$XDG_DATA_HOME/orbit-browser`
  (`~/.local/share/orbit-browser`), logs `$XDG_STATE_HOME/orbit-browser`.
- **Sandbox** is off (`no_sandbox`), since the helper is not set uid.
- **`GPUI_CEF_DUMP_FRAMES=<folder>`** (with the dev switches on) writes the
  page's latest frame to `<folder>/page.png`, for checking a page when the
  screen cannot be captured.

## Password managers

Password managers' extensions talk to their desktop apps through native
messaging. The apps register only with the browsers they know, so at startup
Orbit copies their registrations (1Password, Bitwarden) into
`NativeMessagingHosts` in its profile, from the first of
`$XDG_CONFIG_HOME/{google-chrome,chromium,BraveSoftware/Brave-Browser,microsoft-edge}/NativeMessagingHosts`,
`/etc/opt/chrome/native-messaging-hosts` and
`/etc/chromium/native-messaging-hosts` that has one.

1Password on Linux also checks which browser is calling, and talks only to one
it trusts:

- **Install Orbit root-owned**, for example in `/opt/orbit` (`sudo cp -a
  target/bundle-linux /opt/orbit`, then `sudo chown -R root:root /opt/orbit`).
  1Password refuses a browser binary the user could change, so one run from
  the build folder is not trusted.
- **List it** in `/etc/1password/custom_allowed_browsers`, one process name a
  line (`orbit-browser`), root-owned and not writable by others, then restart
  1Password.

## Not done yet

Passwords (stock CEF has no password manager hooks), keychain, default browser,
login item, updates, crash reports and the notification/screen-capture
integrations are the macOS ones or stubs. Key events use X11 key codes for the
common keys and fall back to the Windows virtual key code for the rest.
