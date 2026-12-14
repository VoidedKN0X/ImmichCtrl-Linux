# Developing ImmichCtrl for Linux

## Build

```sh
scripts/make-sysroot.sh                            # once: the phone's libraries (Alpine aarch64)
scripts/build-phone.sh --release --features maps   # cross-build for the phone
PHONE=user@172.16.42.1 scripts/install-phone.sh    # build and install into the phone's ~/.local
cargo run                                          # run on this computer for testing
```

## Test builds

Test and measuring hooks exist only in builds with the `testhooks` feature (off by default, never
used by `scripts/make-release.sh` or `scripts/install-phone.sh`):
`scripts/build-phone.sh --features maps,testhooks`.

`IMMICHCTRL_TEST=1` runs a separate test instance (its own app ID and keyring items; point
`XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` at a temporary folder too). `IMMICHCTRL_TEST_LOGIN='<server>|<email>|<password>'` signs a test instance in
without typing; `IMMICHCTRL_TAB=library` and `IMMICHCTRL_PAGE=you|settings|backup` open screens (`egg` plays the easter egg in a test instance).
`IMMICHCTRL_TEST_FRAMES=12` scrolls the timeline for 4 s after 12 s and prints the frame times
(`CTRL_BLUR=0` turns the tab bar's blur off, `CTRL_BLUR_RADIUS=<dp>` sets its radius).

Logging is quiet by default (warnings and errors only); `RUST_LOG=immichctrl=debug` shows more.


