#!/usr/bin/env bash
# Installs, updates or removes Orbit on Linux.
#
#   ./install.sh                       # from a release archive's orbit/ folder
#   scripts/linux-install.sh           # from a checkout: target/bundle-linux
#   scripts/linux-install.sh orbit-linux-aarch64.tar.gz
#   scripts/linux-install.sh --default # and make Orbit the default browser
#   scripts/linux-install.sh --uninstall
#
# The bundle goes to a root-owned /opt/orbit (1Password's browser check turns
# away a browser whose files the user can write to), `orbit-browser` and
# `orbit` are linked into /usr/local/bin, and the desktop entry and icon go
# under /usr/local/share. Running it again with a newer bundle is the update:
# the new copy is put beside the old one and swapped in. The profile
# (~/.local/share/orbit-browser) is never touched.
#
# Run it as yourself: it asks sudo for the parts that need root, and the
# default browser is set for you, not for root.
#
#   --prefix <dir>   where the bundle goes (/opt/orbit)
#   --bindir <dir>   where the commands are linked (/usr/local/bin)
#   --datadir <dir>  where the desktop entry and icon go (/usr/local/share)
#   --default        make Orbit the default browser (xdg-settings)
#   --uninstall      remove what an install put in place
#   --dry-run        print the commands instead of running them
set -euo pipefail

# All of it is read before any of it runs, so an update or an uninstall can
# replace or remove this very file.
main() {
  local here
  here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  prefix=/opt/orbit
  bindir=/usr/local/bin
  datadir=/usr/local/share
  make_default=0
  uninstall=0
  dry_run=0
  local source=""
  while (($#)); do
    case "$1" in
      --prefix) prefix="${2:?--prefix needs a folder}"; shift ;;
      --bindir) bindir="${2:?--bindir needs a folder}"; shift ;;
      --datadir) datadir="${2:?--datadir needs a folder}"; shift ;;
      --default) make_default=1 ;;
      --uninstall) uninstall=1 ;;
      --dry-run) dry_run=1 ;;
      -h | --help) sed -n '2,25p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
      -*) echo "unknown option: $1" >&2; exit 2 ;;
      *) source="$1" ;;
    esac
    shift
  done
  prefix="${prefix%/}"
  entry_id=com.browsewithorbit.app
  entry="$datadir/applications/$entry_id.desktop"
  icon="$datadir/icons/hicolor/scalable/apps/$entry_id.svg"
  allowlist=/etc/1password/custom_allowed_browsers

  if ((EUID == 0)); then
    sudo=()
  else
    sudo=(sudo)
  fi

  if ((uninstall)); then
    remove
    exit 0
  fi

  # The bundle: what was named, else the folder this script is in when it is
  # a bundle (a release archive), else a checkout's target/bundle-linux.
  if [[ -z $source ]]; then
    if [[ -x $here/orbit-browser ]]; then
      source="$here"
    else
      source="$here/../target/bundle-linux"
    fi
  fi
  if [[ -f $source && $source == *.tar.gz ]]; then
    unpacked="$(mktemp -d)"
    trap 'rm -rf "$unpacked"' EXIT
    tar -C "$unpacked" -xzf "$source"
    source="$(find "$unpacked" -mindepth 1 -maxdepth 2 -name orbit-browser -type f -printf '%h\n' -quit)"
  fi
  source="$(cd "${source:-/nonexistent}" 2>/dev/null && pwd)" || true
  local file
  for file in orbit-browser orbit-browser_helper libcef.so icudtl.dat resources.pak; do
    if [[ ! -f $source/$file ]]; then
      echo "not an Orbit bundle (no $file): ${source:-?}" >&2
      echo "build one with scripts/linux-bundle.sh --release, or name the bundle or archive" >&2
      exit 1
    fi
  done
  if [[ $source == "$prefix" ]]; then
    echo "$source is already where Orbit is installed; name a newer bundle to update it" >&2
    exit 1
  fi

  install_bundle "$source"
  install_links
  install_entry "$source"
  allow_in_1password
  if ((make_default)); then
    set_default
  fi
  echo "installed: $prefix/orbit-browser"
  if ((!make_default)) && ! is_default; then
    echo "to make Orbit the default browser: $prefix/install.sh --default, or Make Default in its settings"
  fi
}

run() {
  if ((dry_run)); then
    printf '+'
    printf ' %q' "$@"
    printf '\n'
  else
    "$@"
  fi
}

# Root runs nothing as sudo; anyone else asks it.
as_root() {
  run "${sudo[@]}" "$@"
}

# Whether Orbit runs from the installed copy, which keeps its files open until
# it quits. One that was updated under it runs from the copy swapped out,
# `<prefix>.old/orbit-browser (deleted)`.
running() {
  local exe pid
  for pid in /proc/[0-9]*; do
    exe="$(readlink "$pid/exe" 2>/dev/null)" || continue
    exe="${exe% (deleted)}"
    case "$exe" in
      "$prefix"/orbit-browser | "$prefix"/orbit-browser_helper) return 0 ;;
      "$prefix".old/orbit-browser | "$prefix".old/orbit-browser_helper) return 0 ;;
    esac
  done
  return 1
}

# Copied beside the old one, owned by root and writable by no one else, and
# swapped in: a copy that stops halfway leaves the old one working.
install_bundle() {
  local source="$1" was_running=0
  running && was_running=1
  as_root mkdir -p "$(dirname "$prefix")"
  as_root rm -rf "$prefix.new" "$prefix.old"
  as_root cp -R --no-preserve=ownership,timestamps "$source" "$prefix.new"
  # Chromium makes this on a run from a writable folder; it is the user's.
  as_root rm -rf "$prefix.new/extensions"
  # A dev bundle's (or an older archive's) libcef.so still has CEF's debug
  # info, 2.4 GB that nothing installed reads.
  if command -v strip >/dev/null && command -v readelf >/dev/null &&
    readelf -S "$source/libcef.so" | grep -q '\.debug_info'; then
    as_root strip --strip-unneeded "$prefix.new/libcef.so"
  fi
  as_root cp "${BASH_SOURCE[0]}" "$prefix.new/install.sh"
  as_root chown -R root:root "$prefix.new"
  as_root chmod -R u+rwX,go+rX,go-w "$prefix.new"
  as_root chmod 755 "$prefix.new/install.sh"
  if [[ -e $prefix ]]; then
    as_root mv "$prefix" "$prefix.old"
  fi
  as_root mv "$prefix.new" "$prefix"
  as_root rm -rf "$prefix.old"
  if ((was_running)); then
    echo "Orbit is running: quit it and open it again for the new version"
  fi
}

# A link that is already there and points elsewhere is someone else's, and
# stays.
install_links() {
  local name target
  as_root mkdir -p "$bindir"
  for name in orbit-browser orbit; do
    [[ -f $prefix/$name || $dry_run == 1 ]] || continue
    target="$bindir/$name"
    if [[ -e $target || -L $target ]] && [[ "$(readlink "$target" 2>/dev/null)" != "$prefix/$name" ]]; then
      echo "left alone: $target is not a link to $prefix/$name"
      continue
    fi
    as_root ln -sfn "$prefix/$name" "$target"
  done
}

install_entry() {
  local source="$1" from_entry from_icon staged
  from_entry="$source/share/applications/$entry_id.desktop"
  from_icon="$source/share/icons/hicolor/scalable/apps/$entry_id.svg"
  # A bundle from before these were in it: the checkout has them.
  [[ -f $from_entry ]] || from_entry="$(dirname "${BASH_SOURCE[0]}")/linux/$entry_id.desktop"
  [[ -f $from_icon ]] || from_icon="$(dirname "${BASH_SOURCE[0]}")/../app/assets/app-icons/mono.svg"
  staged="$(mktemp)"
  sed "s|/opt/orbit/|$prefix/|g" "$from_entry" >"$staged"
  as_root install -D -m 644 "$staged" "$entry"
  rm -f "$staged"
  if [[ -f $from_icon ]]; then
    as_root install -D -m 644 "$from_icon" "$icon"
  fi
  refresh_caches
  local own="${XDG_DATA_HOME:-$HOME/.local/share}/applications/$entry_id.desktop"
  if ((EUID != 0)) && [[ -f $own ]]; then
    echo "note: $own is yours and hides the installed entry; remove it to use the new one"
  fi
}

refresh_caches() {
  if command -v update-desktop-database >/dev/null; then
    as_root update-desktop-database -q "$datadir/applications" || true
  fi
  if command -v gtk-update-icon-cache >/dev/null && [[ -f $datadir/icons/hicolor/index.theme ]]; then
    as_root gtk-update-icon-cache -q -t "$datadir/icons/hicolor" || true
  fi
}

# 1Password's desktop app talks only to browsers it knows, and to those named
# in this root-owned list.
allow_in_1password() {
  [[ -d /etc/1password || -d /opt/1Password ]] || return 0
  if [[ -f $allowlist ]] && grep -qx orbit-browser "$allowlist"; then
    return 0
  fi
  as_root mkdir -p "$(dirname "$allowlist")"
  if ((dry_run)); then
    echo "+ echo orbit-browser >> $allowlist"
  else
    # On a line of its own, also after a last line with no newline.
    if [[ -s $allowlist && -n "$(tail -c 1 "$allowlist")" ]]; then
      echo | "${sudo[@]}" tee -a "$allowlist" >/dev/null
    fi
    echo orbit-browser | "${sudo[@]}" tee -a "$allowlist" >/dev/null
    "${sudo[@]}" chmod 644 "$allowlist"
  fi
  echo "1Password: added orbit-browser to $allowlist (restart 1Password to pick it up)"
}

# Without $BROWSER: xdg-settings answers with it, and refuses to set the
# browser while it is set (Omarchy sets it in terminals). Either way what
# counts is mimeapps.list, which links from other apps go by.
is_default() {
  [[ "$(env -u BROWSER xdg-settings check default-web-browser "$entry_id.desktop" 2>/dev/null)" == yes ]]
}

set_default() {
  if ((EUID == 0)); then
    echo "not setting the default browser for root: run this as yourself with --default," >&2
    echo "or use Make Default in Orbit's settings" >&2
    return 0
  fi
  if ! command -v xdg-settings >/dev/null; then
    echo "xdg-settings is missing (xdg-utils): use Make Default in Orbit's settings" >&2
    return 0
  fi
  if run env -u BROWSER xdg-settings set default-web-browser "$entry_id.desktop"; then
    ((dry_run)) || echo "Orbit is the default browser"
  else
    echo "xdg-settings could not make Orbit the default browser: use Make Default in its settings" >&2
  fi
}

remove() {
  local name
  if [[ -e $prefix ]] && running; then
    echo "Orbit is running from $prefix: quit it first" >&2
    exit 1
  fi
  for name in orbit-browser orbit; do
    if [[ "$(readlink "$bindir/$name" 2>/dev/null)" == "$prefix/$name" ]]; then
      as_root rm -f "$bindir/$name"
    fi
  done
  as_root rm -f "$entry" "$icon"
  refresh_caches
  # The list names the program, not the copy: while another one is
  # installed in the usual place, it stays.
  local other=0
  [[ $prefix != /opt/orbit && -x /opt/orbit/orbit-browser ]] && other=1
  if ((!other)) && [[ -f $allowlist ]] && grep -qx orbit-browser "$allowlist"; then
    if ((dry_run)); then
      echo "+ sed -i '/^orbit-browser\$/d' $allowlist"
    else
      "${sudo[@]}" sed -i '/^orbit-browser$/d' "$allowlist"
    fi
  fi
  as_root rm -rf "$prefix" "$prefix.new" "$prefix.old"
  echo "removed Orbit from $prefix"
  echo "your profile is still in ${XDG_DATA_HOME:-$HOME/.local/share}/orbit-browser (and logs in ${XDG_STATE_HOME:-$HOME/.local/state}/orbit-browser)"
  if ((EUID != 0)) && is_default; then
    echo "Orbit was the default browser: choose another, e.g. xdg-settings set default-web-browser firefox.desktop"
  fi
}

main "$@"
exit 0
