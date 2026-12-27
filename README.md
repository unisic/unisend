<p align="center">
  <img src="packaging/linux/icons/hicolor/128x128/apps/dev.gpui.beeper.png" alt="" width="96" height="96">
</p>

<h1 align="center">Unisend</h1>

<p align="center">A privacy-first Matrix chat client for Android and the Linux desktop.</p>

Unisend is written in Rust with [GPUI](https://www.gpui.rs). Android is the main target, and it
runs on the Linux desktop too. It works with any Matrix homeserver and with Beeper accounts, whose
bridges bring WhatsApp, Signal, Messenger, Instagram, Telegram and other networks into one inbox.

<p align="center">
  <img src="docs/screenshots/chat-list.png" alt="Chat list" width="250">
  <img src="docs/screenshots/chat.png" alt="A group chat with a photo, a reply, reactions and a poll" width="250">
  <img src="docs/screenshots/settings.png" alt="Appearance settings: theme, language, chat color, text size" width="250">
</p>

<p align="center">
  <img src="docs/screenshots/desktop.png" alt="Desktop layout: the chat list beside an open chat">
</p>

## Features

### Chats

- Replies, reactions, edits, delete for everyone or only for you, forward to up to 5 chats
- Markdown formatting when you type, mentions, drafts kept per chat
- Polls (create, vote, end), contact cards, disappearing messages where the network allows them
- Read and typing state, hidden from others by default ("Hide reading and typing")
- Archive, pin, mute for a set time, mark as unread, swipe actions on chat rows
- Message requests and invitations to accept, decline or block
- Groups: add and remove members, change the name and picture, where your role allows it
- Search across all chats in a local index on the device
- Note to self, the same chat Beeper keeps
- Messages you send wait in a queue that survives going offline and restarting the app

### Media

- Photos, videos and files, with a caption; drag and drop or paste on desktop
- Location and camera details are removed from photos and videos before they go (JPEG, PNG,
  WebP, GIF, HEIC, AVIF, MP4, MOV, WebM, MKV; any other picture is drawn anew); a video the
  network refuses, or one in a format that cannot be cleaned, can be made into an MP4 on the
  device first (ffmpeg on desktop, the phone's own codecs on Android)
- Full-screen picture viewer with zoom; a video player on Android
- Voice messages: recorded and played in the chat on Android and Linux
- Emoji picker with search, recents and skin tones; a GIF picker in builds with a KLIPY key
- Each chat's media, links and files in its info page
- Sending your location from Android

### Networks

- Sign in to any Matrix homeserver with its OAuth 2.0 service, single sign-on or a password (the
  first screen)
- Sign in to Beeper with an email code
- With a Beeper account: list your chat networks, sign in to them, see when one needs a new
  sign-in
- Messenger: unlock encrypted history with its 6-digit PIN, when the bridge asks for it

### Privacy and security

- End-to-end encryption, and encrypted history unlocked with the account's recovery code
- Device list: verify a device by comparing emoji, sign one out
- App lock with the phone's lock (Android) or an app PIN
- Screen security on Android: blocks screenshots and hides the app in the recent apps list
- On Android the app's data is encrypted with a key held in the Android Keystore
- Incognito keyboard switch on Android (asks the keyboard not to learn from what you type)

### Notifications

- Android: one notification per chat, with reply and mark as read
- Six soft notification sounds of the app's own, or your own audio files, chosen in Settings for
  direct messages, groups and mentions apart, or none (Android and Linux)
- Android keeps its own background connection to the homeserver, with no push service
- Linux desktop notifications with reply, mark as read and mute
- Choose what notifications show: name and message, name only, or neither

### Desktop

- Chat list and chat side by side, chat info in a panel beside them
- Keeps running with the window closed, with a tray icon on Linux that gets a dot while a chat
  waits
- Typing goes straight into the open chat's message field, without clicking it first
- Its own title bar and window controls on Linux, where the compositor allows it

Also: dark, light or system theme, chat colors, a chat wallpaper, text size, English and Polish.

## Privacy

What leaves the device, and who sees it:

- **Your homeserver** sees what any Matrix server sees: your account, the rooms you are in,
  message metadata, your IP address, and the content of unencrypted rooms. Encrypted rooms are
  end-to-end encrypted. Media and avatars are loaded from the homeserver; with media
  auto-download (Settings, Data and storage) it also sees audio and documents fetched before you
  open them.
- **Beeper**, only with a Beeper account: the sign-in at `api.beeper.com`, the homeserver
  `matrix.beeper.com`, and the bridges. A bridge has to read a message to pass it between Matrix and
  the other network, so Beeper's bridges see the content of bridged chats, and the other network
  (WhatsApp, Messenger and so on) sees what it always sees. Signing in to some networks opens that
  network's own login page; on Android and Linux it opens in the app's own browser window, which
  keeps its cookies and storage in memory only and hands them to the bridge, nothing else.
- **Merged chats**: merging chats makes one more room on your homeserver, with only you in it,
  holding its name, a picture taken from one of the chats, and the IDs of the chats it joins. Your
  homeserver (and Beeper, with a Beeper account) sees which chats you merged; the people in them and
  the bridges are not told.
- **KLIPY**, only in builds with a KLIPY key and only when you open the GIF picker: your IP
  address, what you search for, the GIF you send and a random ID made once per app start.
- **The update host**, only when you tap Check now, or once a day if you turn that on. Android
  builds made with `UNISEND_UPDATE_URL` (the released APK, from 0.1.3, asks GitHub) fetch
  `update.json` and its signature; desktop builds read Unisend's release list from GitHub's API,
  with the user agent "Unisend" (the same for every copy, as GitHub requires one), and the release's
  signed checksums. No identifier is sent; GitHub sees your IP address. A download follows only
  your tap on Update.
- **Maps**: a received location opens in your maps app on Android, or on openstreetmap.org in the
  browser on desktop, only when you tap it. The app loads no map tiles itself.
- **A linked site**, when you type a link with link previews on (Settings, Privacy): this device
  reads the page once for its preview, so the site sees your IP address. Those who receive the
  message fetch nothing.
- **GitHub**, only when you tap an emoji font to download (Settings, Emoji, on Android and Linux):
  your IP address and which font.
- **Settings from another device** (Settings, Data and storage): asked through the server, they
  go end-to-end encrypted between two of your verified devices, so your homeserver sees only that
  they exchanged a message, when and how large. Over the local network no server takes part: the
  sending device announces a random key and a port by broadcast to everyone on that network, and
  your account goes over the encrypted channel only after you compare its number on both screens.

There are no Google services, no telemetry, no crash reporting and no push service.

## Status

- Android (the main target) and the Linux desktop are where it is built and tested.
- macOS is in progress: a universal app for macOS 11 and later, which runs on Apple silicon.
  Windows builds, but has never been run.
- A new account: Create an account picks from Matrix servers that open accounts. Those with OAuth sign-in (matrix.org and others), and those that ask only an invite code (reszka.org), make it through the app; the rest, and Beeper, on their own page, then you sign in here.
- Some things bridges cannot carry at all, such as calls and view-once media: see
  [docs/parity-apps.md](docs/parity-apps.md).

## Install

Download the [latest release](https://github.com/unisic/unisend/releases/latest): an APK for
Android, an AppImage for Linux, and zips for macOS and Windows. There is no app store listing. The
`build` workflow (`.github/workflows/build.yml`, run by hand or by a `v*` tag) makes the desktop
files and a debug APK; the release APK is signed outside CI. The app is called Unisend, but the
crate and binary are still named `beeper-gpui`, and the Android app id is `dev.gpui.beeper`.

### Linux

Needs a stable Rust toolchain and the development packages for xcb, xkbcommon (with x11),
fontconfig, freetype, wayland and GStreamer (voice messages; see
[docs/platforms/linux.md](docs/platforms/linux.md)). Then:

    cargo build --release
    packaging/linux/install.sh

This puts the binary in `~/.local/bin` and the launcher and icons in `~/.local/share`; run both
again to update. Or pack it as an AppImage with
`packaging/linux/appimage.sh target/release Unisend-x86_64.AppImage` (needs `appimagetool`); it
uses the system's GTK, WebKitGTK and GStreamer. On Fedora without `libxkbcommon-x11-devel`, see
the linker note in
[docs/platforms/linux.md](docs/platforms/linux.md).

### Android

Needs the Android SDK and NDK, `cargo-ndk` and the `aarch64-linux-android` Rust target. Android 8.0
(API 26) or newer.

    cargo ndk -t arm64-v8a -P 26 -o android/app/src/main/jniLibs build --release --lib
    cd android && ./gradlew assembleDebug
    adb install -r app/build/outputs/apk/debug/app-debug.apk

## Documentation

- [docs/platforms/](docs/platforms/): building for Android, Linux, macOS and Windows, each one's
  status and where its code lives
- [docs/development.md](docs/development.md): tests, environment variables, KLIPY and update
  builds
- [docs/parity.md](docs/parity.md): feature status against Beeper, and how chat state is stored
- [docs/parity-apps.md](docs/parity-apps.md): features compared with Signal, WhatsApp, Instagram and
  Messenger, and what bridges make impossible
- [docs/applock.md](docs/applock.md): how the app lock works
- [docs/data-encryption.md](docs/data-encryption.md): how data is stored on the device, and what
  that protects against
- [docs/design.md](docs/design.md): the design system
- [docs/i18n.md](docs/i18n.md): translations and how to add a string

## Development

Build, test and packaging details are in [docs/development.md](docs/development.md). The app is
Rust; there is some Java under `android/` only where Android accepts nothing else, such as the
Activity, the keyboard connection and the background service.
