#!/bin/sh
# Builds the phone release tarball: ImmichCtrl-Linux-<version>-aarch64-alpine.tar.gz
# (immichctrl, icon, desktop entry, install.sh).
set -eu
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sh scripts/build-phone.sh --release --features maps
R=target/release-pkg/ImmichCtrl-Linux-$V-aarch64-alpine
rm -rf "$R"; mkdir -p "$R"
cp target/aarch64-unknown-linux-musl/release/immichctrl "$R/"
cp data/com.vknxworks.ImmichCtrl.desktop data/com.vknxworks.ImmichCtrl.metainfo.xml data/icons/com.vknxworks.ImmichCtrl.png LICENSE "$R/"
cat > "$R/install.sh" <<'INST'
#!/bin/sh
# Installs ImmichCtrl for the current user (no root). Run on the phone:  sh install.sh
# Needs: gtk4.0 libadwaita libshumate gnome-keyring
#   sudo apk add gtk4.0 libadwaita libshumate gnome-keyring gst-plugins-good
set -eu
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
install -m 755 immichctrl ~/.local/bin/
sed "s#^Exec=immichctrl#Exec=$HOME/.local/bin/immichctrl#" com.vknxworks.ImmichCtrl.desktop > ~/.local/share/applications/com.vknxworks.ImmichCtrl.desktop
install -m 644 com.vknxworks.ImmichCtrl.png ~/.local/share/icons/hicolor/256x256/apps/
pkill -x immichctrl 2>/dev/null || true
xdg-mime default com.vknxworks.ImmichCtrl.desktop x-scheme-handler/app.immich 2>/dev/null || true
echo "ImmichCtrl installed. Open it from the app grid."
INST
chmod +x "$R/install.sh"
tar -czf "$R.tar.gz" -C target/release-pkg "$(basename "$R")"
sha256sum "$R.tar.gz" | sed 's# .*/#  #' > "$R.tar.gz.sha256"
echo "$R.tar.gz"
