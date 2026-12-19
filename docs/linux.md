# Linux

Orbit builds and runs on Linux (tested on aarch64, Arch-based Omarchy, Hyprland
and Wayland; X11 is built in too).

```sh
scripts/linux-bundle.sh                       # dev build into target/bundle-linux/
scripts/linux-bundle.sh --release --archive   # release build and target/orbit-linux-<arch>.tar.gz
target/bundle-linux/orbit-browser
```

## Installing

A release archive (or `target/orbit-linux-<arch>.tar.gz`) unpacks to `orbit/`;
its installer does the rest:

```sh
tar -xzf orbit-linux-aarch64.tar.gz
orbit/install.sh --default
```

From a checkout, `scripts/linux-install.sh` installs `target/bundle-linux`, or
the bundle or archive it is given. Run it as yourself; it asks `sudo` for the
parts that need root. It:

- copies the bundle to **`/opt/orbit`**, owned by root and writable by no one
  else. 1Password's browser check refuses a browser binary the user can write
  to (`BrowserProcessVerification(BinaryPermissions)`), so a copy in your home
  folder does not get passkeys and fill from it;
- links `orbit-browser` and `orbit` into `/usr/local/bin`;
- installs the desktop entry `com.browsewithorbit.app.desktop` (named for the
  windows' app id, with the web MIME types and `x-scheme-handler/http(s)`) and
  the icon under `/usr/local/share`;
- adds `orbit-browser` to `/etc/1password/custom_allowed_browsers` when
  1Password is installed (restart 1Password after the first install);
- with `--default`, makes Orbit the default browser with `xdg-settings`. Make
  Default in Orbit's settings does the same.

`--prefix`, `--bindir` and `--datadir` put it elsewhere, and `--dry-run`
prints what it would do.

**Updating** is the same command with the newer bundle or archive: the new
copy goes beside the old one and is swapped in, so a failed copy leaves the
old one working. Quit Orbit and open it again afterwards. The installed copy
keeps its installer, so `/opt/orbit/install.sh <archive>` works too.

**Uninstalling:** `/opt/orbit/install.sh --uninstall` (with Orbit quit)
removes `/opt/orbit`, the links, the desktop entry, the icon and the
1Password line. The profile stays in `~/.local/share/orbit-browser` and the
logs in `~/.local/state/orbit-browser`; delete those too to remove everything.
If Orbit was the default browser, pick another
(`xdg-settings set default-web-browser firefox.desktop`).

## Building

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
- **Keyring.** Cookies and saved passwords are encrypted with the key in a
  Secret Service entry of Orbit's own, "Orbit Browser Safe Storage"
  (application `orbit-browser`), not with "Chromium Safe Storage", which every
  unbranded Chromium shares (`app/src/keyring.rs`). Chromium has both names
  built in and no setting for them, so `orbit-browser` exports its own
  `dbus_message_iter_append_basic`, which libcef calls before libdbus's, and
  renames Chromium's entry in the Secret Service messages it sends. The secret
  portal is off (`DbusSecretPortal`): Chromium asks it as
  `org.chromium.Chromium` whatever the app, so its secret is shared as well.
  - **A profile from before** has its data under Chromium's key. On the first
    launch with this, before the engine starts, Orbit makes its entry with a
    new secret and encrypts every value again with it, recording each database
    in `Orbit Keyring` in the profile. Chromium's entry is only read. Until
    that is done (the keyring locked and its prompt dismissed, another Orbit
    still running), the engine stays on Chromium's entry, and the next launch
    tries again.
  - **KDE**: Chromium keeps its key in KWallet there, which is not brought
    over; Orbit stays on Chromium's KWallet entry.
  - **No Secret Service** (a bare window manager without gnome-keyring,
    KWallet or another secret service): Chromium falls back to a fixed key, so
    cookies are only as safe as the files in the profile.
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

Passwords (stock CEF has no password manager hooks), login item,
updates from inside the app, crash reports and the notification/screen-capture
integrations are the macOS ones or stubs. Key events use X11 key codes for the
common keys and fall back to the Windows virtual key code for the rest.
