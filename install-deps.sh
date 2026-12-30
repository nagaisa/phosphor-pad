#!/bin/sh
# Installs what Phosphor needs to build, and the small tools some keys use, with your distribution's own
# package manager. Shows the command and asks first. Works on Fedora, Debian, Ubuntu, Arch, openSUSE and
# distributions based on them.
#   ./install-deps.sh             show it, ask, install
#   ./install-deps.sh --dry-run   only show it
#   ./install-deps.sh --tools     only the tools, for the ready-made download
set -eu

DRY=
ONLY_TOOLS=
for a in "$@"; do
  case "$a" in
    -n|--dry-run) DRY=1 ;;
    --tools) ONLY_TOOLS=1 ;;
    *) sed -n '2,7s/^# \{0,1\}//p' "$0"; exit 0 ;;
  esac
done

RUST=1.95 # the same as rust-version in Cargo.toml
have() { command -v "$1" >/dev/null 2>&1; }

if [ -e /run/ostree-booted ]; then
  echo "This system's own files are read-only (Silverblue, Kinoite, Bazzite…), so this script can't install here."
  echo "The packages are listed in README.md: build in a toolbox, and layer the tools with rpm-ostree."
  exit 1
fi

# the program that presses keys: the same choice as the System plugin makes
if [ -n "${WAYLAND_DISPLAY:-}" ]; then
  case "$(printf %s "${XDG_CURRENT_DESKTOP:-}" | tr '[:upper:]' '[:lower:]')" in
    *sway*|*hypr*|*river*|*wlroots*) KEYS=wtype ;;
    *) KEYS=ydotool ;;
  esac
else
  KEYS=xdotool
fi

# NEED builds Phosphor. TOOLS are for sound, opening links and hotkeys; one that's missing is left out.
if have dnf; then
  NEED="gcc cmake"; TOOLS="pulseaudio-utils pipewire-utils wireplumber xdg-utils $KEYS"
  INSTALL="dnf install"
  version() { dnf -q repoquery --qf '%{version}\n' "$1" 2>/dev/null | tail -n 1; }
elif have apt-get; then
  NEED="build-essential cmake"; TOOLS="pulseaudio-utils pipewire-bin wireplumber xdg-utils $KEYS"
  INSTALL="apt-get install"
  version() { apt-cache show "$1" 2>/dev/null | sed -n 's/^Version: //p' | head -n 1; }
elif have pacman; then
  NEED="base-devel cmake"; TOOLS="libpulse pipewire wireplumber xdg-utils $KEYS"
  INSTALL="pacman -S --needed"
  version() { LC_ALL=C pacman -Si "$1" 2>/dev/null | sed -n 's/^Version *: //p' | head -n 1; }
elif have zypper; then
  NEED="gcc cmake"; TOOLS="pulseaudio-utils pipewire-tools wireplumber xdg-utils $KEYS"
  INSTALL="zypper install"
  version() { LC_ALL=C zypper --non-interactive info "$1" 2>/dev/null | sed -n 's/^Version *: //p' | head -n 1; }
else
  echo "This script doesn't know your package manager. Install these yourself:"
  echo "  to build:  a C compiler (gcc) and cmake"
  echo "  for keys:  pactl, wpctl, pw-record or parec, xdg-open, $KEYS"
  exit 1
fi

if [ -n "$ONLY_TOOLS" ]; then NEED=; fi
echo "Looking up the packages…"
LIST=$NEED
for p in $TOOLS; do
  v=$(version "$p" || true)
  if [ -z "$v" ]; then
    echo "  $p: not available here, left out"
    if [ "$p" = "$KEYS" ]; then KEYS=; fi
    continue
  fi
  case "$p $v" in
    "ydotool 0."*)
      echo "  ydotool: this distribution has $v, but Phosphor needs 1.0 or newer. Left out"
      KEYS=
      continue ;;
  esac
  LIST="$LIST $p"
done

ROOT=
if [ "$(id -u)" != 0 ]; then ROOT="sudo "; fi
echo
echo "This will run:"
echo "  $ROOT$INSTALL $LIST"
echo
if [ -z "$DRY" ]; then
  printf 'Go ahead? [y/N] '
  read -r answer || answer=
  case "$answer" in
    y|Y|yes|Yes) $ROOT$INSTALL $LIST ;; # the package manager asks once more
    *) echo "Nothing was installed."; exit 0 ;;
  esac
  echo
fi

if [ -z "$KEYS" ]; then
  echo "Hotkey and Text keys won't work until you have a program that presses keys: see docs/SYSTEMS.md."
elif [ "$KEYS" = ydotool ]; then
  echo "Hotkey and Text keys need permission to use /dev/uinput, or ydotool's service, ydotoold, running: see docs/SYSTEMS.md."
fi

if [ -n "$ONLY_TOOLS" ]; then
  echo "Next: ./run.sh"
  exit 0
fi

# Rust isn't taken from the distribution, since many have one that's too old
PATH="$PATH:$HOME/.cargo/bin"
now=$(rustc --version 2>/dev/null | cut -d' ' -f2 || true)
if [ -z "$now" ]; then
  echo "Next, install Rust $RUST or newer from https://rustup.rs, then run ./build-and-run.sh"
elif [ "$(printf '%s\n' "$RUST" "$now" | sort -V | head -n 1)" != "$RUST" ]; then
  echo "Your Rust is $now, and Phosphor needs $RUST or newer. Run: rustup update"
  echo "(if you don't have rustup, get it from https://rustup.rs). Then run ./build-and-run.sh"
else
  echo "Rust $now is new enough. Next: ./build-and-run.sh"
fi
