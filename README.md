# ImmichCtrl for Linux phones

[![Tests](https://github.com/VoidedKN0X/ImmichCtrl-Linux/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/VoidedKN0X/ImmichCtrl-Linux/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/VoidedKN0X/ImmichCtrl-Linux?label=release)](https://github.com/VoidedKN0X/ImmichCtrl-Linux/releases/latest) [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

A native GTK4/libadwaita version of [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl),
the app for self-hosted [Immich](https://immich.app/) photo servers, for Linux phones
(postmarketOS/Alpine, Phosh). Written in Rust against Immich's REST API, with the
Ctrl Tonal look of the Android app. No Android runtime, no emulation.
Made for Immich 2.x, 3.x and 4.x.

## Screenshots

<p>
  <img src="data/screenshots/1-photos.png" width="200" alt="Your photo timeline">
  <img src="data/screenshots/2-library.png" width="200" alt="Library: favourites, people, places, albums and more">
  <img src="data/screenshots/3-backup.png" width="200" alt="Backup to your Immich server">
</p>

## Features

Everything ImmichCtrl for Android does, on a Linux phone:

**Photos**: the timeline by day or month (opens instantly from its cache, months load as you
scroll, a month bubble while scrolling), pinch for 2 to 7 per row, "On this day" memories played
like stories, slideshows of any album, search or the timeline (timing, shuffle, loop), live
updates from other devices, and this phone's photos that aren't backed up yet.

**Viewer**: zoom (originals when zooming, if you like), videos (smaller on request, when an
Immich 4 server makes them), live photos, swipe; editing (crop,
rotate, mirror; saved on the server and undoable); lossless video trimming saved to Immich or the
phone (begins at the last whole picture before the start, may end a few pictures late); copy text from photos (OCR); faces, and changing who's who; stacks (browse, cover, unstack);
change the date, time and location of one photo or many; details with a mini map and the owner;
share at full size or smaller, without location, or as a link with expiry, password and download
options; similar photos (with smart search on the server).

**Library**: favourites, people (name, hide, merge, one or several;
share them from Immich 3.3 on, recognise faces together with others from 3.2 on), places, map with date and
favourite filters, videos, recently added, archive, locked folder (PIN or fingerprint), shared
links, partners, tags, folders, on this device, trash, duplicates, offline albums (their lists
encrypted on the phone), and albums with search, six sort orders, grid or list, sharing with
people (editors and viewers), comments and likes; pinned albums (Immich 4), an album's photos on the
map (Immich 3), and who added how many to a shared one; memories you keep. Tags go on and off
several photos at once and can be renamed (Immich 3.2), and archiving or moving to the trash can be
undone.

**Search**: smart search, file name, description and text in photos, with filters for people,
place, camera, lens, tags, rating, dates, type, favourites, archived and not in any album.

**Backup**: the folders you choose, no duplicates, files from 32 MB on in parts
that go on where they stopped (Immich 4), 1 to 4 at once, Wi-Fi only, charging only,
videos only on Wi-Fi, skip large videos, only since a date, album sync, edited photos on top of their
first version (off until you turn it on), free up space (only files
the server confirmed it has, outside its trash, and that haven't changed since), also with
the window closed and after a restart; open or share photos with ImmichCtrl to upload them (turn
on Settings → Sharing → Show in “Open with” first, so the phone doesn't pick ImmichCtrl for
every photo by itself).

**Privacy and control**: app lock (PIN and fingerprint through fprintd, lock-again timer),
read-only mode, show maps switch (off until you turn it on: map tiles come from OpenStreetMap), home network address, custom headers and client certificates,
sign in with email and password, OAuth, a passkey (Immich 4, in the browser) or an API key.

**Everything else**: several servers and accounts, profile picture and password, signed-in
devices, API keys with permissions, the notifications inbox, admin storage, users and jobs with
hourly alerts, settings backup and restore, a warning for unsupported server versions, use without
a server, tablet layout, light/dark/black themes, and English, Dutch, French and German.

**Look**: Ctrl Tonal, as on Android: every screen is built from tones of one colour (the phone's
accent colour with "Colour from wallpaper", on by default, otherwise ImmichCtrl's violet), cards as
solid rounded blocks, the floating pill tab bar that blurs the photos scrolling under it, square back buttons with left-aligned titles, the
"ImmichCtrl" wordmark, a big library number on You, switches that tick, "Reduce transparency", and
the system fonts. And a hidden easter egg.

**Short vibrations** when you switch tabs or flip a switch; a firmer one when you hold a photo and
after a wrong PIN. They follow the phone's own feedback setting (feedbackd): on silent nothing
vibrates. The app has no switch of its own for them.

Not possible on Phosh: hiding the app in screenshots and in the app switcher (no such feature
exists for apps there), and the Android battery-saver warning (Linux has no app battery limits).
**Colour from wallpaper**: Phosh offers apps no wallpaper colours (Material You), so ImmichCtrl works
its tones out from the accent colour chosen in the phone's settings (libadwaita's system accent), the
same way Android does from its own colour. **The app
icon** is the Android one on its dark tile: a desktop icon can't switch between the light and dark tile
with the theme, and Phosh has no themed (monochrome) icons. **The Photos title and memories** fold
away once you scroll the timeline instead of scrolling with it (GTK's grid can't scroll a header with
its rows).

## Install on your phone (postmarketOS / Alpine, aarch64)

**With apk (recommended).** Add the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk) to the phone once (three commands, in its README), then:

```sh
sudo apk add immichctrl
```

It installs in `/usr` with everything it needs, and updates with the rest of the system (`sudo apk upgrade`, or GNOME Software's updates).

**Or by hand, from a release:**

Download `ImmichCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/ImmichCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita libshumate gnome-keyring gst-plugins-good
tar xzf ImmichCtrl-Linux-*-aarch64-alpine.tar.gz && cd ImmichCtrl-Linux-*-aarch64-alpine
sh install.sh
```

## Built by GitHub

**Built by GitHub, not on a personal computer.** Releases are built by [GitHub Actions](.github/workflows/ci.yml)
from the code in this repository, natively on aarch64 in Alpine edge, after the tests pass; the job that
builds has no secrets and the job that publishes runs none of the app's code.

**Check a download.** Compare `sha256sum ImmichCtrl-Linux-<version>-aarch64-alpine.tar.gz` with the SHA-256 in
the release notes, and check where it was built with the [GitHub CLI](https://cli.github.com/):
`gh attestation verify ImmichCtrl-Linux-<version>-aarch64-alpine.tar.gz -R VoidedKN0X/ImmichCtrl-Linux --signer-workflow VoidedKN0X/ctrl-apk/.github/workflows/app-release.yml`
(the release workflow is shared by all Ctrl apps and lives in the Ctrl apk repository).

## Privacy

ImmichCtrl talks only to your own Immich server (and OpenStreetMap's tile servers
once you turn maps on: when you open the map, or a photo's details with **Map in photo details** on). Its sign-in is kept in the phone's keyring. The name and server of each account also stand in ImmichCtrl's own folder, which only you can read, so that your offline albums are used again when a sign-in was lost. It has no analytics and writes no log files.

Developers: see [DEVELOPMENT.md](DEVELOPMENT.md).

License: GPL-3.0-only, like ImmichCtrl.

## Security

Found a security problem? Please don't open a public issue: [report it privately](https://github.com/VoidedKN0X/ImmichCtrl-Linux/security/advisories/new). [SECURITY.md](SECURITY.md) says what counts, which versions get fixes and how releases are built and protected.

## Support the project

ImmichCtrl is free and open source. If it's useful to you, you can support development on [GitHub Sponsors](https://github.com/sponsors/VoidedKN0X). Bugs and ideas are welcome in the [issue tracker](https://github.com/VoidedKN0X/ImmichCtrl-Linux/issues). Starring the repo helps too.

## The Ctrl series

Native apps for self-hosted services and everyday tools, all with the same design. Most of them exist for Android and for Linux phones (postmarketOS / Phosh). The Android apps install from their Releases page or the [CtrlF-Droid](https://github.com/VoidedKN0X/CtrlF-Droid) F-Droid repo, the Linux apps with apk from the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk).

| App | What it's for | Android | Linux |
| --- | --- | --- | --- |
| AdCtrl | Control your AdGuard Home DNS server | [AdCtrl](https://github.com/VoidedKN0X/AdCtrl) | [AdCtrl-Linux](https://github.com/VoidedKN0X/AdCtrl-Linux) |
| ArrCtrl | Radarr, Sonarr, Prowlarr, Bazarr, qBittorrent, autobrr and Cleanuparr in one app | [ArrCtrl](https://github.com/VoidedKN0X/ArrCtrl) | [ArrCtrl-Linux](https://github.com/VoidedKN0X/ArrCtrl-Linux) |
| AskCtrl | Chat with Claude, OpenAI and your own AI servers, with your own keys | [AskCtrl](https://github.com/VoidedKN0X/AskCtrl) | [AskCtrl-Linux](https://github.com/VoidedKN0X/AskCtrl-Linux) |
| AuthCtrl | Offline two-factor authenticator with an encrypted vault | [AuthCtrl](https://github.com/VoidedKN0X/AuthCtrl) | [AuthCtrl-Linux](https://github.com/VoidedKN0X/AuthCtrl-Linux) |
| BeamCtrl | TV remote for phones with an IR blaster | [BeamCtrl](https://github.com/VoidedKN0X/BeamCtrl) | – |
| BinCtrl | Waste collection calendar for Belgium, with reminders | [BinCtrl](https://github.com/VoidedKN0X/BinCtrl) | [BinCtrl-Linux](https://github.com/VoidedKN0X/BinCtrl-Linux) |
| CallCtrl | Phone app: dialer, call history and in-call screen | [CallCtrl](https://github.com/VoidedKN0X/CallCtrl) | – |
| CameraCtrl | Private camera with RAW (DNG) on every lens | [CameraCtrl](https://github.com/VoidedKN0X/CameraCtrl) | [CameraCtrl-Linux](https://github.com/VoidedKN0X/CameraCtrl-Linux) |
| ChatCtrl | Matrix chat client for matrix.org and self-hosted Synapse | [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl) | [ChatCtrl-Linux](https://github.com/VoidedKN0X/ChatCtrl-Linux) |
| ClockCtrl | Alarms, timers, stopwatch and world clock | [ClockCtrl](https://github.com/VoidedKN0X/ClockCtrl) | [ClockCtrl-Linux](https://github.com/VoidedKN0X/ClockCtrl-Linux) |
| ContactCtrl | Contacts: browse, edit, import and export | [ContactCtrl](https://github.com/VoidedKN0X/ContactCtrl) | – |
| CordCtrl | Unofficial, native Discord client | [CordCtrl](https://github.com/VoidedKN0X/CordCtrl) | [CordCtrl-Linux](https://github.com/VoidedKN0X/CordCtrl-Linux) |
| CraftyCtrl | Manage Minecraft servers on Crafty Controller | [CraftyCtrl](https://github.com/VoidedKN0X/CraftyCtrl) | [CraftyCtrl-Linux](https://github.com/VoidedKN0X/CraftyCtrl-Linux) |
| DateCtrl | Calendar for the calendars on your phone and your accounts | [DateCtrl](https://github.com/VoidedKN0X/DateCtrl) | [DateCtrl-Linux](https://github.com/VoidedKN0X/DateCtrl-Linux) |
| DiagCtrl | Offline phone tests and reports | [DiagCtrl](https://github.com/VoidedKN0X/DiagCtrl) | – |
| DocCtrl | Private, offline viewer for PDFs, e-books and comics | [DocCtrl](https://github.com/VoidedKN0X/DocCtrl) | [DocCtrl-Linux](https://github.com/VoidedKN0X/DocCtrl-Linux) |
| FilesCtrl | File manager with NFS, SMB, SFTP, FTP and WebDAV | [FilesCtrl](https://github.com/VoidedKN0X/FilesCtrl) | [FilesCtrl-Linux](https://github.com/VoidedKN0X/FilesCtrl-Linux) |
| FluxCtrl | Native Fluxer chat client with voice and video calls | [FluxCtrl](https://github.com/VoidedKN0X/FluxCtrl) | [FluxCtrl-Linux](https://github.com/VoidedKN0X/FluxCtrl-Linux) |
| FrigateCtrl | Watch and review your Frigate NVR cameras | [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl) | [FrigateCtrl-Linux](https://github.com/VoidedKN0X/FrigateCtrl-Linux) |
| GalleryCtrl | Private, offline gallery with an encrypted vault | [GalleryCtrl](https://github.com/VoidedKN0X/GalleryCtrl) | [GalleryCtrl-Linux](https://github.com/VoidedKN0X/GalleryCtrl-Linux) |
| HomeCtrl | Native app for your Home Assistant | [HomeCtrl](https://github.com/VoidedKN0X/HomeCtrl) | [HomeCtrl-Linux](https://github.com/VoidedKN0X/HomeCtrl-Linux) |
| **ImmichCtrl** (this app) | Photos and backup for your Immich server | [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl) | [ImmichCtrl-Linux](https://github.com/VoidedKN0X/ImmichCtrl-Linux) |
| JellyCtrl | Movies, shows, music and Live TV from Jellyfin | [JellyCtrl](https://github.com/VoidedKN0X/JellyCtrl) | [JellyCtrl-Linux](https://github.com/VoidedKN0X/JellyCtrl-Linux) |
| LijnCtrl | Live De Lijn bus and tram departures | [LijnCtrl](https://github.com/VoidedKN0X/LijnCtrl) | [LijnCtrl-Linux](https://github.com/VoidedKN0X/LijnCtrl-Linux) |
| LinkCtrl | Connect your phone and computer (KDE Connect) | [LinkCtrl](https://github.com/VoidedKN0X/LinkCtrl) | [LinkCtrl-Linux](https://github.com/VoidedKN0X/LinkCtrl-Linux) |
| LumenCtrl | Private, offline photo and video editor | [LumenCtrl](https://github.com/VoidedKN0X/LumenCtrl) | [LumenCtrl-Linux](https://github.com/VoidedKN0X/LumenCtrl-Linux) |
| MailCtrl | Email for Gmail and Proton Mail | [MailCtrl](https://github.com/VoidedKN0X/MailCtrl) | [MailCtrl-Linux](https://github.com/VoidedKN0X/MailCtrl-Linux) |
| MapsCtrl | Private, offline maps and navigation | [MapsCtrl](https://github.com/VoidedKN0X/MapsCtrl) | [MapsCtrl-Linux](https://github.com/VoidedKN0X/MapsCtrl-Linux) |
| MemoCtrl | Notes on your Memos server | [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl) | [MemoCtrl-Linux](https://github.com/VoidedKN0X/MemoCtrl-Linux) |
| NaviCtrl | Music player for Navidrome servers | [NaviCtrl](https://github.com/VoidedKN0X/NaviCtrl) | [NaviCtrl-Linux](https://github.com/VoidedKN0X/NaviCtrl-Linux) |
| NtfyCtrl | Shared ntfy push service for the Ctrl apps, with topics and history | – | [NtfyCtrl-Linux](https://github.com/VoidedKN0X/NtfyCtrl-Linux) |
| PaperCtrl | Scan and browse documents on Paperless-ngx | [PaperCtrl](https://github.com/VoidedKN0X/PaperCtrl) | [PaperCtrl-Linux](https://github.com/VoidedKN0X/PaperCtrl-Linux) |
| PrintCtrl | Bambu Lab printers through Bambuddy, and Spoolman spools | [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl) | [PrintCtrl-Linux](https://github.com/VoidedKN0X/PrintCtrl-Linux) |
| ProxCtrl | Manage your Proxmox VE server | [ProxCtrl](https://github.com/VoidedKN0X/ProxCtrl) | [ProxCtrl-Linux](https://github.com/VoidedKN0X/ProxCtrl-Linux) |
| RecorderCtrl | Private, offline voice recorder | [RecorderCtrl](https://github.com/VoidedKN0X/RecorderCtrl) | [RecorderCtrl-Linux](https://github.com/VoidedKN0X/RecorderCtrl-Linux) |
| ReelCtrl | Video and music player for the files on your phone and network streams | [ReelCtrl](https://github.com/VoidedKN0X/ReelCtrl) | [ReelCtrl-Linux](https://github.com/VoidedKN0X/ReelCtrl-Linux) |
| RideCtrl | Offline maintenance, fuel and mod log for your vehicles | [RideCtrl](https://github.com/VoidedKN0X/RideCtrl) | [RideCtrl-Linux](https://github.com/VoidedKN0X/RideCtrl-Linux) |
| SeerrCtrl | Request movies and shows on Seerr / Jellyseerr | [SeerrCtrl](https://github.com/VoidedKN0X/SeerrCtrl) | [SeerrCtrl-Linux](https://github.com/VoidedKN0X/SeerrCtrl-Linux) |
| SendCtrl | Send files and text to nearby devices with LocalSend | [SendCtrl](https://github.com/VoidedKN0X/SendCtrl) | [SendCtrl-Linux](https://github.com/VoidedKN0X/SendCtrl-Linux) |
| ShutterCtrl | Remote control and photo transfer for Canon cameras | [ShutterCtrl](https://github.com/VoidedKN0X/ShutterCtrl) | – |
| SkyCtrl | Weather, air quality, pollen and warnings for your places | [SkyCtrl](https://github.com/VoidedKN0X/SkyCtrl) | [SkyCtrl-Linux](https://github.com/VoidedKN0X/SkyCtrl-Linux) |
| SoundCtrl | JBL headphones and speakers, without the account | [SoundCtrl](https://github.com/VoidedKN0X/SoundCtrl) | – |
| SumCtrl | Offline calculator, unit converter and work tools | [SumCtrl](https://github.com/VoidedKN0X/SumCtrl) | [SumCtrl-Linux](https://github.com/VoidedKN0X/SumCtrl-Linux) |
| SynapseCtrl | Administer your Matrix Synapse server | [SynapseCtrl](https://github.com/VoidedKN0X/SynapseCtrl) | [SynapseCtrl-Linux](https://github.com/VoidedKN0X/SynapseCtrl-Linux) |
| TalkCtrl | Cardo intercom settings, radio and updates | [TalkCtrl](https://github.com/VoidedKN0X/TalkCtrl) | – |
| TapoCtrl | Tapo plugs, bulbs and cameras on your home network | [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl) | [TapoCtrl-Linux](https://github.com/VoidedKN0X/TapoCtrl-Linux) |
| TextCtrl | Private SMS and MMS messaging | [TextCtrl](https://github.com/VoidedKN0X/TextCtrl) | – |
| TrueCtrl | Monitor and manage your TrueNAS server | [TrueCtrl](https://github.com/VoidedKN0X/TrueCtrl) | [TrueCtrl-Linux](https://github.com/VoidedKN0X/TrueCtrl-Linux) |
| TubeCtrl | YouTube without ads, with SponsorBlock, Return YouTube Dislike and DeArrow | [TubeCtrl](https://github.com/VoidedKN0X/TubeCtrl) | [TubeCtrl-Linux](https://github.com/VoidedKN0X/TubeCtrl-Linux) |
| VaultCtrl | Bitwarden and Vaultwarden password manager | [VaultCtrl](https://github.com/VoidedKN0X/VaultCtrl) | [VaultCtrl-Linux](https://github.com/VoidedKN0X/VaultCtrl-Linux) |
| WakeCtrl | Keep the screen awake, per app or while charging | [WakeCtrl](https://github.com/VoidedKN0X/WakeCtrl) | – |
| WrtCtrl | Manage your OpenWrt router | [WrtCtrl](https://github.com/VoidedKN0X/WrtCtrl) | [WrtCtrl-Linux](https://github.com/VoidedKN0X/WrtCtrl-Linux) |

## License

ImmichCtrl for Linux is free software under the GNU General Public License v3 (GPL-3.0-only). See [LICENSE](LICENSE).
