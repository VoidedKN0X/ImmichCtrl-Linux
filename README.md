# ImmichCtrl for Linux phones

A native GTK4/libadwaita version of [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl),
the app for self-hosted [Immich](https://immich.app/) photo servers, for Linux phones
(postmarketOS/Alpine, Phosh). Written in Rust against Immich's REST API, with the
Ctrl series look of the Android app. No Android runtime, no emulation.

## Install on your phone (postmarketOS / Alpine, aarch64)

Download `ImmichCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/ImmichCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita libshumate gnome-keyring
tar xzf ImmichCtrl-Linux-*-aarch64-alpine.tar.gz && cd ImmichCtrl-Linux-*-aarch64-alpine
sh install.sh
```

## What works (0.1)

- Sign in with email and password, OAuth (through Immich's `app.immich:///oauth-callback`
  mobile redirect, like the official app) or an API key; the login is kept in the keyring
- **Photos**: the timeline by month, loading as you scroll, pinch for 2 to 7 photos per row,
  "On this day" memories along the top
- **Viewer**: swipe, pinch and double-tap zoom, videos, details (camera, place, people),
  favourite, archive, add to album, move to trash, save the original
- **Select** with a long press: favourite, add to album, archive, trash (restore and delete in Trash)
- **Search**: smart search, file name, description and text in photos; people
- **Library**: favourites, archive, trash (restore all, empty), locked folder (PIN), videos,
  people, map (OpenStreetMap), albums (open, create)
- **Backup**: folders you choose (Pictures and Videos by default), no duplicate uploads
  (checksums), 1 to 4 uploads at once, skip large videos, every 15 minutes, also with the
  window closed and after a restart (switch on the Backup page)

## Still to come (Android parity)

Day grouping, slideshow, editing and video trim, OCR text copy and faces in the viewer,
stacks, date and location changes, shared links, shared albums with comments, offline
albums, duplicates, partners, places, tags, folders, free up space, album sync, app lock,
read-only mode, admin tools, API keys and devices, notifications inbox, several accounts,
custom headers and client certificates, settings backup, Dutch, French and German.

## Build

```sh
scripts/make-sysroot.sh                            # once: the phone's libraries (Alpine aarch64)
scripts/build-phone.sh --release --features maps   # cross-build for the phone
PHONE=user@172.16.42.1 scripts/install-phone.sh    # build and install into the phone's ~/.local
cargo run                                          # run on this computer for testing
```

License: GPL-3.0-only, like ImmichCtrl.
