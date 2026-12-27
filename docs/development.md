# Development

How to build, test and package Unisend beyond the short steps in the [README](../README.md).
The crate and binary are named `beeper-gpui`, the Android app id is `dev.gpui.beeper`.

## Platforms

Each platform's build steps, its status and where its code lives:
[Android](platforms/android.md), [Linux](platforms/linux.md), [macOS](platforms/macos.md),
[Windows](platforms/windows.md). iOS has no port yet: see [parity.md](parity.md).

`.github/workflows/build.yml` builds all four on GitHub's runners. It starts on a `v*` tag or by
hand, and neither has happened: every step in it is unverified.

## GIF picker (KLIPY)

The GIF picker appears only when the build has a KLIPY key ("Create API Key" on docs.klipy.com):
`export KLIPY_API_KEY=<your key>` before `cargo ndk` (or `cargo build` on desktop). Picker requests
go straight from the app to KLIPY: KLIPY sees the device's IP address, the search words, the GIF
sent and a random ID made once per app start.

## Updates outside an app store

A build with `UNISEND_UPDATE_URL` (https) checks that address for an `update.json` (`versionCode`,
`versionName`, `url`, `sha256`, `notes`) when the user taps Check now, and once a day only if they turn
on "Check for updates automatically" (off by default). A newer release is downloaded only after the user taps Update, checked against
its SHA-256 and handed to Android's installer, which refuses one signed with another key. The
request is a plain GET without a user agent, cookie or identifier: the host (and, for GitHub, the
download servers it redirects to) sees the phone's IP address, the time and the URL. Without the
variable, Settings has no Updates section: a Google Play build leaves it out, since Play updates
the app. `scripts/release.sh` builds a release signed with a key
from the environment, writes `update.json` and signs it with minisign as `update.json.minisig`,
which must be served beside it: the app refuses a manifest without a valid signature. A GitHub
release can serve both at the stable
`https://github.com/<owner>/<repo>/releases/latest/download/update.json`, any static host works.

Desktop builds (not the `UNISEND_DEV` one) read the GitHub releases of `unisic/unisend` instead
(`UNISEND_UPDATE_FEED` names another list, https or http to this machine), with the user agent
"Unisend". A release counts for a platform only with its file (`Unisend-<version>-x86_64.AppImage`,
`-windows-x64.zip`, `-macos-universal.zip`; the version comes from this name), `SHA256SUMS` and
`SHA256SUMS.minisig`; prereleases count when the user turns on "Include test versions". The file is
checked against the signed list, and against GitHub's own `digest` where it has one, then put in
place (`src/backend/update/desktop.rs`): an AppImage is replaced by one rename, a plain binary
(`install.sh`'s `~/.local/bin`, the Windows zip's folder) gets the binaries out of the downloaded
AppImage or zip renamed over it, a macOS bundle is swapped for the new one. A copy in a folder the
user cannot write says to update it the way it was installed. The new version starts when the
user taps Restart. Once all of a release's jobs have uploaded, `scripts/sign-release.sh <tag>`
writes, signs and uploads `SHA256SUMS`.

The key: `feed::KEY` in `src/backend/update/feed.rs` is the public half (Ed25519 minisign; minisign
2 needs `-E` to make one, its default kind is not read by the app); the secret half lives outside
the repository, by default `~/.config/unisend/minisign.key`, read by both scripts
(`UNISEND_MINISIGN_KEY` names another). Losing it, or changing `feed::KEY`, cuts every installed
copy off from its updates. A test build may bake another public key with `UNISEND_UPDATE_KEY`.

## Tests

`cargo test --lib` needs no server: the unit tests beside the code,
the translation check among them ([i18n.md](i18n.md)). It builds for the host, so it covers no
other platform's `cfg` blocks. The tests below are `#[ignore]`d because they need a homeserver.

`src/backend/tests.rs` runs login, sync, E2EE send/decrypt and key recovery
(wrong key, malformed key, history and previews decrypted from the key backup)
against a local Synapse with JWT login enabled:

    MATRIX_TEST_HS=http://127.0.0.1:8008 MATRIX_TEST_JWT_SECRET=... \
      cargo test --lib login_sync -- --ignored

`password_login_restore_sign_out` signs in with a password (wrong password,
http refused, unknown server, restore after restart, sign out); it creates its
user through Synapse's shared-secret registration:

    MATRIX_TEST_HS=http://127.0.0.1:8008 MATRIX_TEST_REGISTRATION_SECRET=... \
      cargo test --lib password_login -- --ignored

`gui_fixture` seeds the same server for manual GUI runs: encrypted chats with a
key backup, a room avatar, a bridged room. It reads `avatar.png` from
`GUI_FIXTURE_DIR` and writes `session.json` (a new device) and `recovery-key`
there:

    GUI_FIXTURE_DIR=/tmp/fixture MATRIX_TEST_HS=... MATRIX_TEST_JWT_SECRET=... \
      cargo test --lib gui_fixture -- --ignored

## Environment variables

Debug desktop builds read `BEEPER_GPUI_HOMESERVER` to point at such a server,
and `BEEPER_GPUI_API` and `BEEPER_GPUI_BRIDGES` to point the account API and the
bridge login API at stand-ins; `BEEPER_GPUI_DATA_DIR` picks the data directory
(with a pre-seeded `session.json`, and `settings.json` for the theme). Debug desktop builds also
stand in for two Android screens: `BEEPER_GPUI_SHARE` (file paths, one per line) and
`BEEPER_GPUI_SHARE_TEXT` open the "Send to" screen as a share from another app would, and
`BEEPER_GPUI_GALLERY` (a directory) shows the attach sheet's photo grid, with
`BEEPER_GPUI_GALLERY_ACCESS` (`none`, `partial`) for its states without full access.
