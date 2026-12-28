//! Beeper client: Matrix (matrix-sdk) against Beeper's homeserver, UI in GPUI.
//! Desktop enters through `run_desktop`, Android through `android_main`.

// The matrix-sdk futures nested in the command handler exceed the default layout query depth.
#![recursion_limit = "256"]

mod accounts;
mod applock;
mod backend;
mod beeper;
mod bridges;
#[cfg(not(target_os = "android"))]
mod desktop;
mod emoji;
mod i18n;
mod ime;
#[cfg(not(target_os = "android"))]
mod instance;
#[cfg(not(target_os = "android"))]
mod notify;
mod quiet;
mod share;
mod tones;
mod ui;
mod vault;
mod vcard;
#[cfg(target_os = "linux")]
pub mod weblogin;

use std::path::PathBuf;

use component::Theme;
use gpui::*;
use crate::i18n::t;

// Icons beyond the 101 the component library embeds; each costs its SVG, about 400 bytes.
assets::icon_assets!(
    ExtraIcons,
    [
        Archive,
        ArchiveRestore,
        ArrowUp,
        AtSign,
        Ban,
        BellOff,
        Camera,
        ChartBar,
        ChevronsDown,
        ClipboardPaste,
        Download,
        ExternalLink,
        Forward,
        Image,
        Link,
        ListChecks,
        ListFilter,
        Lock,
        LockOpen,
        MonitorSmartphone,
        NotebookPen,
        Shield,
        MapPin,
        Mail,
        MailOpen,
        MessageCircle,
        Mic,
        Music,
        Paperclip,
        Pencil,
        Pin,
        PinOff,
        Reply,
        RotateCw,
        SendHorizontal,
        Share2,
        StickyNote,
        UserPen,
        Square,
        Sticker,
        Timer,
        Trash,
        Unlink,
        Video,
        Waypoints,
        X,
        Clock,
        FaceSlightlySmiling,
        Hand,
        PawPrint,
        Pizza,
        Plane,
        Trophy,
        Lightbulb,
        Hash,
        Flag,
        LogOut,
        Users,
        UserPlus,
        UserMinus,
        UserCheck,
        CheckCheck,
        Palette,
        Moon,
        Circle,
        CircleCheck,
        CircleAlert,
        Merge,
        Crop,
        Type,
        TextCursor,
        Droplets,
        Undo2,
        Scissors,
        Volume2,
        VolumeX
    ]
);

/// Chat networks' marks (assets/networks/README.md): the slug, the network names that take it
/// (lowercase), the brand color (0: the text color, for a black mark) and the SVG, about 1 KB each.
pub(crate) const NETWORK_MARKS: [(&str, &[&str], u32, &[u8]); 12] = [
    ("whatsapp", &["whatsapp"], 0x25D366, include_bytes!("../assets/networks/whatsapp.svg")),
    ("signal", &["signal"], 0x3B45FD, include_bytes!("../assets/networks/signal.svg")),
    ("telegram", &["telegram"], 0x26A5E4, include_bytes!("../assets/networks/telegram.svg")),
    ("messenger", &["messenger", "facebook messenger", "facebook"], 0x0866FF, include_bytes!("../assets/networks/messenger.svg")),
    ("instagram", &["instagram"], 0xFF0069, include_bytes!("../assets/networks/instagram.svg")),
    ("discord", &["discord"], 0x5865F2, include_bytes!("../assets/networks/discord.svg")),
    ("x", &["x", "twitter"], 0x000000, include_bytes!("../assets/networks/x.svg")),
    ("googlemessages", &["google messages"], 0x1A73E8, include_bytes!("../assets/networks/googlemessages.svg")),
    ("imessage", &["imessage"], 0x34DA50, include_bytes!("../assets/networks/imessage.svg")),
    ("googlechat", &["google chat"], 0x34A853, include_bytes!("../assets/networks/googlechat.svg")),
    ("bluesky", &["bluesky"], 0x1185FE, include_bytes!("../assets/networks/bluesky.svg")),
    ("line", &["line"], 0x00C300, include_bytes!("../assets/networks/line.svg")),
];

/// The asset path and brand color of a network's mark, by the name a chat row has for it.
pub(crate) fn network_mark(name: &str) -> Option<(SharedString, u32)> {
    let name = name.to_lowercase();
    NETWORK_MARKS.iter().find(|(_, names, ..)| names.contains(&name.as_str())).map(|(slug, _, color, _)| (format!("networks/{slug}.svg").into(), *color))
}

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some((.., svg)) = path.strip_prefix("networks/").and_then(|file| NETWORK_MARKS.iter().find(|(slug, ..)| file.strip_suffix(".svg") == Some(slug))) {
            return Ok(Some(std::borrow::Cow::Borrowed(svg)));
        }
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        Ok(paths)
    }
}

fn open(cx: &mut App, dir: PathBuf, window_bounds: Option<WindowBounds>) {
    component::init(cx);
    ui::motion::follow_system(cx);
    let mut settings = Settings::load(&dir);
    let system_reduce_motion = cx.reduce_motion();
    if settings.reduce_motion {
        cx.set_reduce_motion(true);
    }
    settings.notify_shows.apply();
    #[cfg(not(target_os = "android"))]
    notify::show_earlier(settings.notify_earlier);
    #[cfg(not(target_os = "android"))]
    notify::quiet_busy(settings.notify_cooldown);
    settings.sounds.apply();
    quiet::apply(&settings.chat_notify, &settings.profiles);
    apply_language(&mut settings, &dir);
    let own = emoji::apply(&mut settings, &dir, cx);
    if !own {
        emoji::use_bundled(&dir, cx);
    }
    fonts(cx);
    cx.set_global(settings.theme);
    cx.set_global(settings.chat_color);
    sync_theme(None, cx);
    let mut backends = vec![(0, backend::start(dir.clone()))];
    for slot in accounts::added(&dir) {
        let at = accounts::dir(&dir, slot);
        if vault::signed_in(&at) {
            backends.push((slot, backend::start(at)));
        } else if let Err(e) = std::fs::remove_dir_all(&at) {
            // Left by a sign-in given up or a sign-out cut short.
            log::warn!("unused account folder: {e}");
        }
    }
    let accounts = ui::accounts::Accounts::new(backends, settings.account, &dir);
    #[cfg(not(target_os = "android"))]
    desktop::keep_running(settings.stay_connected);
    let open = crate::open_window(window_options(window_bounds), cx, move |window, cx| cx.new(|cx| ui::BeeperApp::new(accounts, dir, settings, system_reduce_motion, window, cx)));
    cx.spawn(async move |cx| {
        let (window, app) = open.await.expect("open main window");
        #[cfg(not(target_os = "android"))]
        cx.update(|cx| {
            notify::attach(window, app.downgrade(), cx);
            desktop::keep(window, app, cx);
        });
        #[cfg(target_os = "android")]
        let _ = (window, app, cx);
    })
    .detach();
    cx.activate(true);
}

/// The developer build (UNISEND_DEV=1 at compile time) is a separate app beside the installed one:
/// its own name, gray icon (packaging/linux/icons-dev), launcher, data directory and instance.
pub(crate) const APP_NAME: &str = if backend::update::DEV { "Unisend Dev" } else { "Unisend" };
/// The Wayland app id, notification app and launcher name.
pub(crate) const APP_ID: &str = if backend::update::DEV { "dev.gpui.beeper.dev" } else { "dev.gpui.beeper" };
/// The folder under the platform's data and cache directories; Android's app id keeps them apart.
#[cfg(not(target_os = "android"))]
pub(crate) const DATA_NAME: &str = if backend::update::DEV { "beeper-gpui-dev" } else { "beeper-gpui" };

/// Opens a window whose root is the components' `Root` around `build`'s view; the task gives
/// both once the platform has made the window.
fn open_window<V: Render>(options: WindowOptions, cx: &mut App, build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static) -> Task<Result<(AnyWindowHandle, Entity<V>)>> {
    let built = std::rc::Rc::new(std::cell::Cell::new(None));
    let slot = built.clone();
    let window = cx.open_window(options, move |window, cx| {
        let view = build(window, cx);
        slot.set(Some(view.clone()));
        cx.new(|cx| base::Root::new(view, window, cx))
    });
    cx.spawn(async move |_| {
        let window = window.await?;
        Ok((window.into(), built.take().expect("open_window ran its build closure")))
    })
}

fn window_options(window_bounds: Option<WindowBounds>) -> WindowOptions {
    WindowOptions {
        window_bounds,
        titlebar: Some(TitlebarOptions { title: Some(APP_NAME.into()), ..Default::default() }),
        // Wayland app id; matches the launcher packaging/linux/install.sh writes, so the shell finds the icon.
        app_id: Some(APP_ID.into()),
        // The app draws its own title bar (`ui/frame.rs`); a compositor that insists on drawing one wins.
        #[cfg(target_os = "linux")]
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

/// Takes the language Android 13 and later keep for the app (Settings, Apps, Unisend, Language)
/// into `settings`, so the two never disagree, and applies it. True when the interface language changed.
pub(crate) fn apply_language(settings: &mut Settings, dir: &std::path::Path) -> bool {
    let before = i18n::polish();
    if let Some((app, system_polish)) = platform_language() {
        i18n::set_system(system_polish);
        if let Some(app) = app.filter(|app| *app != settings.language) {
            settings.language = app;
            settings.save(dir);
        }
    }
    i18n::set(settings.language);
    i18n::polish() != before
}

/// Android: the app's language (`None` before 13, which keeps none) and whether the phone's is Polish.
fn platform_language() -> Option<(Option<i18n::LanguageChoice>, bool)> {
    #[cfg(target_os = "android")]
    {
        android_lang::read()
            .map(|(app, system)| (app.as_deref().map(i18n::from_tag), system == "pl"))
            .inspect_err(|e| log::warn!("app language: {e}"))
            .ok()
    }
    #[cfg(not(target_os = "android"))]
    None
}

/// Android 13 and later: keeps the choice as the app's language, so the texts Android draws for the
/// app (notifications, the lock prompt, the player) follow it and the system settings show it.
pub(crate) fn set_platform_language(choice: i18n::LanguageChoice) {
    #[cfg(target_os = "android")]
    if let Err(e) = android_lang::set(i18n::tag(choice)) {
        log::warn!("app language: {e}");
    }
    #[cfg(not(target_os = "android"))]
    let _ = choice;
}

/// Follows the chosen or the system's light or dark mode and puts the app's colors over the library's.
pub(crate) fn sync_theme(window: Option<&mut Window>, cx: &mut App) {
    use component::ThemeMode;
    match cx.try_global::<ThemeChoice>().copied().unwrap_or_default() {
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, window, cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, window, cx),
        // gpui-mobile answers Dark for the app and Light for a window until the first configuration
        // change, so Android's night mode is asked for directly.
        #[cfg(target_os = "android")]
        ThemeChoice::System => {
            let night = gpui_platform_android::android::jni::query_night_mode_via_jni();
            Theme::change(if night { ThemeMode::Dark } else { ThemeMode::Light }, window, cx)
        }
        #[cfg(not(target_os = "android"))]
        ThemeChoice::System => Theme::sync_system_appearance(window, cx),
    }
    apply_palette(cx);
}

/// Dark unless the user chooses otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum ThemeChoice {
    #[default]
    Dark,
    Light,
    System,
}

impl Global for ThemeChoice {}

/// The color of the user's own bubbles: Beeper's nine, or the Night design's `raised` gray.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum ChatColor {
    #[default]
    Default,
    Blue,
    Indigo,
    Purple,
    Pink,
    Red,
    Orange,
    Green,
    Teal,
    Slate,
}

impl Global for ChatColor {}

impl ChatColor {
    pub const ALL: [Self; 10] = [
        Self::Default,
        Self::Blue,
        Self::Indigo,
        Self::Purple,
        Self::Pink,
        Self::Red,
        Self::Orange,
        Self::Green,
        Self::Teal,
        Self::Slate,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => t!("Default"),
            Self::Blue => t!("Blue"),
            Self::Indigo => t!("Indigo"),
            Self::Purple => t!("Purple"),
            Self::Pink => t!("Pink"),
            Self::Red => t!("Red"),
            Self::Orange => t!("Orange"),
            Self::Green => t!("Green"),
            Self::Teal => t!("Teal"),
            Self::Slate => t!("Slate"),
        }
    }

    /// Beeper's swatch, the same in both modes; `None` for the design's own gray. Blue is Beeper's
    /// #3478F6 darkened a little: neither white nor dark text reaches 4.5:1 on the original.
    pub fn fill(self) -> Option<u32> {
        Some(match self {
            Self::Default => return None,
            Self::Blue => 0x2e6ef0,
            Self::Indigo => 0x4f5bd5,
            Self::Purple => 0x734ef3,
            Self::Pink => 0xc2185b,
            Self::Red => 0xd32f2f,
            Self::Orange => 0xe8710a,
            Self::Green => 0x2e7d32,
            Self::Teal => 0x00838f,
            Self::Slate => 0x37474f,
        })
    }
}

/// WCAG relative luminance of an sRGB color.
fn luminance(hex: u32) -> f32 {
    let lin = |shift: u32| {
        let c = ((hex >> shift) & 0xff) as f32 / 255.;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(16) + 0.7152 * lin(8) + 0.0722 * lin(0)
}

/// WCAG contrast ratio of two sRGB colors.
fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `fill` blended toward white on a dark ground, or black on a light one, until it reaches `ratio` on it.
fn lift(fill: u32, ground: u32, ratio: f32) -> u32 {
    let toward = if luminance(ground) < 0.5 { 0xff } else { 0x00 };
    let mix = |t: u32| (0..3).map(|i| i * 8).fold(0, |acc, s| {
        let c = (fill >> s) & 0xff;
        acc | (((c * (20 - t) + toward * t) / 20) << s)
    });
    (0..=20).map(mix).find(|&c| contrast(c, ground) >= ratio).unwrap_or(toward * 0x010101)
}

/// The text on a bubble of this fill: white, or Beeper's near-black where that reads better.
fn ink_on(fill: u32) -> u32 {
    const WHITE: u32 = 0xffffff;
    const DARK: u32 = 0x1a1a1a;
    if contrast(fill, WHITE) >= contrast(fill, DARK) { WHITE } else { DARK }
}

/// What the settings page changes, kept in `settings.json` in the data directory.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Settings {
    #[serde(default)]
    pub theme: ThemeChoice,
    /// Interface language; `System` follows the device.
    #[serde(default)]
    pub language: i18n::LanguageChoice,
    /// Read receipts stay private: others do not see what has been read.
    #[serde(default = "Settings::private_by_default")]
    pub incognito: bool,
    /// Own bubbles' color, kept on this device like the rest.
    /// Stored under its first, British name, which settings files already hold.
    #[serde(default, rename = "chat_colour")]
    pub chat_color: ChatColor,
    /// Family name of the user's own emoji font, kept as `emoji::FILE`; `None` for the system's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_font: Option<String>,
    #[serde(default)]
    pub lock: applock::LockSettings,
    /// Text size step, for messages and the rest of the interface.
    #[serde(default)]
    pub text_size: ui::appearance::TextSize,
    /// What is drawn behind the messages, for all chats.
    #[serde(default)]
    pub wallpaper: ui::appearance::Wallpaper,
    /// Percent of black over a photo wallpaper.
    #[serde(default = "ui::appearance::default_dim")]
    pub wallpaper_dim: u8,
    /// Android: a foreground service keeps the connection while the app is closed.
    #[serde(default = "Settings::private_by_default")]
    pub stay_connected: bool,
    /// What a chat row swiped right to left does.
    #[serde(default = "ui::rowswipe::SwipeAction::left_default")]
    pub swipe_left: ui::rowswipe::SwipeAction,
    /// What a chat row swiped left to right does.
    #[serde(default = "ui::rowswipe::SwipeAction::right_default")]
    pub swipe_right: ui::rowswipe::SwipeAction,
    /// Android: text fields ask the keyboard not to learn from what is typed. Secrets always do.
    #[serde(default = "Settings::private_by_default")]
    pub incognito_keyboard: bool,
    /// Links the user sends go with a preview of their page, made on this device.
    #[serde(default = "Settings::on")]
    pub link_previews: bool,
    /// Whether other people see the user's typing, separately from read receipts.
    #[serde(default = "Settings::on")]
    pub send_typing: bool,
    /// Whether Enter sends a message; Shift+Enter always inserts a newline.
    #[serde(default = "Settings::on")]
    pub enter_sends: bool,
    /// Forces reduced motion, independently of the system preference.
    #[serde(default)]
    pub reduce_motion: bool,
    /// Whether messages made only of emoji use large type.
    #[serde(default = "Settings::on")]
    pub large_emoji: bool,
    /// How the delivery of the user's own messages is shown.
    #[serde(default)]
    pub receipts: ui::receipt::ReceiptStyle,
    /// Whether others' messages show the user's reading always or after a tap.
    #[serde(default)]
    pub incoming: ui::receipt::IncomingStatus,
    /// When each chat muted for a time is unmuted, in ms since the epoch; Matrix keeps no end.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub mute_until: std::collections::BTreeMap<matrix_sdk::ruma::OwnedRoomId, u64>,
    /// The same for the accounts added after the first, by their slot.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub mute_until_added: std::collections::BTreeMap<usize, std::collections::BTreeMap<matrix_sdk::ruma::OwnedRoomId, u64>>,
    /// The account the window showed last, by slot.
    #[serde(default)]
    pub account: usize,
    /// The accounts, by slot, whose chats share one list while one of them is shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_inbox: Vec<usize>,
    /// What a message's notification shows.
    #[serde(default)]
    pub notify_shows: NotifyShows,
    /// Whether a desktop notification shows a chat's earlier messages under the newest.
    #[serde(default)]
    pub notify_earlier: bool,
    /// Whether a desktop chat that keeps getting messages sounds only once, then again after five
    /// minutes without one.
    #[serde(default = "Settings::private_by_default")]
    pub notify_cooldown: bool,
    /// The sound each kind of chat's notification plays.
    #[serde(default)]
    pub sounds: tones::Sounds,
    /// The chip over the chat list chosen last, kept across restarts.
    #[serde(default)]
    pub folder: ui::folders::Pick,
    /// The user's own chat folders, kept on this device only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<ui::folders::Folder>,
    /// Built-in chips the user switched off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders_hidden: Vec<ui::folders::Builtin>,
    /// The reaction bar's six, in order; empty for Signal's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<String>,
    /// What a double tap on a message reacts with; `None` for the heart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub double_tap: Option<String>,
    /// Kept messages, media auto-download and playback.
    #[serde(default)]
    pub media: ui::storage::MediaSettings,
    /// Chats with notification settings of their own, kept on this device only.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub chat_notify: std::collections::BTreeMap<matrix_sdk::ruma::OwnedRoomId, quiet::ChatNotify>,
    /// Notification profiles, kept on this device only.
    #[serde(default, skip_serializing_if = "quiet::Profiles::is_empty")]
    pub profiles: quiet::Profiles,
    /// Chats with a color or wallpaper of their own, kept on this device only.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub chat_looks: std::collections::BTreeMap<matrix_sdk::ruma::OwnedRoomId, ui::chatlook::ChatLook>,
    /// A muted chat stays archived when a message arrives, as Signal's setting of that name.
    #[serde(default)]
    pub keep_muted_archived: bool,
}

impl Settings {
    fn private_by_default() -> bool {
        true
    }

    fn on() -> bool {
        true
    }

    fn path(dir: &std::path::Path) -> PathBuf {
        dir.join("settings.json")
    }

    fn load(dir: &std::path::Path) -> Self {
        let stored = std::fs::read(Self::path(dir)).ok().and_then(|raw| Self::parse(&raw));
        stored.unwrap_or(Self { theme: ThemeChoice::default(), language: Default::default(), incognito: true, chat_color: ChatColor::default(), emoji_font: None, text_size: Default::default(), wallpaper: Default::default(), wallpaper_dim: ui::appearance::default_dim(), lock: Default::default(), stay_connected: true, swipe_left: ui::rowswipe::SwipeAction::left_default(), swipe_right: ui::rowswipe::SwipeAction::right_default(), incognito_keyboard: true, link_previews: true, receipts: Default::default(), incoming: Default::default(), send_typing: true, enter_sends: true, reduce_motion: false, large_emoji: true, mute_until: Default::default(), mute_until_added: Default::default(), account: 0, shared_inbox: Vec::new(), notify_shows: Default::default(), notify_earlier: false, notify_cooldown: true, sounds: Default::default(), folder: Default::default(), folders: Vec::new(), folders_hidden: Vec::new(), reactions: Vec::new(), double_tap: None, media: Default::default(), keep_muted_archived: false, chat_looks: Default::default(), chat_notify: Default::default(), profiles: Default::default() })
    }

    /// The ends of the timed mutes of the account in `slot`.
    pub(crate) fn mute_ends(&mut self, slot: usize) -> &mut std::collections::BTreeMap<matrix_sdk::ruma::OwnedRoomId, u64> {
        if slot == 0 { &mut self.mute_until } else { self.mute_until_added.entry(slot).or_default() }
    }

    pub(crate) fn mute_ends_of(&self, slot: usize) -> Option<&std::collections::BTreeMap<matrix_sdk::ruma::OwnedRoomId, u64>> {
        if slot == 0 { Some(&self.mute_until) } else { self.mute_until_added.get(&slot) }
    }

    fn parse(raw: &[u8]) -> Option<Self> {
        serde_json::from_slice(raw).ok()
    }

    pub fn save(&self, dir: &std::path::Path) {
        let written = serde_json::to_vec_pretty(self).map_err(std::io::Error::other).and_then(|raw| std::fs::write(Self::path(dir), raw));
        if let Err(e) = written {
            log::warn!("settings.json: {e}");
        }
    }
}

/// The app's colors, by role; `docs/design.md` says what each is for.
#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub ground: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    /// One step above `raised`: a reaction badge on a message.
    pub lifted: Hsla,
    pub rule: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    /// Fill behind what is addressed to the user; `on_accent` is the text on it.
    pub accent: Hsla,
    pub on_accent: Hsla,
    /// The accent as text: the fill itself is unreadable on a light ground.
    pub accent_ink: Hsla,
    /// The owner's violet, on the icons of the settings' rows only.
    pub brand: Hsla,
    pub negative: Hsla,
    pub warning: Hsla,
    pub warning_bg: Hsla,
    /// An own bubble's fill and the text on it.
    pub own: Hsla,
    pub on_own: Hsla,
    /// Whether the user chose a color, so what is drawn inside the bubble must follow it.
    pub own_colored: bool,
    /// Behind a chat row swiped to archive, mark read or unread, pin, mute, set low priority.
    /// The ground is the icon on each, as on `negative`.
    pub swipe_archive: Hsla,
    pub swipe_read: Hsla,
    pub swipe_pin: Hsla,
    pub swipe_mute: Hsla,
    pub swipe_later: Hsla,
}

/// The `swipe_*` fills, dark then light: muted, so a row being moved does not shout.
const SWIPE: [[u32; 5]; 2] = [[0x4fae79, 0x6290dc, 0xd29a45, 0xa87fe2, 0x8796ab], [0x237a4b, 0x2d5cbf, 0x9a5c12, 0x6c34b8, 0x4e5c73]];

/// The `brand` icon color, dark then light: #8006da is 2.7:1 on the dark `surface`, so dark takes a
/// lighter step of the same hue.
const BRAND: [u32; 2] = [0x9b3cf0, 0x8006da];

impl Global for Palette {}

impl Palette {
    pub fn of(cx: &App) -> Self {
        *cx.global()
    }

    /// The palette for what is drawn inside an own bubble: on a chosen color every text role is
    /// the bubble's ink (a lighter gray would miss 4.5:1 on blue and teal) and insets are tints of it.
    pub fn in_own_bubble(self) -> Self {
        if !self.own_colored {
            return self;
        }
        Self { text: self.on_own, muted: self.on_own, faint: self.on_own, accent_ink: self.on_own, lifted: self.on_own.opacity(0.28), ..self }
    }
}

/// Sets `Palette` for the current mode and lays it over the component library's theme.
pub(crate) fn apply_palette(cx: &mut App) {
    let c = |hex: u32| -> Hsla { rgb(hex).into() };
    let chosen = cx.try_global::<ChatColor>().copied().unwrap_or_default().fill();
    let dark = Theme::global(cx).is_dark();
    let [swipe_archive, swipe_read, swipe_pin, swipe_mute, swipe_later] = SWIPE[usize::from(!dark)].map(c);
    let mut p = if dark {
        Palette {
            ground: c(0x000000),
            surface: c(0x111111),
            raised: c(0x2a2a2a),
            lifted: c(0x3d3d3d),
            rule: c(0x1a1a1a),
            text: c(0xffffff),
            muted: c(0xb4b4b4),
            faint: c(0x949494),
            accent: c(0xc6f24e),
            on_accent: c(0x000000),
            accent_ink: c(0xc6f24e),
            brand: c(BRAND[0]),
            negative: c(0xe5484d),
            warning: c(0xe5a93b),
            warning_bg: c(0x2b2414),
            own: c(0x2a2a2a),
            on_own: c(0xffffff),
            own_colored: false,
            swipe_archive,
            swipe_read,
            swipe_pin,
            swipe_mute,
            swipe_later,
        }
    } else {
        Palette {
            ground: c(0xffffff),
            surface: c(0xf2f2f2),
            raised: c(0xe2e2e2),
            lifted: c(0xcfcfcf),
            rule: c(0xe8e8e8),
            text: c(0x000000),
            muted: c(0x4f4f4f),
            faint: c(0x6e6e6e),
            accent: c(0xc6f24e),
            on_accent: c(0x000000),
            accent_ink: c(0x486b00),
            brand: c(BRAND[1]),
            negative: c(0xc62f35),
            warning: c(0x7a5200),
            warning_bg: c(0xfbefd2),
            own: c(0xe2e2e2),
            on_own: c(0x000000),
            own_colored: false,
            swipe_archive,
            swipe_read,
            swipe_pin,
            swipe_mute,
            swipe_later,
        }
    };
    if let Some(fill) = chosen {
        (p.own, p.on_own, p.own_colored) = (c(fill), c(ink_on(fill)), true);
        // A chosen color is the accent too: unread counts, mentions and the new-message mark follow it.
        let ground = if dark { 0x000000 } else { 0xffffff };
        let accent = lift(fill, ground, 3.);
        (p.accent, p.on_accent, p.accent_ink) = (c(accent), c(ink_on(accent)), c(lift(fill, ground, 4.5)));
    }
    cx.set_global(p);
    // The system bars share the ground, with their icons in the ink that shows on it.
    #[cfg(target_os = "android")]
    {
        let dark = Theme::global(cx).is_dark();
        let ground = if dark { 0x000000 } else { 0xffffff };
        gpui_platform_android::set_system_chrome(&gpui_platform_android::SystemChromeStyle {
            status_bar_color: Some(ground),
            status_bar_style: if dark { gpui_platform_android::StatusBarContentStyle::Light } else { gpui_platform_android::StatusBarContentStyle::Dark },
            navigation_bar_color: Some(ground),
        });
    }
    Theme::update(cx, |theme| {
        // Depth is a lightness step: nothing casts a shadow.
        theme.shadow = false;
        theme.font_family = FACE.into();
        // Controls are fully round: no single-line control is taller than twice this.
        (theme.radius, theme.radius_lg) = (px(22.), px(20.));
        let k = &mut theme.colors;
        (k.background, k.foreground, k.muted_foreground) = (p.ground, p.text, p.muted);
        (k.muted, k.secondary, k.secondary_hover, k.secondary_active) = (p.surface, p.raised, p.raised, p.raised);
        (k.secondary_foreground, k.accent, k.accent_foreground) = (p.text, p.raised, p.text);
        (k.list, k.list_hover, k.list_active, k.list_even) = (p.ground, p.surface, p.raised, p.ground);
        (k.border, k.input, k.title_bar, k.title_bar_border) = (p.rule, p.raised, p.ground, p.rule);
        (k.popover, k.popover_foreground, k.sidebar, k.sidebar_foreground) = (p.surface, p.text, p.ground, p.text);
        // The primary control is the inverted one.
        (k.primary, k.primary_hover, k.primary_active, k.primary_foreground) = (p.text, p.muted, p.muted, p.ground);
        (k.button_primary, k.button_primary_hover, k.button_primary_active) = (p.text, p.muted, p.muted);
        (k.button_primary_foreground, k.ring, k.caret) = (p.ground, p.faint, p.text);
        (k.danger, k.danger_hover, k.danger_active) = (p.negative, p.negative, p.negative);
        (k.switch, k.switch_thumb, k.selection) = (p.faint.opacity(0.5), p.ground, p.text.opacity(0.28));
        // Desktop only: a thumb with no track, one and two steps above the ground.
        if !base::is_mobile() {
            (k.scrollbar, k.scrollbar_thumb, k.scrollbar_thumb_hover) = (p.ground.opacity(0.), p.raised, p.faint);
        }
    });
}

/// The app's face, in the three weights the design uses.
pub(crate) const FACE: &str = "Inter";

/// Loads the app's face (about 1.25 MB) and, on Android, the system symbols fonts gpui-mobile
/// leaves out: mathematical alphanumerics (names typed in "fancy" letters), circled letters, arrows.
fn fonts(cx: &mut App) {
    let faces: [&[u8]; 3] = [
        include_bytes!("../assets/fonts/Inter-Regular.ttf"),
        include_bytes!("../assets/fonts/Inter-Medium.ttf"),
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    ];
    #[cfg_attr(not(target_os = "android"), expect(unused_mut))]
    let mut fonts: Vec<std::borrow::Cow<'static, [u8]>> = faces.into_iter().map(Into::into).collect();
    #[cfg(target_os = "android")]
    {
        // Not NotoSansSymbols-Regular-Subsetted2: it holds only plain versions of emoji.
        let files = ["NotoSansSymbols-Regular-Subsetted.ttf", "SECFallback.ttf"];
        fonts.extend(files.iter().filter_map(|f| std::fs::read(format!("/system/fonts/{f}")).ok()).map(Into::into));
    }
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        log::warn!("fonts: {e}");
    }
}

fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Libraries log only warnings: matrix-sdk's info lines name rooms, users and servers.
// `notify`: why a message did or did not notify, by counts only (`backend::announce`).
const LOG_FILTER: &str = "warn,beeper_gpui=info,notify=info";

#[cfg(not(target_os = "android"))]
pub fn run_desktop() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(LOG_FILTER)).init();
    i18n::init(None);
    let dir = std::env::var_os("BEEPER_GPUI_DATA_DIR")
        .map(PathBuf::from)
        // Local, not roaming, on Windows: the store is large and belongs to one device.
        .or_else(|| dirs::data_local_dir().map(|d| d.join(DATA_NAME)))
        .expect("no data directory");
    private_dir(&dir).expect("create data directory");
    backend::update::init();
    let Some(claim) = instance::claim(&dir) else { return };
    #[cfg(target_os = "linux")]
    desktop::window_icon();
    let app = gpui_platform::application().with_assets(Assets);
    // macOS: a click on the Dock icon while the window is closed.
    app.on_reopen(desktop::show);
    app.run(move |cx| {
        let bounds = WindowBounds::Windowed(Bounds::centered(None, size(px(1000.), px(700.)), cx));
        open(cx, dir, Some(bounds));
        instance::serve(claim, cx);
    });
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    use gpui_platform_android::android::jni;
    // Android can create a second instance of the activity in a process that already runs the
    // app: relaunching the task (from recents, say) starts the new one before destroying the old.
    // GPUI cannot be built twice in one process, so end it; Android then starts a fresh process
    // for the instance it just asked for.
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        std::process::exit(0);
    }
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_filter(android_logger::FilterBuilder::new().parse(LOG_FILTER).build())
            .with_tag("beeper-gpui"),
    );
    jni::install_panic_hook();
    i18n::init(Some(app.config().language().unwrap_or_default()));
    let dir = app.internal_data_path().expect("app files dir").join("beeper");
    if let Err(e) = private_dir(&dir) {
        log::error!("data dir {}: {e}", dir.display());
        return;
    }
    jni::init_platform(&app);
    let Some(platform) = jni::shared_platform() else {
        log::error!("Android platform unavailable");
        return;
    };
    // Blocks on the Android event loop; the closure runs once the native window exists.
    Application::with_platform(platform.into_rc()).with_assets(Assets).run(move |cx| open(cx, dir, None));
    // The loop ends when the activity is destroyed, but Android keeps the process, and a GPUI app
    // cannot be built a second time in one process: reopening would panic and leave the app
    // unable to start. Ending the process makes the next launch a clean one.
    std::process::exit(0);
}

#[derive(Clone, Copy)]
pub(crate) enum Keyboard {
    Text,
    Email,
    /// Codes and recovery keys: no auto-capitalisation or autocorrect, which would corrupt base58.
    Key,
    /// Digits only, such as a PIN or a one-time code.
    Number,
}

pub(crate) fn show_keyboard(kind: Keyboard) {
    #[cfg(target_os = "android")]
    gpui_platform_android::show_keyboard_with_type(match kind {
        Keyboard::Text => gpui_platform_android::KeyboardType::Default,
        Keyboard::Email => gpui_platform_android::KeyboardType::EmailAddress,
        Keyboard::Key => gpui_platform_android::KeyboardType::URL,
        Keyboard::Number => gpui_platform_android::KeyboardType::NumberPad,
    });
    #[cfg(not(target_os = "android"))]
    let _ = kind;
}

/// System clipboard text; on Android through the patched gpui-mobile (vendor/gpui-mobile/PATCHES.md).
pub(crate) fn paste(cx: &gpui::App) -> Option<String> {
    cx.read_clipboard(gpui::ClipboardKind::Standard).and_then(|c| c.text())
}

pub(crate) fn copy(cx: &mut gpui::App, text: String) {
    cx.write_clipboard(gpui::ClipboardKind::Standard, ClipboardItem::new_string(text));
}

/// Hands a downloaded file to whatever the system opens it with.
pub(crate) fn open_file(cx: &mut gpui::App, path: &std::path::Path, mime: Option<&str>) {
    #[cfg(not(target_os = "android"))]
    {
        let _ = mime;
        cx.open_with_system(path);
    }
    #[cfg(target_os = "android")]
    {
        let _ = cx;
        match android_files::view(&path.to_string_lossy(), mime.unwrap_or("*/*")) {
            Ok(true) => {}
            Ok(false) => log::warn!("no app opens this file"),
            Err(e) => log::warn!("open file: {e}"),
        }
    }
}

/// Whether a picture or video can be saved to the gallery: Android 10 and later, and desktops.
pub(crate) fn can_save() -> bool {
    #[cfg(target_os = "android")]
    return android_files::can_save().map_err(|e| log::warn!("can save: {e}")).unwrap_or(false);
    #[cfg(not(target_os = "android"))]
    true
}

/// Whether there is a share sheet. Desktops have none.
pub(crate) fn can_share() -> bool {
    cfg!(target_os = "android")
}

/// Offers a downloaded file to other apps through the system's share sheet.
pub(crate) fn share_file(path: &std::path::Path, mime: Option<&str>) {
    #[cfg(target_os = "android")]
    match android_files::share(&path.to_string_lossy(), mime.unwrap_or("*/*")) {
        Ok(true) => {}
        Ok(false) => log::warn!("no app takes this file"),
        Err(e) => log::warn!("share file: {e}"),
    }
    #[cfg(not(target_os = "android"))]
    let _ = (path, mime);
}

/// Copies a file out to the user: on Android a photo or video into the gallery, `Pictures/Unisend`
/// (`Movies/Unisend` for a video), any other kind into `Download/Unisend`; on desktops everything
/// into the Downloads folder. Returns where it went, for the user to read. Blocking.
pub(crate) fn save_file(path: &std::path::Path, name: &str, mime: Option<&str>) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        let mime = mime.unwrap_or("application/octet-stream");
        android_files::save(&path.to_string_lossy(), name, mime)?.ok_or_else(|| "the gallery refused the file".to_owned())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = mime;
        download(path, name).map(|target| target.display().to_string())
    }
}

/// Copies a file from the media cache into the Downloads folder and returns the copy; one already
/// there under that name with the same size is the copy. Blocking.
#[cfg(not(target_os = "android"))]
pub(crate) fn download(path: &std::path::Path, name: &str) -> Result<PathBuf, String> {
    let folder = dirs::download_dir().or_else(|| dirs::home_dir().map(|h| h.join("Downloads"))).ok_or("no downloads folder")?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    // A sender's name, not a path: nothing may climb out of the folder.
    let name = std::path::Path::new(name).file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()).unwrap_or("file");
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let same = folder.join(name);
    if std::fs::metadata(&same).is_ok_and(|m| m.is_file() && m.len() == len) {
        return Ok(same);
    }
    let target = free_name(&folder, name);
    std::fs::copy(path, &target).map_err(|e| e.to_string())?;
    notify::downloaded(&target);
    Ok(target)
}

/// `name` in `folder`, or `name (2).ext`, `name (3).ext` when taken. Gives up after 999.
#[cfg(any(test, not(target_os = "android")))]
fn free_name(folder: &std::path::Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (2..1000).map(|n| folder.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).filter(|_| first.exists()).unwrap_or(first)
}

/// Opens a web address in the browser, a `mailto:` one in the mail app and a `tel:` one in the
/// dialer, without calling. Addresses come out of other people's messages, so no other scheme goes
/// any further.
pub(crate) fn open_link(cx: &mut gpui::App, url: &str) {
    if !["https://", "http://", "mailto:", "tel:"].iter().any(|scheme| url.starts_with(scheme)) {
        return log::warn!("not a web, mail or phone address, not opened");
    }
    #[cfg(not(target_os = "android"))]
    cx.open_url(url);
    // gpui-mobile's `open_url` only logs.
    #[cfg(target_os = "android")]
    {
        let _ = cx;
        match android_files::browse(url) {
            Ok(true) => {}
            Ok(false) => log::warn!("no app opens web addresses"),
            Err(e) => log::warn!("open link: {e}"),
        }
    }
}

/// Opens a place: on Android in the user's maps app, elsewhere in the browser. Built from parsed
/// coordinates only.
pub(crate) fn open_place(cx: &mut gpui::App, place: &crate::backend::Place) {
    #[cfg(target_os = "android")]
    if android_files::browse(&place.geo_url()).map_err(|e| log::warn!("open place: {e}")).unwrap_or(false) {
        return;
    }
    open_link(cx, &place.web_url());
}

/// Lets the user choose a file to send. `None` when canceled or unreadable.
pub(crate) fn pick_file(cx: &mut gpui::App) -> gpui::Task<Option<PathBuf>> {
    #[cfg(not(target_os = "android"))]
    {
        let options = PathPromptOptions { files: true, ..Default::default() };
        let picked = cx.prompt_for_paths(options);
        cx.background_spawn(async move { picked.await.ok()?.ok()??.into_iter().next() })
    }
    // The picker blocks its caller until the user is done, so it runs off the UI thread.
    #[cfg(target_os = "android")]
    cx.background_spawn(async {
        let uri = android_files::pick().map_err(|e| log::warn!("file picker: {e}")).ok()??;
        let copied = android_files::copy_to_cache(&uri);
        copied.map_err(|e| log::warn!("picked file: {e}")).ok()?.map(PathBuf::from)
    })
}

/// Whether the window is in front. Notifications are for when it is not.
pub(crate) static FOREGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The app lock's screen is up: a chat opened behind it is not marked read. Set by the UI.
pub(crate) static LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// On: asks for the notification permission (Android). Off, when signing out: ends the
/// background connection and takes the notifications away.
pub(crate) fn background(on: bool) {
    #[cfg(target_os = "android")]
    if let Err(e) = android_files::notify(if on { "start" } else { "stop" }, &[]) {
        log::warn!("background connection: {e}");
    }
    #[cfg(not(target_os = "android"))]
    if !on {
        notify::close_all();
    }
}

/// Starts or ends staying connected while the app is closed (Android: a foreground service with
/// a quiet notice, started only while the app is in front and only if it is not running).
/// Desktop stays connected while it runs.
pub(crate) fn stay_connected(on: bool) {
    #[cfg(target_os = "android")]
    if let Err(e) = android_files::notify(if on { "connect" } else { "disconnect" }, &[]) {
        log::warn!("background connection: {e}");
    }
    #[cfg(not(target_os = "android"))]
    desktop::keep_running(on);
}

/// A message for a chat's notification.
pub(crate) struct Notice<'a> {
    pub chat: &'a str,
    pub name: &'a str,
    /// A group names each message's sender; a direct chat's name already does.
    pub group: bool,
    /// Path of the chat's picture, or empty.
    pub icon: &'a str,
    pub note: &'a backend::Note,
    /// False for all but the last of messages that arrive together: one sound for them.
    pub alert: bool,
    /// Shown without sound or vibration: the chat's own setting.
    pub quiet: bool,
    /// A pinned chat sounds for every message, past the notification cooldown (desktop).
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub pinned: bool,
}

/// What stands for a chat or a person without a picture: the first letter or digit of each of the
/// first two words, as the app's lists and Android's notifications draw it.
pub(crate) fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(2).flat_map(char::to_uppercase).collect()
}

/// What a message's notification shows, as Signal offers it; the lock screen never shows more
/// than that there is a new message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum NotifyShows {
    #[default]
    NameAndText,
    NameOnly,
    Nothing,
}

static NOTIFY_SHOWS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

impl NotifyShows {
    pub(crate) const ALL: [Self; 3] = [Self::NameAndText, Self::NameOnly, Self::Nothing];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NameAndText => t!("Name and message"),
            Self::NameOnly => t!("Name only"),
            Self::Nothing => t!("No name or message"),
        }
    }

    /// Makes the choice the one notifications follow; the backend posts them from its own thread.
    pub(crate) fn apply(self) {
        NOTIFY_SHOWS.store(self as u8, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn current() -> Self {
        Self::ALL.get(usize::from(NOTIFY_SHOWS.load(std::sync::atomic::Ordering::Relaxed))).copied().unwrap_or_default()
    }

    /// The notice as this choice lets it show: the text gives way to "New message", and with
    /// nothing shown, the chat's name and picture to the app's.
    fn redact(self, notice: &Notice, f: impl FnOnce(&Notice)) {
        let text = t!("New message").to_owned();
        match self {
            Self::NameAndText => f(notice),
            Self::NameOnly => {
                let note = backend::Note { id: notice.note.id.clone(), sender: notice.note.sender.clone(), text, ts: notice.note.ts, mention: notice.note.mention };
                f(&Notice { note: &note, ..*notice });
            }
            Self::Nothing => {
                let note = backend::Note { id: notice.note.id.clone(), sender: "Unisend".into(), text, ts: notice.note.ts, mention: notice.note.mention };
                f(&Notice { name: "Unisend", group: false, icon: "", note: &note, ..*notice });
            }
        }
    }
}

/// Adds a message to the chat's notification, which shows the last few messages of the chat.
pub(crate) fn notify(notice: &Notice) {
    NotifyShows::current().redact(notice, notify_as_shown);
}

/// The chats tests would have notified of, in order, instead of the system's notifications.
#[cfg(test)]
pub(crate) static SHOWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn notify_as_shown(notice: &Notice) {
    #[cfg(test)]
    SHOWN.lock().unwrap().push(notice.chat.to_owned());
    // Tests keep the desktop path compiled without reaching the session bus.
    #[cfg(all(test, not(target_os = "android")))]
    let _ = notify::show;
    #[cfg(all(target_os = "android", not(test)))]
    if let Err(e) = android_files::message(notice) {
        log::warn!("notification: {e}");
    }
    #[cfg(not(any(target_os = "android", test)))]
    notify::show(notice);
}

/// Shows the edit of a message a chat's notification holds, or with `gone` takes the message out;
/// a notification left without messages goes. Nothing happens to one that does not hold it.
pub(crate) fn amend_notification(notice: &Notice, gone: bool) {
    NotifyShows::current().redact(notice, |notice| {
        #[cfg(all(target_os = "android", not(test)))]
        if let Err(e) = android_files::notify("amend", &[notice.chat, &notice.note.id, if gone { "" } else { notice.note.text.as_str() }]) {
            log::warn!("notification: {e}");
        }
        #[cfg(not(any(target_os = "android", test)))]
        notify::amend(notice, gone);
        #[cfg(test)]
        let _ = (notice, gone);
        // Tests keep the desktop path compiled without reaching the session bus.
        #[cfg(all(test, not(target_os = "android")))]
        let _ = notify::amend;
    });
}

/// The chat a tapped notification asked to open, once.
pub(crate) fn pending_chat() -> Option<String> {
    #[cfg(target_os = "android")]
    return android_files::pending_chat().unwrap_or_else(|e| {
        log::warn!("notification chat: {e}");
        None
    });
    #[cfg(not(target_os = "android"))]
    notify::take_pending()
}

/// Opens the system's page for the app's notification sounds and importance, where there is one.
pub(crate) fn notification_settings() {
    #[cfg(target_os = "android")]
    if let Err(e) = android_files::notify("settings", &[]) {
        log::warn!("notification settings: {e}");
    }
}

/// Opens the system's page for the background connection's notice alone, so it can be hidden.
pub(crate) fn connection_notice_settings() {
    #[cfg(target_os = "android")]
    if let Err(e) = android_files::notify("connectionSettings", &[]) {
        log::warn!("connection notice settings: {e}");
    }
}

/// Takes away every chat's notification, as what they show was chosen anew.
pub(crate) fn clear_notifications() {
    #[cfg(target_os = "android")]
    if let Err(e) = android_files::notify("forget", &[]) {
        log::warn!("notifications: {e}");
    }
    #[cfg(not(target_os = "android"))]
    notify::close_all();
}

/// Takes away the notifications of the account in `slot`, as it signed out.
pub(crate) fn clear_account_notifications(slot: usize) {
    #[cfg(target_os = "android")]
    if let Err(e) = android_files::notify("forgetAccount", &[&slot.to_string()]) {
        log::warn!("notifications: {e}");
    }
    #[cfg(not(target_os = "android"))]
    notify::close_account(slot);
}

pub(crate) fn clear_notification(chat: &str) {
    #[cfg(target_os = "android")]
    if let Err(e) = android_files::notify("clear", &[chat]) {
        log::warn!("notification: {e}");
    }
    #[cfg(not(target_os = "android"))]
    notify::close(chat);
}

/// Signs in to a chat network in a browser and returns what it found as a JSON object: the
/// cookies by name, local storage by key, and the `extract_js` result by field ID.
/// Linux shows the page in its own browser process (`weblogin`). Windows and macOS have no
/// embedded browser: they open the page in the system's, and the user pastes the cookies; so they
/// return nothing, as Linux does when its browser cannot open.
pub(crate) fn web_login(cx: &mut gpui::App, wanted: &bridges::Cookies) -> gpui::Task<Option<String>> {
    #[cfg(target_os = "linux")]
    {
        let (request, url) = (weblogin::request(wanted), wanted.url.clone());
        // Blocks until the browser closes, so off the UI thread.
        let found = cx.background_spawn(async move { weblogin::run(&request) });
        cx.spawn(async move |cx| match found.await {
            Ok(found) => found,
            Err(e) => {
                log::warn!("web login: {e}");
                cx.update(|cx| cx.open_url(&url));
                None
            }
        })
    }
    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    {
        cx.open_url(&wanted.url);
        gpui::Task::ready(None)
    }
    #[cfg(target_os = "android")]
    {
        let (url, agent, pattern) = (wanted.url.clone(), wanted.user_agent.clone(), wanted.wait_for.clone());
        let mut domains: Vec<&str> = wanted.fields.iter().flat_map(|f| &f.cookies).map(|c| c.1.as_str()).filter(|d| !d.is_empty()).collect();
        domains.sort_unstable();
        domains.dedup();
        let domains = domains.join(",");
        // One line per required field, its sources tab-separated: `c:name@domain`, `s:key`, `f:id`.
        let required: Vec<String> = wanted
            .fields
            .iter()
            .filter(|f| f.required)
            .map(|f| {
                let cookies = f.cookies.iter().map(|c| format!("c:{}@{}", c.0, c.1));
                let storage = f.storage.iter().map(|k| format!("s:{k}"));
                let script = (!wanted.extract_js.is_empty()).then(|| format!("f:{}", f.id));
                cookies.chain(storage).chain(script).collect::<Vec<_>>().join("\t")
            })
            .collect();
        let required = required.join("\n");
        let storage: Vec<&str> = wanted.fields.iter().flat_map(|f| &f.storage).map(String::as_str).collect();
        let (storage, script) = (storage.join("\n"), wanted.extract_js.clone());
        // Blocks until the browser closes, so off the UI thread.
        cx.background_spawn(async move {
            android_files::web_login(&url, &agent, &pattern, &domains, &required, &storage, &script).map_err(|e| log::warn!("web login: {e}")).ok()?
        })
    }
}

/// Shows a Matrix server's sign-in page. On Android it opens in the app's own browser, which hands
/// back the address the page sent it to (it starts with `back`) or none when the user closed it.
/// Elsewhere the system browser opens it and its answer reaches the backend's listener: there is
/// nothing to wait for here.
pub(crate) fn sign_in_page(cx: &mut gpui::App, url: &str, back: &str) -> Option<gpui::Task<Option<String>>> {
    #[cfg(not(target_os = "android"))]
    {
        let _ = back;
        open_link(cx, url);
        None
    }
    #[cfg(target_os = "android")]
    {
        let (url, pattern) = (url.to_owned(), format!("^\\Q{back}\\E"));
        // Blocks until the browser closes, so off the UI thread.
        Some(cx.background_spawn(async move {
            let found = android_files::web_login(&url, "", &pattern, "", "u:url", "", "").map_err(|e| log::warn!("sign-in page: {e}")).ok()??;
            serde_json::from_str::<serde_json::Value>(&found).ok()?.get("url")?.as_str().map(str::to_owned)
        }))
    }
}

/// The text of a failed JNI call. A thrown Java exception is caught here, so it is no longer
/// pending, and named with its message and where it was thrown; `e.to_string()` alone only says
/// that one was thrown.
#[cfg(target_os = "android")]
pub(crate) fn java_error(env: &jni::Env<'_>, e: jni::errors::Error) -> String {
    match env.exception_catch() {
        Err(jni::errors::Error::CaughtJavaException { name, msg, stack, .. }) => {
            format!("{name}: {msg} ({})", stack.lines().next().unwrap_or_default())
        }
        _ => e.to_string(),
    }
}

/// Calls into `dev.gpui.beeper.Lang`: the app's language as Android keeps it.
#[cfg(target_os = "android")]
mod android_lang {
    use gpui_platform_android::android::jni as helpers;
    use jni::objects::JValue;

    const CLASS: &str = "dev.gpui.beeper.Lang";

    /// The tag set for the app ("" for none, `None` before Android 13) and the phone's language.
    pub fn read() -> Result<(Option<String>, String), String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let app = env
                .call_static_method(&class, jni::jni_str!("app"), jni::jni_sig!("(Landroid/content/Context;)Ljava/lang/String;"), &[JValue::Object(&activity)])
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            let app = (!app.is_null()).then(|| helpers::get_string(env, &app));
            let system = env
                .call_static_method(&class, jni::jni_str!("system"), jni::jni_sig!("(Landroid/content/Context;)Ljava/lang/String;"), &[JValue::Object(&activity)])
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            Ok((app, helpers::get_string(env, &system)))
        })
    }

    pub fn set(tag: &str) -> Result<(), String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let tag = env.new_string(tag).map_err(|e| e.to_string())?;
            env.call_static_method(&class, jni::jni_str!("set"), jni::jni_sig!("(Landroid/content/Context;Ljava/lang/String;)V"), &[JValue::Object(&activity), JValue::Object(&tag)])
                .map(|_| ())
                .map_err(|e| crate::java_error(env, e))
        })
    }
}

/// Calls into `dev.gpui.beeper.Files`, this app's Java helper.
#[cfg(target_os = "android")]
mod android_files {
    use gpui_platform_android::android::jni as helpers;
    use jni::objects::JValue;

    const CLASS: &str = "dev.gpui.beeper.Files";

    pub fn view(path: &str, mime: &str) -> Result<bool, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let path = env.new_string(path).map_err(|e| e.to_string())?;
            let mime = env.new_string(mime).map_err(|e| e.to_string())?;
            env.call_static_method(
                &class,
                jni::jni_str!("view"),
                jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::Object(&activity), JValue::Object(&path), JValue::Object(&mime)],
            )
            .and_then(|v| v.z())
            .map_err(|e| crate::java_error(env, e))
        })
    }

    pub fn browse(url: &str) -> Result<bool, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let url = env.new_string(url).map_err(|e| e.to_string())?;
            env.call_static_method(
                &class,
                jni::jni_str!("browse"),
                jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)Z"),
                &[JValue::Object(&activity), JValue::Object(&url)],
            )
            .and_then(|v| v.z())
            .map_err(|e| crate::java_error(env, e))
        })
    }

    pub fn can_save() -> Result<bool, String> {
        helpers::with_env(|env| {
            let class = helpers::find_app_class(env, CLASS)?;
            env.call_static_method(&class, jni::jni_str!("canSave"), jni::jni_sig!("()Z"), &[]).and_then(|v| v.z()).map_err(|e| crate::java_error(env, e))
        })
    }

    pub fn share(path: &str, mime: &str) -> Result<bool, String> {
        view_like("share", path, mime)
    }

    fn view_like(method: &str, path: &str, mime: &str) -> Result<bool, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let path = env.new_string(path).map_err(|e| e.to_string())?;
            let mime = env.new_string(mime).map_err(|e| e.to_string())?;
            env.call_static_method(
                &class,
                jni::strings::JNIString::new(method),
                jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::Object(&activity), JValue::Object(&path), JValue::Object(&mime)],
            )
            .and_then(|v| v.z())
            .map_err(|e| crate::java_error(env, e))
        })
    }

    pub fn save(path: &str, name: &str, mime: &str) -> Result<Option<String>, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let mut text = |s: &str| env.new_string(s).map_err(|e| e.to_string());
            let (path, name, mime) = (text(path)?, text(name)?, text(mime)?);
            let folder = env
                .call_static_method(
                    &class,
                    jni::jni_str!("save"),
                    jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&activity), JValue::Object(&path), JValue::Object(&name), JValue::Object(&mime)],
                )
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            Ok((!folder.is_null()).then(|| helpers::get_string(env, &folder)))
        })
    }

    pub fn web_login(url: &str, agent: &str, pattern: &str, domains: &str, required: &str, storage: &str, script: &str) -> Result<Option<String>, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, "dev.gpui.beeper.WebLogin")?;
            let mut text = |s: &str| env.new_string(s).map_err(|e| e.to_string());
            let (url, agent, pattern, domains, required) = (text(url)?, text(agent)?, text(pattern)?, text(domains)?, text(required)?);
            let (storage, script) = (text(storage)?, text(script)?);
            let cookies = env
                .call_static_method(
                    &class,
                    jni::jni_str!("run"),
                    jni::jni_sig!(
                        "(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"
                    ),
                    &[
                        JValue::Object(&activity),
                        JValue::Object(&url),
                        JValue::Object(&agent),
                        JValue::Object(&pattern),
                        JValue::Object(&domains),
                        JValue::Object(&required),
                        JValue::Object(&storage),
                        JValue::Object(&script),
                    ],
                )
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            Ok((!cookies.is_null()).then(|| helpers::get_string(env, &cookies)))
        })
    }

    /// Calls a `void` static method of `dev.gpui.beeper.Notify` taking the activity and up to
    /// three strings.
    /// Adds a message to a chat's conversation notification.
    pub fn message(notice: &crate::Notice) -> Result<(), String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, "dev.gpui.beeper.Notify")?;
            let mut text = |s: &str| env.new_string(s).map_err(|e| e.to_string());
            let (chat, id, name, sender, body, icon, initials) = (
                text(notice.chat)?,
                text(&notice.note.id)?,
                text(notice.name)?,
                text(&notice.note.sender)?,
                text(&notice.note.text)?,
                text(notice.icon)?,
                text(&crate::initials(notice.name))?,
            );
            env.call_static_method(
                &class,
                jni::jni_str!("message"),
                jni::jni_sig!(
                    "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZLjava/lang/String;Ljava/lang/String;JZLjava/lang/String;Ljava/lang/String;ZI)V"
                ),
                &[
                    JValue::Object(&activity),
                    JValue::Object(&chat),
                    JValue::Object(&id),
                    JValue::Object(&name),
                    JValue::Bool(notice.group),
                    JValue::Object(&sender),
                    JValue::Object(&body),
                    JValue::Long(i64::try_from(notice.note.ts).unwrap_or(i64::MAX)),
                    JValue::Bool(notice.note.mention),
                    JValue::Object(&icon),
                    JValue::Object(&initials),
                    JValue::Bool(notice.alert && !notice.quiet),
                    JValue::Int(crate::NotifyShows::current() as i32),
                ],
            )
            .map(|_| ())
            .map_err(|e| crate::java_error(env, e))
        })
    }

    /// The chat the notification that opened the app asked for, taken from the activity's intent.
    pub fn pending_chat() -> Result<Option<String>, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, "dev.gpui.beeper.Notify")?;
            let chat = env
                .call_static_method(
                    &class,
                    jni::jni_str!("takeChat"),
                    jni::jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                    &[JValue::Object(&activity)],
                )
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            Ok((!chat.is_null()).then(|| helpers::get_string(env, &chat)))
        })
    }

    pub fn notify(method: &str, args: &[&str]) -> Result<(), String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, "dev.gpui.beeper.Notify")?;
            let mut strings = Vec::with_capacity(args.len());
            for arg in args {
                strings.push(env.new_string(arg).map_err(|e| e.to_string())?);
            }
            let mut values = vec![JValue::Object(&activity)];
            values.extend(strings.iter().map(|s| JValue::Object(s)));
            let name = jni::strings::JNIString::new(method);
            let called = match args.len() {
                0 => env.call_static_method(&class, &name, jni::jni_sig!("(Landroid/app/Activity;)V"), &values),
                1 => env.call_static_method(&class, &name, jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)V"), &values),
                _ => env.call_static_method(
                    &class,
                    &name,
                    jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                    &values,
                ),
            };
            called.map(|_| ()).map_err(|e| crate::java_error(env, e))
        })
    }

    /// Asks the system's document picker for one file; its content URI, or `None` when canceled.
    /// Blocks until the user is done.
    pub fn pick() -> Result<Option<String>, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, "dev.gpui.mobile.GpuiFilePicker")?;
            let any = env.new_string("*/*").map_err(|e| e.to_string())?;
            let uri = env
                .call_static_method(
                    &class,
                    jni::jni_str!("openFile"),
                    jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&activity), JValue::Object(&any)],
                )
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            Ok((!uri.is_null()).then(|| helpers::get_string(env, &uri)))
        })
    }

    pub fn copy_to_cache(uri: &str) -> Result<Option<String>, String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let uri = env.new_string(uri).map_err(|e| e.to_string())?;
            let path = env
                .call_static_method(
                    &class,
                    jni::jni_str!("copyToCache"),
                    jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&activity), JValue::Object(&uri)],
                )
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            Ok((!path.is_null()).then(|| helpers::get_string(env, &path)))
        })
    }
}

pub(crate) fn hide_keyboard() {
    #[cfg(target_os = "android")]
    gpui_platform_android::hide_keyboard();
}

/// Top and bottom space taken by system bars and the soft keyboard, in logical px.
pub(crate) fn insets() -> (f32, f32) {
    #[cfg(target_os = "android")]
    {
        let safe = gpui_platform_android::android::jni::platform()
            .and_then(|p| p.primary_window())
            .map(|w| w.safe_area_insets_logical());
        let (top, bottom) = safe.map_or((0., 0.), |s| (s.top, s.bottom));
        return (top, live_insets::bottom().unwrap_or(bottom));
    }
    #[allow(unreachable_code)]
    (0., 0.)
}

/// The soft keyboard is up: no navigation bar is this tall.
pub(crate) fn keyboard_up() -> bool {
    insets().1 > 120.
}

/// Repaints the window when the keyboard or the navigation bar changes the bottom inset.
pub(crate) fn watch_insets(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "android")]
    live_insets::watch(window, cx);
    #[cfg(not(target_os = "android"))]
    let _ = (window, cx);
}

/// Android 14's predictive back gesture, as GpuiActivity reports it: the chat follows it while it
/// is under way, and a gesture let go past the system's point is back, as Escape was before.
#[cfg(target_os = "android")]
pub(crate) mod back_gesture {
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

    /// Whether a gesture is under way.
    static TRACKING: AtomicBool = AtomicBool::new(false);
    /// The finger's x as f32 bits, `u32::MAX` when the gesture came from the right edge.
    static LEFT_X: AtomicU32 = AtomicU32::new(u32::MAX);
    /// 0 nothing, 1 went back, 2 let go short of it; taken once.
    static ENDED: AtomicU8 = AtomicU8::new(0);
    /// Holds at most one pending wakeup however often Java reports.
    static KICK: tokio::sync::Notify = tokio::sync::Notify::const_new();

    /// Some while a gesture is under way, with the finger's x in physical px when it came from the
    /// left edge.
    pub(crate) fn tracking() -> Option<Option<f32>> {
        TRACKING.load(Ordering::Relaxed).then(|| {
            let x = LEFT_X.load(Ordering::Relaxed);
            (x != u32::MAX).then(|| f32::from_bits(x))
        })
    }

    /// How the last gesture ended, once: `Some(true)` back, `Some(false)` let go short of it.
    pub(crate) fn take_end() -> Option<bool> {
            match ENDED.swap(0, Ordering::Relaxed) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }

    /// Waits for Java's next report.
    pub(crate) async fn next() {
        KICK.notified().await;
    }

    /// # Safety
    /// Called by the JVM on the UI thread.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_dev_gpui_mobile_GpuiActivity_nativeBack(
        _env: *mut std::ffi::c_void,
        _class: *mut std::ffi::c_void,
        phase: i32,
        _progress: f32,
        touch_x: f32,
        from_left: u8,
    ) {
        match phase {
            0 | 1 => {
                LEFT_X.store(if from_left != 0 { touch_x.max(0.).to_bits() } else { u32::MAX }, Ordering::Relaxed);
                TRACKING.store(true, Ordering::Relaxed);
            }
            2 | 3 => {
                TRACKING.store(false, Ordering::Relaxed);
                ENDED.store(if phase == 2 { 1 } else { 2 }, Ordering::Relaxed);
            }
            _ => return,
        }
        KICK.notify_one();
    }
}

/// The bottom inset as GpuiActivity reads it from the window's insets. gpui-mobile takes it from
/// NativeActivity's content rect without asking for a frame, so a keyboard that went away while
/// nothing was drawing (Unisend brought to the front over another app's keyboard) left its space
/// empty until something else repainted.
#[cfg(target_os = "android")]
mod live_insets {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    use gpui::{App, Window};
    use tokio::sync::Notify;

    /// Physical px; negative until Java has reported.
    static BOTTOM: AtomicI32 = AtomicI32::new(-1);
    /// Holds at most one pending wakeup however often Java reports.
    static MOVED: Notify = Notify::const_new();
    static WATCHING: AtomicBool = AtomicBool::new(false);

    pub(super) fn bottom() -> Option<f32> {
        let px = BOTTOM.load(Ordering::Relaxed);
        let scale = gpui_platform_android::android::jni::platform()?.primary_window()?.scale_factor();
        (px >= 0 && scale > 0.).then(|| px as f32 / scale)
    }

    pub(super) fn watch(window: &mut Window, cx: &mut App) {
        if WATCHING.swap(true, Ordering::Relaxed) {
            return;
        }
        window
            .spawn(cx, async move |cx| {
                loop {
                    MOVED.notified().await;
                    if cx.update(|window, _| window.refresh()).is_err() {
                        break;
                    }
                }
                WATCHING.store(false, Ordering::Relaxed);
            })
            .detach();
    }

    /// # Safety
    /// Called by the JVM on the UI thread.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_dev_gpui_mobile_GpuiActivity_nativeInsets(_env: *mut c_void, _class: *mut c_void, bottom: i32) {
        if BOTTOM.swap(bottom, Ordering::Relaxed) != bottom {
            MOVED.notify_one();
        }
    }
}

/// Entry points the Java side of notifications calls: the reply box and the mark-as-read and mute buttons.
#[cfg(target_os = "android")]
mod from_java {
    use std::ffi::c_void;

    use gpui_platform_android::android::jni::{get_string, with_env};
    use jni::objects::JObject;

    fn text(env: &mut jni::Env<'_>, raw: *mut c_void) -> String {
        let obj = unsafe { JObject::from_raw(env, raw as jni::sys::jobject) };
        get_string(env, &obj)
    }

    /// # Safety
    /// Called by the JVM with valid string references.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_dev_gpui_beeper_Notify_nativeReply(
        _env: *mut c_void,
        _class: *mut c_void,
        chat: *mut c_void,
        body: *mut c_void,
    ) -> u8 {
        let Ok((chat, body)) = with_env(|env| Ok((text(env, chat), text(env, body)))) else { return 0 };
        u8::from(crate::backend::reply(&chat, &body))
    }

    /// # Safety
    /// Called by the JVM with a valid string reference.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_dev_gpui_beeper_Notify_nativeRead(_env: *mut c_void, _class: *mut c_void, chat: *mut c_void) {
        if let Ok(chat) = with_env(|env| Ok(text(env, chat))) {
            crate::backend::read_from_notification(&chat);
        }
    }

    /// # Safety
    /// Called by the JVM with a valid string reference.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_dev_gpui_beeper_Notify_nativeMute(_env: *mut c_void, _class: *mut c_void, chat: *mut c_void) -> u8 {
        let Ok(chat) = with_env(|env| Ok(text(env, chat))) else { return 0 };
        u8::from(crate::backend::mute_from_notification(&chat))
    }
}

#[cfg(test)]
mod tests {
    use super::Assets;
    use gpui::AssetSource as _;

    /// `KeyBinding::new` panics at startup on a keystroke GPUI cannot parse, such as the
    /// `secondary-` alias, which only `KeyBinding::load` resolves. Every literal one must parse.
    #[test]
    fn every_static_key_binding_parses() {
        fn walk(dir: &std::path::Path, found: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (at, _) in text.match_indices("KeyBinding::new(") {
                        let rest = text[at + "KeyBinding::new(".len()..].trim_start();
                        if let Some(literal) = rest.strip_prefix('"').and_then(|r| r.split_once('"')).map(|(s, _)| s) {
                            found.push((path.display().to_string(), literal.to_owned()));
                        }
                    }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = Vec::new();
        walk(&root.join("src"), &mut found);
        walk(&root.join("components"), &mut found);
        assert!(found.len() > 100, "found {} bindings", found.len());
        for (file, keys) in found {
            for key in keys.split_whitespace() {
                gpui::Keystroke::parse(Box::leak(key.to_owned().into_boxed_str())).unwrap_or_else(|e| panic!("{file}: {e:?}"));
            }
        }
    }

    #[test]
    fn a_taken_name_in_the_downloads_folder_gets_a_number() {
        let dir = std::env::temp_dir().join(format!("unisend-free-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(super::free_name(&dir, "a.jpg"), dir.join("a.jpg"));
        std::fs::write(dir.join("a.jpg"), b"x").unwrap();
        assert_eq!(super::free_name(&dir, "a.jpg"), dir.join("a (2).jpg"));
        std::fs::write(dir.join("a (2).jpg"), b"x").unwrap();
        std::fs::write(dir.join("b"), b"x").unwrap();
        assert_eq!(super::free_name(&dir, "a.jpg"), dir.join("a (3).jpg"));
        assert_eq!(super::free_name(&dir, "b"), dir.join("b (2)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_network_mark_loads_and_a_chat_row_name_finds_its_mark() {
        for (slug, ..) in super::NETWORK_MARKS {
            let svg = Assets.load(&format!("networks/{slug}.svg")).unwrap().unwrap_or_else(|| panic!("{slug} loads"));
            assert!(svg.starts_with(b"<svg") && svg.trim_ascii_end().ends_with(b"</svg>"), "{slug} is an SVG");
        }
        let slug = |name: &str| super::network_mark(name).map(|(path, _)| path.to_string());
        assert_eq!(slug("WhatsApp").as_deref(), Some("networks/whatsapp.svg"));
        assert_eq!(slug("Messenger").as_deref(), Some("networks/messenger.svg"));
        assert_eq!(slug("Twitter").as_deref(), Some("networks/x.svg"));
        assert_eq!(slug("Slack"), None);
        assert_eq!(slug("Matrix"), None);
    }

    #[test]
    fn a_notification_shows_only_what_the_setting_lets_it() {
        use super::{Notice, NotifyShows, backend::Note};
        let note = Note { id: "$e".into(), sender: "Ann".into(), text: "secret".into(), ts: 1, mention: true };
        let notice = Notice { chat: "!a:x", name: "Book club", group: true, icon: "/pic.png", note: &note, alert: true, quiet: false, pinned: false };
        let seen = |shows: NotifyShows| {
            let mut out = None;
            shows.redact(&notice, |n| out = Some((n.chat.to_owned(), n.name.to_owned(), n.icon.to_owned(), n.note.sender.clone(), n.note.text.clone(), n.note.mention)));
            out.unwrap()
        };
        let full = |name: &str, icon: &str, sender: &str, text: &str| ("!a:x".to_owned(), name.to_owned(), icon.to_owned(), sender.to_owned(), text.to_owned(), true);
        assert_eq!(seen(NotifyShows::NameAndText), full("Book club", "/pic.png", "Ann", "secret"));
        assert_eq!(seen(NotifyShows::NameOnly), full("Book club", "/pic.png", "Ann", "New message"));
        assert_eq!(seen(NotifyShows::Nothing), full("Unisend", "", "Unisend", "New message"));
    }

    #[test]
    fn logs_keep_libraries_at_warnings_and_this_app_at_info() {
        use log::{Level, Log as _, Metadata};
        let logger = env_logger::Builder::new().parse_filters(super::LOG_FILTER).build();
        let on = |target: &str, level: Level| logger.enabled(&Metadata::builder().target(target).level(level).build());
        assert!(!on("matrix_sdk::sync", Level::Info));
        assert!(on("matrix_sdk::sync", Level::Warn));
        assert!(on("beeper_gpui::backend", Level::Info));
        assert!(!on("beeper_gpui::backend", Level::Debug));
    }
    /// An icon the UI names but the build does not embed draws as nothing, with only a log line.
    #[test]
    fn every_icon_the_ui_uses_is_embedded() {
        for source in [
            include_str!("ui.rs"),
            include_str!("ui/appearance.rs"),
            include_str!("ui/block.rs"),
            include_str!("ui/camera.rs"),
            include_str!("ui/caption.rs"),
            include_str!("ui/cards.rs"),
            include_str!("ui/contacts.rs"),
            include_str!("ui/disappear.rs"),
            include_str!("ui/emojipick.rs"),
            include_str!("ui/forward.rs"),
            include_str!("ui/gallery.rs"),
            include_str!("ui/gifs.rs"),
            include_str!("ui/group.rs"),
            include_str!("ui/heart.rs"),
            include_str!("ui/info.rs"),
            include_str!("ui/location.rs"),
            include_str!("ui/mentions.rs"),
            include_str!("ui/menu.rs"),
            include_str!("ui/navigate.rs"),
            include_str!("ui/nick.rs"),
            include_str!("ui/panels.rs"),
            include_str!("ui/pollnew.rs"),
            include_str!("ui/profile.rs"),
            include_str!("ui/receipt.rs"),
            include_str!("ui/rich.rs"),
            include_str!("ui/rooms.rs"),
            include_str!("ui/merged.rs"),
            include_str!("ui/sharein.rs"),
            include_str!("ui/signin.rs"),
            include_str!("ui/verify.rs"),
            include_str!("ui/video.rs"),
            include_str!("ui/viewer.rs"),
            include_str!("ui/voice.rs"),
        ] {
            for name in source.split("IconName::").skip(1) {
                let name: String = name.chars().take_while(char::is_ascii_alphanumeric).collect();
                let mut file = String::new();
                for (ix, c) in name.chars().enumerate() {
                    if (c.is_ascii_uppercase() || c.is_ascii_digit()) && ix > 0 {
                        file.push('-');
                    }
                    file.push(c.to_ascii_lowercase());
                }
                let path = format!("icons/{file}.svg");
                assert!(matches!(Assets.load(&path), Ok(Some(_))), "{path} is used but not embedded");
            }
        }
    }

    #[test]
    fn text_on_every_chat_color_reaches_4_5() {
        for color in super::ChatColor::ALL {
            let Some(fill) = color.fill() else { continue };
            let ratio = super::contrast(fill, super::ink_on(fill));
            assert!(ratio >= 4.5, "{}: {ratio}", color.label());
        }
        assert_eq!(super::ink_on(super::ChatColor::Orange.fill().unwrap()), 0x1a1a1a);
        assert_eq!(super::ink_on(super::ChatColor::Indigo.fill().unwrap()), 0xffffff);
    }

    #[test]
    fn a_chosen_accent_reads_on_both_grounds() {
        for color in super::ChatColor::ALL {
            let Some(fill) = color.fill() else { continue };
            for ground in [0x000000, 0xffffff] {
                let ink = super::lift(fill, ground, 4.5);
                assert!(super::contrast(ink, ground) >= 4.5, "{}: {ink:06x}", color.label());
                let dot = super::lift(fill, ground, 3.);
                assert!(super::contrast(dot, super::ink_on(dot)) >= 4.5, "{}: {dot:06x}", color.label());
            }
        }
        assert_eq!(super::lift(0x734ef3, 0xffffff, 4.5), 0x734ef3);
    }

    #[test]
    fn swipe_icons_reach_4_5_on_their_fill() {
        for (fills, ground) in super::SWIPE.iter().zip([0x000000, 0xffffff]) {
            for fill in fills {
                let ratio = super::contrast(*fill, ground);
                assert!(ratio >= 4.5, "{fill:06x}: {ratio}");
            }
        }
    }

    #[test]
    fn brand_icons_reach_3_on_cards() {
        for (fill, surface) in super::BRAND.into_iter().zip([0x111111, 0xf2f2f2]) {
            let ratio = super::contrast(fill, surface);
            assert!(ratio >= 3., "{fill:06x}: {ratio}");
        }
    }

    #[test]
    fn old_settings_file_loads_with_the_default_color() {
        let old = super::Settings::parse(br#"{"theme":"Light","incognito":false}"#).unwrap();
        assert_eq!((old.theme, old.incognito, old.chat_color), (super::ThemeChoice::Light, false, super::ChatColor::Default));
        assert!(old.stay_connected, "files from before the switch keep the background connection");
        assert!(old.send_typing, "files from before the switch keep sending typing notices");
        assert!(old.enter_sends);
        assert!(old.large_emoji);
        assert!(!old.reduce_motion);
        assert!(!super::Settings::parse(br#"{"send_typing":false,"enter_sends":false,"large_emoji":false,"reduce_motion":true}"#).unwrap().enter_sends);
        assert!(!super::Settings::parse(br#"{"send_typing":false,"enter_sends":false,"large_emoji":false,"reduce_motion":true}"#).unwrap().large_emoji);
        assert!(super::Settings::parse(br#"{"send_typing":false,"enter_sends":false,"large_emoji":false,"reduce_motion":true}"#).unwrap().reduce_motion);
        assert!(!super::Settings::parse(br#"{"stay_connected":false}"#).unwrap().stay_connected);
        let new = super::Settings::parse(br#"{"chat_colour":"Teal"}"#).unwrap();
        assert_eq!(new.chat_color, super::ChatColor::Teal);
    }

    #[test]
    fn emoji_font_choice_round_trips() {
        let dir = std::env::temp_dir().join(format!("beeper-gpui-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut settings = super::Settings::load(&dir);
        assert_eq!(settings.emoji_font, None);
        settings.emoji_font = Some("Test Squares Emoji".into());
        settings.save(&dir);
        assert_eq!(super::Settings::load(&dir), settings);
        settings.emoji_font = None;
        settings.save(&dir);
        assert!(!std::fs::read_to_string(dir.join("settings.json")).unwrap().contains("emoji_font"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn swipe_actions_default_and_round_trip() {
        use crate::ui::rowswipe::SwipeAction;
        let old = super::Settings::parse(br#"{"theme":"Light"}"#).unwrap();
        assert_eq!((old.swipe_left, old.swipe_right), (SwipeAction::Archive, SwipeAction::Unread));
        let mut changed = old.clone();
        (changed.swipe_left, changed.swipe_right) = (SwipeAction::Delete, SwipeAction::None);
        assert_eq!(super::Settings::parse(&serde_json::to_vec(&changed).unwrap()).unwrap(), changed);
    }

    #[test]
    fn incognito_keyboard_defaults_on_and_round_trips() {
        let old = super::Settings::parse(br#"{"theme":"Light"}"#).unwrap();
        assert!(old.incognito_keyboard, "files from before the switch keep the keyboard incognito");
        assert!(old.link_previews);
        let mut changed = old.clone();
        changed.incognito_keyboard = false;
        assert_eq!(super::Settings::parse(&serde_json::to_vec(&changed).unwrap()).unwrap(), changed);
    }

    #[test]
    fn receipt_style_defaults_to_text_and_round_trips() {
        use crate::ui::receipt::ReceiptStyle;
        let old = super::Settings::parse(br#"{"theme":"Light"}"#).unwrap();
        assert_eq!((old.receipts, old.incoming), (ReceiptStyle::Text, crate::ui::receipt::IncomingStatus::OnTap));
        let always = super::Settings { incoming: crate::ui::receipt::IncomingStatus::Always, ..old.clone() };
        assert_eq!(super::Settings::parse(&serde_json::to_vec(&always).unwrap()).unwrap(), always);
        for style in ReceiptStyle::ALL {
            let changed = super::Settings { receipts: style, ..old.clone() };
            assert_eq!(super::Settings::parse(&serde_json::to_vec(&changed).unwrap()).unwrap(), changed);
        }
    }

    #[test]
    fn language_defaults_to_system_and_decides() {
        use crate::i18n::{LanguageChoice::*, decide};
        let old = super::Settings::parse(br#"{"theme":"Light"}"#).unwrap();
        assert_eq!(old.language, System);
        assert_eq!(super::Settings::parse(br#"{"language":"Polish"}"#).unwrap().language, Polish);
        assert!(decide(System, true) && !decide(System, false));
        assert!(decide(Polish, false) && !decide(English, true));
    }
}
