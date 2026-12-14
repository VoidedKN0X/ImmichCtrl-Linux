# ImmichCtrl for Linux phones

A native GTK4/libadwaita version of [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl),
the app for self-hosted [Immich](https://immich.app/) photo servers, for Linux phones
(postmarketOS/Alpine, Phosh). Written in Rust against Immich's REST API, with the
Ctrl Tonal look of the Android app (0.20). No Android runtime, no emulation.

## Install on your phone (postmarketOS / Alpine, aarch64)

Download `ImmichCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/ImmichCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita libshumate gnome-keyring gst-plugins-good
tar xzf ImmichCtrl-Linux-*-aarch64-alpine.tar.gz && cd ImmichCtrl-Linux-*-aarch64-alpine
sh install.sh
```

## Features

Everything ImmichCtrl for Android does, on a Linux phone:

**Photos**: the timeline by day or month (opens instantly from its cache, months load as you
scroll, a month bubble while scrolling), pinch for 2 to 7 per row, "On this day" memories played
like stories, slideshows of any album, search or the timeline (timing, shuffle, loop), live
updates from other devices, and this phone's photos that aren't backed up yet.

**Viewer**: zoom (originals when zooming, if you like), videos, live photos, swipe; editing (crop,
rotate, mirror; saved on the server and undoable); lossless video trimming saved to Immich or the
phone; copy text from photos (OCR); faces, and changing who's who; stacks (browse, cover, unstack);
change the date, time and location of one photo or many; details with a mini map and the owner;
share at full size or smaller, without location, or as a link with expiry, password and download
options.

**Library**: favourites, people (name, hide, merge, one or several), places, map with date and
favourite filters, videos, recently added, archive, locked folder (PIN or fingerprint), shared
links, partners, tags, folders, on this device, trash, duplicates, offline albums (their lists
encrypted on the phone), and albums with search, six sort orders, grid or list, sharing with
people (editors and viewers), comments and likes.

**Search**: smart search, file name, description and text in photos, with filters for people,
place, camera, dates, type, favourites, archived and not in any album.

**Backup**: the folders you choose, no duplicates, 1 to 4 at once, Wi-Fi only, charging only,
videos only on Wi-Fi, skip large videos, only since a date, album sync, free up space, also with
the window closed and after a restart; open or share photos with ImmichCtrl to upload them.

**Privacy and control**: app lock (PIN and fingerprint through fprintd, lock-again timer),
read-only mode, show maps switch, home network address, custom headers and client certificates,
sign in with email and password, OAuth or an API key.

**Everything else**: several servers and accounts, profile picture and password, signed-in
devices, API keys with permissions, the notifications inbox, admin storage, users and jobs with
hourly alerts, settings backup and restore, a warning for unsupported server versions, use without
a server, tablet layout, light/dark/black themes, and English, Dutch, French and German.

**Look**: Ctrl Tonal, as on Android: every screen is built from tones of one colour (the phone's
accent colour with "Colour from wallpaper", on by default, otherwise ImmichCtrl's violet), cards as
solid rounded blocks, the floating pill tab bar that blurs the photos scrolling under it, square back buttons with left-aligned titles, the
"ImmichCtrl" wordmark, a big library number on You, switches that tick, "Reduce transparency", and
the system fonts. And a hidden easter egg.

Not possible on Phosh: hiding the app in screenshots and in the app switcher (no such feature
exists for apps there), and the Android battery-saver warning (Linux has no app battery limits).
**Colour from wallpaper**: Phosh offers apps no wallpaper colours (Material You), so ImmichCtrl works
its tones out from the accent colour chosen in the phone's settings (libadwaita's system accent), the
same way Android does from its own colour. **The app
icon** is the Android one on its dark tile: a desktop icon can't switch between the light and dark tile
with the theme, and Phosh has no themed (monochrome) icons. **The Photos title and memories** fold
away once you scroll the timeline instead of scrolling with it (GTK's grid can't scroll a header with
its rows).

## Build

```sh
scripts/make-sysroot.sh                            # once: the phone's libraries (Alpine aarch64)
scripts/build-phone.sh --release --features maps   # cross-build for the phone
PHONE=user@172.16.42.1 scripts/install-phone.sh    # build and install into the phone's ~/.local
cargo run                                          # run on this computer for testing
```

`IMMICHCTRL_TEST=1` runs a separate test instance (its own app ID and keyring items; point
`XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` at a temporary folder too). `IMMICHCTRL_TEST_LOGIN='<server>|<email>|<password>'` signs a test instance in
without typing; `IMMICHCTRL_TAB=library` and `IMMICHCTRL_PAGE=you|settings|backup` open screens (`egg` plays the easter egg in a test instance).
`IMMICHCTRL_TEST_FRAMES=12` scrolls the timeline for 4 s after 12 s and prints the frame times
(`CTRL_BLUR=0` turns the tab bar's blur off, `CTRL_BLUR_RADIUS=20` sets its radius).

License: GPL-3.0-only, like ImmichCtrl.
