#!/bin/sh
# Build ImmichCtrl for the phone here, then install it into the phone user's ~/.local
# (no root needed): binary, app-grid entry and icon.
#   PHONE=user@172.16.42.1 scripts/install-phone.sh
set -eu
cd "$(dirname "$0")/.."
PHONE="${PHONE:-user@172.16.42.1}"
SSH_OPTS="${SSH_OPTS:-}"
sh scripts/build-phone.sh --release --features maps
BIN=target/aarch64-unknown-linux-musl/release/immichctrl
tar -cf - -C target/aarch64-unknown-linux-musl/release immichctrl -C "$PWD/data" com.vknxworks.ImmichCtrl.desktop -C "$PWD/data/icons" com.vknxworks.ImmichCtrl.png |
ssh $SSH_OPTS "$PHONE" 'set -e
  d=$(mktemp -d); tar -xf - -C "$d"
  mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
  install -m 755 "$d/immichctrl" ~/.local/bin/immichctrl
  sed "s#^Exec=immichctrl#Exec=$HOME/.local/bin/immichctrl#" "$d/com.vknxworks.ImmichCtrl.desktop" > ~/.local/share/applications/com.vknxworks.ImmichCtrl.desktop
  install -m 644 "$d/com.vknxworks.ImmichCtrl.png" ~/.local/share/icons/hicolor/256x256/apps/
  # A running background instance keeps the old binary: restart it.
  pkill -x immichctrl 2>/dev/null || true
  rm -rf "$d"
  gtk4-update-icon-cache -q -t -f ~/.local/share/icons/hicolor 2>/dev/null || true
  update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
  # OAuth sign-in comes back as an app.immich: link.
  xdg-mime default com.vknxworks.ImmichCtrl.desktop x-scheme-handler/app.immich 2>/dev/null || true
  echo "installed: ~/.local/bin/immichctrl"'
