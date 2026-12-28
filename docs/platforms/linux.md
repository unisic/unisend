# Linux

Status: built and tested. The notes and patches here come from Fedora with KDE Plasma on Wayland;
X11 is compiled in too.

## Build, run, install

    cargo run                     # debug, against the real account in ~/.local/share/beeper-gpui
    cargo build --release
    packaging/linux/install.sh    # binary to ~/.local/bin, launcher and icons to ~/.local/share
    packaging/linux/appimage.sh target/release Unisend-x86_64.AppImage   # or one AppImage, system libraries outside it

A test install takes `cargo build --profile fast` and `packaging/linux/install.sh
target/fast/beeper-gpui`: as optimized, but without LTO and incremental, so after a change only
the app's own crate compiles again, in parallel (`Cargo.toml` says how). Shipped builds use
`--release`.

A release's AppImage carries update information (`gh-releases-zsync`, set in
`.github/workflows/build.yml`) and is published with its `.zsync`, so AppImageUpdate and Gear Lever
update it from the newest GitHub release. The app itself also updates in place: the AppImage, or the
binaries `install.sh` put in `~/.local/bin`, out of the newest signed release (Settings > Updates;
`docs/development.md` says how).

Needs a stable Rust toolchain and the development packages for xcb, xkbcommon (with x11),
fontconfig, freetype, wayland and GStreamer (voice messages, below). A second copy on the same
data directory hands over to the first and ends (`src/instance.rs`): run a test copy with
`BEEPER_GPUI_DATA_DIR` set ([development.md](../development.md)), or build the developer copy.

The developer copy: `UNISEND_DEV=1` on `cargo build` (or `cargo run`) and on `install.sh` makes
"Unisend Dev", app id `dev.gpui.beeper.dev`, with a gray icon (`packaging/linux/icons-dev`), its own
launcher, `~/.local/bin/beeper-gpui-dev` and data in `~/.local/share/beeper-gpui-dev`. It runs
beside the installed Unisend with its own sign-in. Both share `~/.local/bin/beeper-gpui-weblogin`.

    UNISEND_DEV=1 cargo build --profile fast
    UNISEND_DEV=1 packaging/linux/install.sh target/fast/beeper-gpui

Fedora without `libxkbcommon-x11-devel`: the linker needs the unversioned `libxkbcommon-x11.so`.
Without root:

    mkdir -p target/linkshim
    ln -sf /usr/lib64/libxkbcommon-x11.so.0 target/linkshim/libxkbcommon-x11.so
    RUSTFLAGS="-L $PWD/target/linkshim" cargo run --release

## Voice messages (GStreamer)

Voice messages play and record inside the chat through the system's GStreamer (`gstreamer`
crate, src/ui/voice/linux.rs). Building needs its development package (`gstreamer1-devel` on
Fedora, `libgstreamer1.0-dev` on Debian and Ubuntu). Without it, as on a machine with no root, point
the build at the runtime library instead of its pkg-config file:

    ln -sf /usr/lib64/libgstreamer-1.0.so.0 target/linkshim/libgstreamer-1.0.so
    export SYSTEM_DEPS_GSTREAMER_1_0_NO_PKG_CONFIG=1 SYSTEM_DEPS_GSTREAMER_1_0_LIB=gstreamer-1.0
    RUSTFLAGS="-L $PWD/target/linkshim" cargo build

The binary then needs `libgstreamer-1.0.so.0` to start, from the distribution's `gstreamer1`
(Fedora) or `libgstreamer1.0-0` (Debian, Ubuntu) package; without it the app does not start at all.
Playing and recording also need the base and good plugins (`playbin`, `scaletempo`, `opusenc`,
`oggmux`, `autoaudiosrc`, `autoaudiosink`); when one is missing, or a file has no decoder, audio
opens in the system's player and there is no microphone button, as on Windows and macOS.

What it records is what Android records: Ogg Opus, mono, 48 kHz, 24 kbit/s, sent as an MSC3245
voice message. Recordings wait in
`~/.cache/beeper-gpui/voice` (mode 700) and are deleted once sent, thrown away, on leaving the chat,
on closing the window and on quitting; one left by a crash goes when the next recording starts, if
a day old. Nothing leaves the device but the sent message. The sound server (PipeWire or
PulseAudio) picks the microphone and the speakers, and lists the app as Unisend
(`glib::set_application_name`).

A downloaded voice message or audio file is decoded once more, off the voice thread, for its peaks:
they draw the waveform when the event has none (Signal, Messenger and Instagram send none), and
set a gain that brings its loudest sample to 0.9, at most 12 dB up, applied by `playbin`'s soft
volume so the mixer's slider stays where the user left it. Playback goes out as stereo: a mono
stream can reach PipeWire's stereo outputs attenuated by its channel mixer.

Cost, measured with `gst-launch-1.0` on the same pipelines: GStreamer loads at startup on the
voice thread (about 8 MB). One player and one recorder at a time: a player about 8 MB and five
threads (streaming and the sound server's), a recorder about 3 MB and three, all stopped with it;
GLib's thread pool keeps an idle one for a while. Decoding or encoding a voice note takes under 1%
of one core. The peaks pass decodes at full speed and gives up after 10 s; it keeps at most 2048
peaks (8 KB), and the app keeps the bars and gain of the last 64 messages (under 4 KB).

## Videos (GStreamer)

A video plays in the app's own player over the window (src/ui/video/linux.rs): `playbin` decodes,
`videoconvert`, `videoflip` (turns an upright phone video by its orientation tag), `videoscale` and
`appsink` hand each frame over as BGRA, and the newest is drawn as a picture. Play and pause (click,
Space or K), seek on the bar, Left and Right skip 5 s, a double click or F goes full screen, the speed button steps
through 1x, 1.5x and 2x (`scaletempo` keeps the pitch, as in voice notes; every seek carries the
rate, which a plain seek would reset), M or the speaker mutes, Esc leaves full screen or closes, as does the X. Save (to Downloads) and Copy
video (the file onto the clipboard as `text/uri-list` and `x-special/gnome-copied-files`, so a file
manager or a chat pastes the video) sit in the bar and under the right button. A bridged GIF
loops without sound and has no speed button. A video GStreamer cannot decode (a codec its plugins lack) closes
the player and opens in the system's app, as before.

NVIDIA's AV1 decoder (`nvav1dec`, GStreamer 1.28) is set aside for the app's own pipelines: it
stamps frames at the stream's nominal rate, so a variable-rate screen recording played too fast.
AV1 then decodes on the CPU (`dav1ddec`); NVIDIA's H.264 and VP9 decoders, tested the same way, keep the file's
times and stay. A sent video's thumbnail is its first frame, read by the same `playbin` paused.

Cost while open: one decoded frame waiting (8 MB at 1080p) and one on the screen as a texture, each
replaced by the next frame, so 30 frames a second copy and upload 30 of them; the decoder's own
threads and buffers on top. A timer looks for a new frame every 8 ms, which only reads a lock. All
of it stops and goes with the player.

## Signing in to a network in a browser (WebKitGTK)

Networks whose bridge signs in with cookies (Messenger, Instagram and others) open their login page
in a window of the app's own, as Android does: `web_login` in `src/lib.rs` starts
`beeper-gpui-weblogin` (`weblogin/`, a program of its own) from the app's directory with the
request on stdin, and that process shows a WebKitGTK 4.1 view in a GTK 3 window, so GTK's main loop
never meets GPUI's. It closes once the address matches the bridge's pattern and every required cookie, local storage key or script result has a
value, and prints them as one JSON line; closed early, it prints nothing and the step waits for a
paste. The profile is ephemeral: cookies, storage and cache live in that process's memory and end
with it. Location, camera, microphone and notification requests are refused; windows a page opens
load in the same view. When the window cannot open (no helper, no WebKitGTK, no display), the page
opens in the system's browser and the user pastes, as on Windows and macOS.

Building needs WebKitGTK 4.1, 2.40 or later, and GTK 3 development files (`webkit2gtk4.1-devel`
and `gtk3-devel` on Fedora, `libwebkit2gtk-4.1-dev` and `libgtk-3-dev` on Debian and Ubuntu).
Only the helper links them and needs `libwebkit2gtk-4.1.so.0`, from `webkit2gtk4.1` (Fedora) or
`libwebkit2gtk-4.1-0` (Debian, Ubuntu); the app starts without it. `packaging/linux/install.sh`
installs the helper beside the app when it was built.

Cost: the app loads no WebKitGTK or GTK. The browser runs only while the window is open, as three
processes (the helper, WebKit's web and network processes): about 300 MB PSS together on a test
page in the GUI sandbox, debug build with software rendering. While open it reads local storage and the script's result every 500 ms, and the
cookie jar after each probe once the address matches. Nothing is written to disk.

## Where things live

| Need | Place |
|---|---|
| Title bar and window buttons drawn by the app | `src/ui/frame.rs`; a compositor that insists on its own title bar wins |
| Tray icon (an accent dot while a chat waits), running on with the window closed | `src/desktop/tray.rs` (StatusNotifierItem over zbus), `src/desktop.rs` |
| The count of waiting chats on the launcher in the task manager or dock | `launcher` in `src/desktop/tray.rs`: the Unity launcher signal, read by KDE Plasma and Dash to Dock; it names `dev.gpui.beeper.desktop`, so a copy without that file installed (an AppImage left as it is) shows no count |
| Notifications with reply, mark as read, mute | `src/notify/linux.rs` (`org.freedesktop.Notifications`; the reply box is KDE's) |
| One copy per data directory, raise on a second launch | `src/instance.rs` |
| A video a network refuses, made into an MP4 when the user agrees: the system's `ffmpeg` on `PATH`, optional (without it the offer is not made) | `src/backend/mp4.rs` |
| Signing in to a network in a browser window | `src/weblogin.rs`, started by `web_login` in `src/lib.rs` |
| Launcher and icons | `packaging/linux/`; the window's `app_id` in `src/lib.rs` must stay the `.desktop` file's name, or the shell finds no launcher. The window also carries its own icon (`desktop::tray::window_icon`, through xdg-toplevel-icon), so the window switcher and the taskbar show it when an AppImage manager renamed the launcher |
| Fixes to GPUI's Wayland layer (raise from a notification, pasting files, copying a picture) | the `unisic/gpui` fork, `crates/gpui_platform_linux` |

The store and files are plain on disk: no key store is wired on desktop
([data-encryption.md](../data-encryption.md)). App lock is the app PIN only
([applock.md](../applock.md)).
