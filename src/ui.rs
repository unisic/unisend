//! One GPUI view: chat layout, composer, timeline, account and navigation state.

use std::collections::{HashMap, HashSet, VecDeque};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Datelike as _, Local, TimeZone as _};
use assets::IconName;
use component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    scroll::ScrollableElement as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    spinner::Spinner,
    tooltip::Tooltip,
    v_flex,
};
use base::{Presence, PresencePhase, Transition, spring, transition};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId};
use crate::i18n::{n_, t, tn, tr};
use tokio::sync::mpsc;

pub(crate) mod appearance;
pub(crate) mod accounts;
mod camera;
mod caption;
pub(crate) use caption::video_frame;
mod cards;
mod download;
mod emojihint;
mod stickers;
pub(crate) mod chatlook;
mod emojipick;
mod contacts;
pub(crate) mod folders;
mod forward;
mod frame;
mod disappear;
mod gallery;
mod heart;
mod location;
mod gifs;
mod mentions;
mod info;
mod group;
mod profile;
mod keys;
mod keynav;
mod linkdraft;
mod block;
mod nick;
mod invite;
mod menu;
mod navigate;
pub(crate) mod motion;
mod mute;
mod merged;
mod panels;
mod pinpad;
mod pins;
mod press;
mod slide;
pub(crate) mod storage;
mod people;
mod pollnew;
mod portable;
mod quiet;
pub(crate) mod receipt;
mod readall;
mod rich;
mod search;
mod sheet;
mod signin;
mod sharein;
mod video;
mod rooms;
mod pending;
mod update;
pub(crate) mod rowswipe;
mod viewer;
mod voice;
mod verify;

use std::path::PathBuf;

use menu::{MenuKind, QUICK_REACTIONS};
use linkdraft::{LinkCard, Made};
use appearance::fs;
use panels::Panel;
use receipt::{Mark, Receipt};

use crate::{Keyboard, Palette};
use crate::bridges::{Flow, Guild, Network, Step};
use crate::backend::{ChatAction, Cmd, forum, Delivery, Diff, Ev, Kind, Media, MediaKind, Msg, OwnRead, Pending, Quote, QuoteState, RoomSummary};

/// A tablet held upright keeps one pane: beside a list, its conversation would be phone-narrow.
const NARROW: f32 = if base::is_mobile() { 840. } else { 720. };
// Metrics; `docs/design.md` gives the reasons.
const ROOM_ROW_H: f32 = 72.;
const AVATAR: f32 = 48.;
/// The account's picture on a row's avatar in the shared inbox.
const ACCOUNT_BADGE: f32 = 16.;
/// The network's mark on a chat's avatar.
const NETWORK_BADGE: f32 = 12.;
/// From the screen edge to content.
const GUTTER: f32 = 16.;
/// Between neighboring things.
const GAP: f32 = 14.;
const BAR_H: f32 = 56.;
const NAV_H: f32 = 64.;
/// Smallest thing a finger is asked to hit.
const TAP: f32 = 44.;
const RADIUS: f32 = 20.;
/// The corners where two bubbles of one run meet.
const JOINED: f32 = 6.;
/// Width of the navigation and of the chat list beside an open chat on a wide window.
const NAV_W: f32 = 210.;
const LIST_W: f32 = 384.;
/// The navigation as icons alone, on a desktop window narrower than `RAIL_BELOW`.
const RAIL_W: f32 = 60.;
/// A tablet's navigation: icons over their labels, Android's navigation rail.
const TABLET_RAIL_W: f32 = 80.;
/// From this width a touch screen's navigation is the rail, also beside one pane (Material's
/// medium width); a phone keeps the bar under the screen.
const MEDIUM: f32 = 600.;
/// Where the labeled navigation would leave the conversation under about 800 wide.
const RAIL_BELOW: f32 = 1400.;
/// Widest a message and a sheet grow on a wide window.
const BUBBLE_W: f32 = 560.;
/// Widest the conversation runs on a wide window; beyond it the pane keeps an even margin.
const THREAD_W: f32 = 920.;
/// Widest a link's preview grows inside a message, and the tallest its picture is shown.
const LINK_W: f32 = 300.;
const LINK_PICTURE_H: f32 = 240.;
/// A link card's side bar and padding, around its picture.
const LINK_INSET: f32 = 24.;
/// Moving GIFs of link previews held at once, each at most `linkprev::MAX_MOVING` (16 MB)
/// decoded; past them a GIF shows still.
const MAX_MOVING_THUMBS: usize = 4;
/// On a phone, the share of the row a message may take.
const BUBBLE_SHARE: f32 = 0.8;
/// What the hover buttons beside a wide bubble take: three of `menu.rs`'s 28px buttons, their gaps and the row's.
const SIDE_ROOM: f32 = 3. * 28. + 2. * 4. + 8.;
const SHEET_W: f32 = 480.;
const SHEET_ROW_H: f32 = 52.;
/// A sheet's rows as a list at the pointer, on a desktop: room for "Move to low priority" in Polish.
const POINTER_SHEET_W: f32 = 320.;
/// How long a finger rests on a chat row before the row shows the press: Android's tap timeout.
const ROW_PRESS_DELAY: std::time::Duration = std::time::Duration::from_millis(100);
/// Sender's picture beside a run of messages in a group.
const SENDER: f32 = 28.;
/// How far a message is swiped sideways to reply to it.
const SWIPE_REPLY: f32 = 56.;
/// A swipe this far that is still moving this fast (px/s) at release replies too.
const SWIPE_FLICK: f32 = 24.;
const SWIPE_SPEED: f32 = 500.;
/// How far a pan goes before it is known to be a swipe or a scroll; until then nothing moves.
const SWIPE_SLOP: f32 = 10.;
/// Past the reply point a swiped message stretches toward this many px further, never reaching it.
const SWIPE_STRETCH: f32 = 120.;
/// Above the compose strip's tallest: its margin, padding and a quote with a picture.
const STRIP_H: f32 = 80.;
/// How far a message's reactions reach up over its bubble.
const REACTION_LAP: f32 = 10.;
/// Joins counted into one line; a longer burst says so of the last hundred.
const MAX_JOINED: usize = 100;
/// The reaction a double tap gives.
const LIKE: &str = QUICK_REACTIONS[0];
/// A pause this long starts a new run of messages, with its own time.
/// How far apart pictures may be sent to be piled as one album, and how far each one under the top
/// peeks out.
const PILE_MS: u64 = 60_000;
const PILE_STEP: f32 = 6.;
const RUN_PAUSE_MS: u64 = 10 * 60 * 1000;
/// How often the others are told again that the user is still writing.
const TYPING_EVERY: std::time::Duration = std::time::Duration::from_secs(4);
/// How long a message sent through a bridge may go without the bridge's word before it is taken
/// as sent: some bridges never give one.
const BRIDGE_WAIT_MS: u64 = 2 * 60 * 1000;
/// Inline thumbnails kept decoded; each is at most 2.6 MB of pixels, so about 50 MB of heap and as
/// much GPU memory at most. A screen shows about 6; scrolling back reads the others from disk.
const MAX_THUMBS: usize = 20;
/// How long after its first page a chat still looks for its first unread row, whose rows may come later.
const SEEK_GRACE: Duration = Duration::from_millis(500);
/// Kept past `MAX_THUMBS` while all of them are on screen (a tall media grid): memory as above, three times.
const MAX_THUMBS_SHOWN: usize = 3 * MAX_THUMBS;
/// A thumbnail drawn this recently counts as on screen.
const THUMB_ON_SCREEN: Duration = Duration::from_secs(1);
/// Room avatars kept, the least recently shown going first: 96 px, about 36 KB decoded each plus
/// its atlas tile, so about 7 MB of heap and as much GPU memory.
const MAX_AVATARS: usize = 200;
/// Images let go of while no frame is drawn (the app in the background) waiting for the next one.
const MAX_RELEASED: usize = 16;
/// Sender pictures kept for the open chat; people past that many keep their initials.
const MAX_FACES: usize = 64;
/// Messages that can be arriving at once; more in one go is a page of history, not news.
const MAX_ARRIVALS: usize = 3;
/// Link and quote pictures fading in at once, at most.
const MAX_THUMB_FADES: usize = 60;
/// A message estimated past this many lines shows its first `SHORT_LINES` and Show more; the
/// estimate takes a line of a paragraph as `LINE_CHARS` characters. Collapsed, a plain body is laid
/// out only up to `SHORT_CHARS`.
const LONG_LINES: usize = 30;
const SHORT_LINES: usize = 20;
const LINE_CHARS: usize = 40;
const SHORT_CHARS: usize = 2000;
/// Long messages opened in full at once in a chat; past that the oldest choice is forgotten.
const MAX_EXPANDED: usize = 64;
/// Reaction badges under a message; the rest are behind "+k".
const MAX_CHIPS: usize = 7;
/// File sizes learnt by downloading, for the open chat.
const MAX_SIZES: usize = 256;
/// Pages of older messages loaded to find a quoted one before giving up.
const SEEK_PAGES: u8 = 5;

/// What the composer's next send does.
#[derive(Clone, PartialEq)]
enum Compose {
    New,
    Reply(String),
    Edit(String),
}

/// Which chats the list holds.
#[derive(Clone, Copy, PartialEq)]
enum View {
    Inbox,
    Archive,
    LowPriority,
}

/// Where the navigation points. Derived from `panel` and `view`, not stored.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Chats,
    Archive,
    Networks,
    Settings,
}

const TABS: [(Tab, &str, IconName); 4] = [
    (Tab::Chats, n_!("Chats"), IconName::MessageCircle),
    (Tab::Archive, n_!("Archive"), IconName::Archive),
    (Tab::Networks, n_!("Networks"), IconName::Waypoints),
    (Tab::Settings, n_!("Settings"), IconName::Settings),
];

#[derive(PartialEq)]
enum Screen {
    Starting,
    Email,
    Code,
    /// Another Matrix homeserver, with a password.
    Matrix,
    Main,
}

pub struct BeeperApp {
    cmd: mpsc::Sender<Cmd>,
    screen: Screen,
    /// Taps on each sign-in sticker; a new count makes it jump again.
    sticker_pops: [u32; signin::STICKERS],
    busy: bool,
    error: Option<SharedString>,
    email: Entity<InputState>,
    code: Entity<InputState>,
    matrix: signin::Form,
    recovery: Entity<InputState>,
    composer: Entity<TextareaState>,
    /// The last frame drew the open chat's composer: typing with nothing focused goes there.
    composer_drawn: bool,
    need_recovery: bool,
    /// The chat list's unlock row shows its field; `recovery_later` puts the row away until the next start.
    recovery_open: bool,
    recovery_later: bool,
    /// A code is being tried; its refusal goes under the field, where the keyboard does not hide it.
    recovering: bool,
    recovery_error: Option<SharedString>,
    /// The connection is lost and being retried.
    offline: bool,
    /// Holds keyboard focus when no input does, so Escape (Android's back) still reaches the app.
    focus: FocusHandle,
    dir: PathBuf,
    settings: crate::Settings,
    /// Settings read from a file, waiting for the user to confirm they replace these.
    pending_settings: Option<portable::Pending>,
    system_reduce_motion: bool,
    emoji: panels::EmojiChoice,
    look: appearance::Look,
    user: Option<OwnedUserId>,
    /// The account is Beeper's, so it has chat networks.
    beeper: bool,
    /// Signed in on Android with the data on this device kept plain, from before encryption.
    unencrypted: bool,
    /// Settings page shown in place of the chat.
    panel: Option<Panel>,
    /// `None` until loaded.
    networks: Option<Vec<Network>>,
    /// The login whose details are shown, as (bridge, login ID).
    account: Option<(String, String)>,
    /// Logins that need signing in again, as (bridge, login name), for the chat list's notice.
    attention: Vec<(String, String)>,
    /// The Discord servers of the account shown, by its login ID.
    guilds: Option<(String, Vec<Guild>)>,
    /// The login being signed in again, in place of adding one.
    relogin: Option<String>,
    /// The sign-in is to unlock Messenger's encrypted history, and whether the bridge asked for the PIN.
    unlock: bool,
    pin_asked: bool,
    /// Ways to sign in to the chosen bridge, when it offers more than one.
    flows: Option<(String, Vec<Flow>)>,
    step: Option<Step>,
    /// Inputs for the current step's fields, by field ID, with their keyboard subscriptions.
    fields: Vec<(String, Entity<InputState>)>,
    field_subs: Vec<Subscription>,
    cookie_paste: Entity<InputState>,
    qr: Option<Arc<Image>>,
    /// A request for the settings pages is in flight.
    working: bool,
    search: Entity<InputState>,
    /// The search field takes the place of the list title.
    searching: bool,
    view: View,
    only_unread: bool,
    /// The Telegram forum whose topics the list shows, by its id (`RoomSummary::forum`).
    forum: Option<String>,
    /// Each forum's row in the list, its shown topics added up; empty while topics are listed apart.
    forum_rows: HashMap<String, forum::Totals>,
    /// Pinned first, then newest first.
    rooms: Vec<RoomSummary>,
    /// The chats in `rooms` of another account of the shared inbox, by its slot; the rest are the
    /// shown account's.
    elsewhere: HashMap<OwnedRoomId, usize>,
    /// The drafts of those accounts, by slot, for their rows.
    their_drafts: HashMap<usize, navigate::Drafts>,
    /// Indices into `rooms` that pass the current view, filter and search.
    shown: Vec<usize>,
    open: Option<OwnedRoomId>,
    /// Rows of the open conversation, mirrored from the backend's timeline.
    msgs: Vec<Msg>,
    /// Who is writing in the open conversation.
    typing: Vec<String>,
    /// Who is writing in each chat, for the list; one entry per chat someone writes in, gone when they stop.
    list_typing: HashMap<OwnedRoomId, Vec<String>>,
    /// How far the user has read the open chat, publicly and at all.
    own_read: OwnRead,
    /// Someone else's message whose status line a tap showed.
    tapped: Option<String>,
    /// The thread of the open chat shown instead of it, by its first message.
    thread: Option<String>,
    /// Long messages of the open chat the user opened in full with Show more.
    expanded: HashSet<String>,
    /// What the typing line said last, drawn while it leaves.
    typing_last: SharedString,
    /// When the others were last told that the user is writing.
    typing_sent: Option<std::time::Instant>,
    /// Row of the newest message.
    tail: Option<usize>,
    /// Inline thumbnails by event ID, oldest first in `thumb_order`.
    thumbs: HashMap<String, Arc<Image>>,
    /// Link previews whose GIF came past `MAX_MOVING_THUMBS`: asked for as stills.
    stills: HashSet<String>,
    thumb_order: VecDeque<String>,
    /// Pictures whose thumbnail failed; a tap asks again.
    thumb_failed: HashSet<String>,
    /// Each kept thumbnail's pixel size, which lays out a picture whose event gives no size or a
    /// wrong one (`true_dims`). Kept and let go with `thumbs`.
    shapes: HashMap<String, (u32, u32)>,
    /// When each kept thumbnail was last drawn: one on screen is never the one let go, else a grid
    /// wider than `MAX_THUMBS` would drop and fetch its own pictures in a loop.
    thumb_drawn: HashMap<String, Instant>,
    /// When a link's or a quote's picture landed, while it fades in; at most `MAX_THUMB_FADES`.
    thumb_at: HashMap<String, Instant>,
    /// Messages whose thumbnail was requested.
    asked: HashSet<String>,
    /// Image shown full-screen; the picture arrives after the overlay opens.
    viewer: Option<(String, Option<Arc<Image>>)>,
    /// Attachments being downloaded to open.
    fetching: HashSet<String>,
    /// Sizes of the open chat's files whose sender gave none, read once they were downloaded.
    sizes: HashMap<String, u64>,
    uploads: usize,
    preview: caption::Preview,
    /// The message whose reactions and actions are showing.
    menu: Option<menu::MessageMenu>,
    /// The text selected when the right button opened the menu, which Copy text copies.
    picked: Option<String>,
    /// A mouse button held on a message, on its way to being a long press.
    press: Option<menu::Press>,
    /// A horizontal pan in progress over a message, with how far it has traveled.
    swipe: Option<Swipe>,
    /// The message a finger let go of, springing back into place since then.
    swipe_back: Option<(String, motion::Glide, Instant)>,
    /// Messages that just arrived at the end of the open chat, at most `2 * MAX_ARRIVALS`.
    arrivals: VecDeque<Arrival>,
    /// When the open chat was opened: what arrives in its first moments is history, not news.
    opened_at: Option<Instant>,
    /// A finger resting on a message's bubble, before it is a long press.
    bubble_press: Option<BubblePress>,
    /// The state last shown under the user's newest message, the one it replaced, and since when.
    status_last: Option<(String, Mark, Option<Mark>, Instant)>,
    /// The message a quote led to, tinted for a moment; the tint's clock starts when it is drawn.
    flash: Option<(String, Option<Instant>)>,
    /// A message being looked for among older ones, with how many more pages it may load.
    seek: Option<(String, u8)>,
    /// The user's reaction just given: message, emoji, and when its badge was first drawn.
    fresh_reaction: Option<(String, String, Option<Instant>)>,
    /// What the compose strip showed last, drawn while it leaves.
    strip_last: Option<(Option<IconName>, SharedString, Quote)>,
    /// Bumped when the strip must go at once (Escape), so it does not play its exit.
    strip_epoch: usize,
    /// The strip closes because its message was sent: it shrinks on the new message's clock.
    strip_sent: bool,
    /// The preview of the first link in the composer, which goes with the message.
    link: Option<LinkCard>,
    /// The link whose preview the user closed: not made again while it stays in the text.
    link_closed: Option<String>,
    /// Waits for typing to pause before the link's page is read.
    link_wait: Option<Task<()>>,
    /// The chat whose actions are showing.
    chat_sheet: Option<OwnedRoomId>,
    /// The chat's sheet lists how long to mute instead of the chat's actions.
    mute_picking: bool,
    /// The chat's sheet shows a message's text to select from (`menu.rs` `select_text`), with the
    /// subscription that keeps the keyboard down for it.
    select_text: Option<(Entity<component::input::TextareaState>, Subscription)>,
    /// Wakes when the soonest timed mute ends.
    mute_timer: Option<Task<()>>,
    /// The sheet came from the open chat's header: what to do inside it, not the list's actions.
    chat_sheet_inside: bool,
    /// Where a mouse opened the chat's or the attach sheet: on a desktop it opens there as a list.
    sheet_at: Option<Point<Pixels>>,
    /// The sheet's chat and its other person's page in their network's app, as `(app, link)`.
    peer_link: Option<(OwnedRoomId, &'static str, String)>,
    blocked: block::Ui,
    /// The attach sheet's photos and videos.
    gallery: gallery::Gallery,
    location: location::Locate,
    poll_form: pollnew::Form,
    gifs: gifs::Picker,
    updates: update::Updates,
    /// The `@` list over the composer.
    mention: mentions::Mentions,
    /// The `:name` list over the composer.
    emoji_hint: emojihint::Hints,
    stickers: stickers::Stickers,
    voice: voice::Voice,
    /// Attachments waiting for the one uploading now, so a batch keeps its order.
    attach_queue: VecDeque<Cmd>,
    attaching: bool,
    keys: keys::Keys,
    /// Received contact cards.
    contacts: contacts::State,
    /// The chat whose sheet is still falling after it closed.
    sheet_last: Option<OwnedRoomId>,
    /// A phone's stacked screens: a chat or deep panel pushed over the list.
    slide: slide::Slide,
    /// Rows displaced or arriving as a new message reorders the chat list.
    fly: slide::Fly,
    rows: rowswipe::RowSwipe,
    /// A finger on the chat list, since when; reordering waits for it to lift.
    finger: Option<Instant>,
    /// The chat list scrolling to its top: when it started and where from.
    to_top: Option<(Instant, f32)>,
    /// The chat list's first rows arrived: it fades in over the skeleton.
    list_in: Option<Instant>,
    /// The first sync of this session has answered.
    synced: bool,
    /// The sync died and waits for the user to start it again.
    sync_stopped: bool,
    chat_motion: sheet::SheetMotion,
    /// The picture still fading out after the viewer closed.
    viewer_last: Option<(String, Option<Arc<Image>>)>,
    zoom: viewer::Zoom,
    find: search::Find,
    storage: storage::Storage,
    /// The reaction under the pointer in the picker.
    picker_hover: Option<usize>,
    emoji_pick: emojipick::Picker,
    emoji_open: Option<emojipick::Target>,
    compose: Compose,
    more: bool,
    loading: bool,
    timeline: ListState,
    drafts: navigate::Drafts,
    /// Nicknames and notes about people, on this device only.
    nicks: nick::People,
    place: navigate::Place,
    rooms_scroll: UniformListScrollHandle,
    keynav: keynav::KeyNav,
    /// Kept here so the settings return to where they were after the lock keypad replaces them.
    settings_scroll: ScrollHandle,
    /// The pages open under the settings list, deepest last: a category, then a choice in it.
    settings_pages: Vec<panels::Page>,
    page_scroll: ScrollHandle,
    /// Room avatars; `None` while loading or when the room has none. At most `MAX_AVATARS`.
    avatars: HashMap<OwnedRoomId, Option<Arc<Image>>>,
    /// When each of `avatars` was last on screen, in `avatar_tick`s: list frames.
    avatar_seen: HashMap<OwnedRoomId, u64>,
    avatar_tick: u64,
    /// Images let go of; their GPU atlas tiles are freed with the next frame.
    released: Released,
    /// The video playing over the window (`video.rs`); Android plays in its own activity instead.
    video: Option<AnyView>,
    /// Pictures of the people writing in the open chat; `None` while loading or when they have
    /// none. At most `MAX_FACES`, 37 kB of pixels each.
    faces: HashMap<OwnedUserId, Option<Arc<Image>>>,
    /// Rooms whose missing or undecryptable preview was already re-read this session.
    peeked: HashSet<OwnedRoomId>,
    /// What another app shared in, and the "Send to" screen for it.
    share: sharein::ShareIn,
    /// Forwarding, selection mode and messages deleted on this device.
    fwd: forward::Forward,
    /// A message's details or who gave its reactions.
    audience: people::People,
    /// Settings' devices and the verification sheet.
    verify: verify::Ui,
    /// The user's own name and picture.
    profile: profile::Ui,
    folders: folders::Ui,
    quiet: quiet::Ui,
    info: info::Info,
    _subs: Vec<Subscription>,
    accounts: accounts::Accounts,
    /// Leaving chats and starting new ones.
    people: rooms::People,
    disappear: disappear::Disappear,
    merged: merged::Ui,
    /// What the open chat's network takes, once read.
    features: Option<(OwnedRoomId, Option<crate::backend::Features>, bool)>,
    /// The open chat's pinned messages, and the one the pinned bar shows next.
    pins: Option<(OwnedRoomId, crate::backend::Pins)>,
    pin_shown: Option<String>,
    /// View-once media the user opened this session, so it is not offered again while the bridge
    /// takes it away; at most `MAX_OPENED_ONCE`.
    opened_once: Vec<String>,
    /// The app PIN's keypad, on the lock screen and in the settings.
    pad: pinpad::Pad,
}

impl BeeperApp {
    pub(crate) fn new(
        mut accounts: accounts::Accounts,
        dir: PathBuf,
        settings: crate::Settings,
        system_reduce_motion: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cookie_paste = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Paste cookies or a cURL command")));
        let updates = update::Updates::load(&dir);
        let email = cx.new(|cx| InputState::new(window, cx).placeholder(t!("you@example.com")));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("123456"));
        let recovery = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Recovery code")));
        // Enter sends and Shift+Enter breaks the line; the Android keyboard's Enter types a newline, as in Signal.
        let composer = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(settings.enter_sends || base::is_mobile()).placeholder(t!("Message")));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Search chats")));
        let emoji_search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Search emoji")));
        let emoji_pick = emojipick::Picker::new(emoji_search.clone(), &dir);
        #[cfg(target_os = "linux")]
        Self::voice_setup(cx);

        crate::ime::follow(&composer, window, cx);
        for input in [&search, &emoji_search] {
            crate::ime::follow(input, window, cx);
        }
        crate::ime::set_incognito(settings.incognito_keyboard);
        crate::watch_insets(window, cx);
        #[cfg(target_os = "android")]
        cx.spawn_in(window, async move |this, cx| {
            loop {
                crate::back_gesture::next().await;
                if this.update_in(cx, |this, window, cx| this.on_back_gesture(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let ui = cx.weak_entity();
        crate::ime::on_picture(move |path, cx| {
            let taken = ui.update(cx, |this, cx| this.open.is_some().then(|| this.attach_paths(vec![path.clone()], cx))).ok().flatten();
            if taken.is_none() {
                crate::share::discard(&path);
            }
        });
        let mut subs = Vec::new();
        let look = appearance::Look::new(&settings, &dir, cx);
        subs.push(cx.subscribe_in(&look.dim, window, |this, _, ev: &appearance::SliderEvent, _, cx| this.dim_changed(ev, cx)));
        for (input, on_enter, keyboard) in [
            (&email, Self::send_code as fn(&mut Self, &mut Window, &mut Context<Self>), Keyboard::Email),
            (&code, Self::submit_code, Keyboard::Key),
            (&recovery, Self::recover, Keyboard::Key),
        ] {
            subs.push(cx.subscribe_in(input, window, move |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => on_enter(this, window, cx),
                other => keyboard_follows(other, keyboard, cx),
            }));
        }
        subs.push(cx.subscribe_in(&composer, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { shift: false, .. } if this.settings.enter_sends || base::is_mobile() => this.send_message(window, cx),
            // The emoji icon focuses the composer for its caret; the panel, not the keyboard, takes the keyboard's place.
            InputEvent::Focus if this.emoji_open == Some(emojipick::Target::Composer) => {}
            other => keyboard_follows(other, Keyboard::Text, cx),
        }));

        let matrix = signin::Form::new(window, cx, &mut subs);
        let share = sharein::ShareIn::new(window, cx, &mut subs);
        let verify = verify::Ui::new(window, cx, &mut subs);
        let profile = profile::Ui::new(window, cx, &mut subs);
        let folders = folders::Ui::new(settings.folder.clone(), window, cx, &mut subs);
        let quiet = quiet::Ui::new(window, cx, &mut subs);
        let find = search::Find::new(window, cx, &mut subs);
        subs.push(cx.subscribe_in(&cookie_paste, window, |_, _, ev: &InputEvent, _, cx| keyboard_follows(ev, Keyboard::Key, cx)));
        subs.push(cx.subscribe_in(&composer, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) && this.composer_changed(cx) {
                this.typed(cx);
                this.mention_typed(cx);
                this.emoji_hint_typed(cx);
                this.voice_typed(cx);
                this.link_typed(cx);
            }
        }));
        subs.push(cx.subscribe_in(&emoji_search, window, |_, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => cx.notify(),
            other => keyboard_follows(other, Keyboard::Text, cx),
        }));
        subs.push(cx.subscribe_in(&search, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => {
                this.refilter(cx);
                this.find_everywhere(cx);
            }
            other => keyboard_follows(other, Keyboard::Text, cx),
        }));

        // Ahead of the focused field, which binds Up to its caret and would never let it reach the app.
        let me = cx.weak_entity();
        subs.push(cx.intercept_keystrokes(move |e, window, cx| {
            if base::is_mobile() {
                return;
            }
            let key = &e.keystroke;
            let modifiers = &key.modifiers;
            // Ctrl+Enter (Command+Enter on macOS) sends when Enter is set to add a line.
            let send_with_modifier = key.key == "enter" && modifiers.secondary(cx) && modifiers.number_of_modifiers() == 1;
            let handled = me.update(cx, |this, cx| {
                if send_with_modifier && !this.settings.enter_sends && this.composer.read(cx).focus_handle(cx).is_focused(window) {
                    this.send_message(window, cx);
                    true
                } else {
                    this.shortcut(key, window, cx)
                }
            }).unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        }));
        subs.push(cx.observe_window_appearance(window, |_, window, cx| crate::sync_theme(Some(window), cx)));
        subs.push(cx.observe_global_in::<Tapped>(window, |this, window, cx| match cx.global::<Tapped>().clone() {
            Tapped::Chat(link) => this.offer_chat(&link, window, cx),
            Tapped::Check { url, shown } => this.ask_link(url, shown, cx),
        }));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            crate::FOREGROUND.store(active, std::sync::atomic::Ordering::Relaxed);
            if !active {
                this.drafts.save();
                crate::backend::save_search();
            }
            if active {
                // The unlock watch stopped while the app was away; the system's prompt may pass meanwhile.
                if this.settings.lock.mode != crate::applock::LockMode::Off {
                    crate::applock::watch(cx);
                }
                // The animation setting may have changed while the app was away.
                if this.settings.reduce_motion {
                    cx.set_reduce_motion(true);
                } else {
                    motion::follow_system(cx);
                }
                this.follow_platform_language(window, cx);
                let was_open = this.open.clone();
                this.open_from_notification(cx);
                // Messages that came to the open chat while the window was away are read now that it
                // is back (another chat opened here is read as it opens); the lock's screen reads them
                // once passed.
                if this.open.as_ref().is_some_and(|id| was_open.as_ref() == Some(id)) {
                    this.place.check_seen = true;
                }
                this.take_share(Some(window), cx);
                this.publish_share_targets();
                this.update_returned(cx);
                this.check_update_if_due(cx);
                if this.synced {
                    this.unmute_due(true, cx);
                }
                // Android 15 ends the service after 6 hours a day in the background; being in front resets that.
                if this.user.is_some() && this.settings.stay_connected {
                    crate::stay_connected(true);
                }
            }
        }));

        let timeline = ListState::new(0, ListAlignment::Bottom, px(800.));
        let weak = cx.entity().downgrade();
        timeline.set_scroll_handler(move |ev, _, cx| {
            if ev.visible_range.start == 0 {
                let _ = weak.update(cx, |this, cx| this.load_older(cx));
            }
            // Deferred: the list is borrowed while it calls this handler.
            let again = weak.clone();
            cx.defer(move |cx| {
                let _ = again.update(cx, |this, cx| this.scrolled(cx));
            });
        });

        accounts.listen(cx);
        let cmd = accounts.cmd();
        let fwd = forward::Forward::new(window, cx);

        // Plain until the backend says otherwise: a sealed install has no plain drafts to find.
        let drafts = navigate::Drafts::load(&crate::accounts::dir(&dir, accounts.active()), crate::vault::Seal::Plain);
        let nicks = nick::People::load(&crate::accounts::dir(&dir, accounts.active()), crate::vault::Seal::Plain);
        Self {
            cmd,
            screen: Screen::Starting,
            sticker_pops: [0; signin::STICKERS],
            busy: false,
            error: None,
            email,
            code,
            matrix,
            recovery,
            composer,
            composer_drawn: false,
            need_recovery: false,
            recovery_open: false,
            recovery_later: false,
            recovering: false,
            recovery_error: None,
            offline: false,
            focus: cx.focus_handle(),
            dir,
            system_reduce_motion,
            pending_settings: None,
            emoji: Default::default(),
            look,
            settings,
            user: None,
            beeper: true,
            unencrypted: false,
            panel: None,
            networks: None,
            account: None,
            attention: Vec::new(),
            guilds: None,
            relogin: None,
            unlock: false,
            pin_asked: false,
            flows: None,
            step: None,
            fields: Vec::new(),
            field_subs: Vec::new(),
            cookie_paste,
            qr: None,
            working: false,
            search,
            searching: false,
            view: View::Inbox,
            only_unread: false,
            forum: None,
            forum_rows: HashMap::new(),
            rooms: Vec::new(),
            elsewhere: HashMap::new(),
            their_drafts: HashMap::new(),
            shown: Vec::new(),
            open: None,
            msgs: Vec::new(),
            typing: Vec::new(),
            list_typing: HashMap::new(),
            own_read: OwnRead::default(),
            tapped: None,
            thread: None,
            expanded: HashSet::new(),
            typing_last: SharedString::default(),
            typing_sent: None,
            tail: None,
            thumbs: HashMap::new(),
            stills: HashSet::new(),
            thumb_at: HashMap::new(),
            thumb_order: VecDeque::new(),
            thumb_failed: HashSet::new(),
            shapes: HashMap::new(),
            thumb_drawn: HashMap::new(),
            asked: HashSet::new(),
            viewer: None,
            fetching: HashSet::new(),
            sizes: HashMap::new(),
            uploads: 0,
            preview: caption::Preview::new(window, cx),
            menu: None,
            picked: None,
            press: None,
            swipe: None,
            swipe_back: None,
            arrivals: VecDeque::new(),
            opened_at: None,
            flash: None,
            seek: None,
            fresh_reaction: None,
            strip_last: None,
            strip_sent: false,
            link: None,
            link_closed: None,
            link_wait: None,
            bubble_press: None,
            status_last: None,
            strip_epoch: 0,
            chat_sheet: None,
            mute_picking: false,
            select_text: None,
            mute_timer: None,
            chat_sheet_inside: false,
            sheet_at: None,
            peer_link: None,
            blocked: block::Ui::default(),
            gallery: gallery::Gallery::default(),
            location: location::Locate::default(),
            poll_form: pollnew::Form::default(),
            gifs: gifs::Picker::default(),
            updates,
            mention: mentions::Mentions::default(),
            emoji_hint: emojihint::Hints::default(),
            stickers: stickers::Stickers::default(),
            voice: voice::Voice::default(),
            attach_queue: VecDeque::new(),
            attaching: false,
            keys: Default::default(),
            contacts: contacts::State::default(),
            sheet_last: None,
            slide: slide::Slide::default(),
            fly: slide::Fly::default(),
            rows: rowswipe::RowSwipe::default(),
            finger: None,
            to_top: None,
            list_in: None,
            synced: false,
            sync_stopped: false,
            chat_motion: sheet::SheetMotion::default(),
            viewer_last: None,
            zoom: viewer::Zoom::default(),
            find,
            storage: Default::default(),
            picker_hover: None,
            emoji_pick,
            emoji_open: None,
            faces: HashMap::new(),
            compose: Compose::New,
            more: false,
            loading: false,
            timeline,
            rooms_scroll: UniformListScrollHandle::new(),
            keynav: keynav::KeyNav::new(cx),
            settings_scroll: ScrollHandle::new(),
            settings_pages: Vec::new(),
            page_scroll: ScrollHandle::new(),
            drafts,
            nicks,
            place: navigate::Place::default(),
            avatars: HashMap::new(),
            avatar_seen: HashMap::new(),
            avatar_tick: 0,
            released: Released::default(),
            video: None,
            peeked: HashSet::new(),
            share,
            fwd,
            audience: people::People::default(),
            verify,
            profile,
            folders,
            quiet,
            info: info::Info::default(),
            _subs: subs,
            accounts,
            people: Default::default(),
            disappear: disappear::Disappear::default(),
            merged: merged::Ui::default(),
            features: None,
            pins: None,
            pin_shown: None,
            opened_once: Vec::new(),
            pad: Default::default(),
        }
    }

    fn send(&mut self, cmd: Cmd, cx: &mut Context<Self>) -> bool {
        let ok = self.cmd.try_send(cmd).is_ok();
        if !ok {
            self.error = Some(t!("Still working on the previous request, try again").into());
        }
        cx.notify();
        ok
    }

    fn on_event(&mut self, ev: Ev, cx: &mut Context<Self>) {
        match ev {
            Ev::NeedLogin => {
                // Signed out, here or by the server: the session is gone, and the app lock with it.
                // A server sign-out skips the settings button, so the connection, notices and share targets end here too.
                // Another account signed in keeps them; an account being added is not signed in yet.
                let alone = !self.accounts.others_signed_in();
                if alone {
                    crate::background(false);
                }
                if !crate::vault::signed_in(&self.account_dir()) {
                    if alone && self.settings.lock.mode != crate::applock::LockMode::Off {
                        crate::applock::pin::clear(&self.dir);
                        self.set_lock(Some(crate::applock::LockMode::Off), None, None, cx);
                    }
                    // The backend removed the file; what is in memory must not write it back.
                    self.drafts = navigate::Drafts::load(&self.account_dir(), crate::vault::Seal::Plain);
                    self.nicks = nick::People::load(&self.account_dir(), crate::vault::Seal::Plain);
                    self.unencrypted = false;
                }
                (self.panel, self.networks, self.user) = (None, None, None);
                self.attention.clear();
                self.rooms.clear();
                self.refilter(cx);
                self.close_room(cx);
                self.screen = Screen::Matrix;
                self.busy = false;
            }
            Ev::LoginMethods(methods) => self.on_login_methods(methods),
            Ev::SignInPage { url, back } => self.on_sign_in_page(url, back, cx),
            Ev::CodeSent => {
                self.screen = Screen::Code;
                self.busy = false;
                self.error = None;
            }
            ev @ (Ev::Networks(_) | Ev::Attention(_) | Ev::Guilds(..) | Ev::Flows(..) | Ev::LoginStep(_) | Ev::PanelFailed) => self.on_panel_event(ev, cx),
            Ev::Ready { user, beeper, seal } => {
                self.beeper = beeper;
                self.sync_stopped = false;
                self.unencrypted = cfg!(target_os = "android") && crate::vault::layout(&self.account_dir()) == crate::vault::Layout::Legacy;
                if seal.sealed() {
                    self.drafts = navigate::Drafts::load(&self.account_dir(), seal.clone());
                    self.nicks = nick::People::load(&self.account_dir(), seal);
                    self.nicks.rename(&mut self.rooms);
                }
                crate::background(true);
                crate::stay_connected(self.settings.stay_connected);
                // The app may have been started by a tap on a notification.
                self.open_from_notification(cx);
                self.load_hidden(&user);
                self.user = Some(user);
                self.send(Cmd::Incognito(self.settings.incognito), cx);
                self.send(Cmd::Keep(self.settings.media.keep), cx);
                let l = &self.settings.lock;
                crate::applock::configure(l.mode, l.timeout_secs(), l.secure);
                self.screen = Screen::Main;
                self.busy = false;
                self.error = None;
                self.matrix.waiting = None;
                self.take_share(None, cx);
                self.check_update_if_due(cx);
            }
            Ev::NeedRecovery(need) => {
                if self.need_recovery && !need {
                    // Keys just arrived: re-read what was shown as undecryptable.
                    self.peeked.clear();
                    if let Some(id) = self.open.take() {
                        self.open_room(id, cx);
                    }
                    // The device is verified now and keeps the code: its page says so at once.
                    if self.panel == Some(Panel::Settings) {
                        self.load_devices(cx);
                    }
                }
                self.need_recovery = need;
                self.busy = false;
                self.recovering = false;
            }
            Ev::Avatar(id, bytes) => {
                // One evicted while it loaded is asked for again when it is shown.
                if let (Some(slot), Some(format)) = (self.avatars.get_mut(&id), image_format(&bytes)) {
                    *slot = Some(Arc::new(Image::from_bytes(format, bytes)));
                }
            }
            Ev::Face(user, bytes) => {
                // Asked for by the chat that is open now, not by one closed meanwhile.
                if let (Some(slot), Some(format)) = (self.faces.get_mut(&user), image_format(&bytes)) {
                    *slot = Some(Arc::new(Image::from_bytes(format, bytes)));
                }
            }
            Ev::ThumbFailed(id) => {
                // Bounded as `asked` is: ids of the open chat, cleared with it.
                if self.asked.contains(&id) {
                    self.thumb_failed.insert(id);
                    cx.notify();
                }
            }
            Ev::Thumb(id, bytes) => {
                // Late answers for a chat that was closed meanwhile are dropped.
                if let (true, Some(format)) = (self.asked.contains(&id), image_format(&bytes)) {
                    if format == ImageFormat::GIF && self.thumbs.values().filter(|i| i.format == ImageFormat::GIF).count() >= MAX_MOVING_THUMBS {
                        // Asked again, as a still.
                        self.asked.remove(&id);
                        if self.stills.len() >= MAX_THUMBS * 4 {
                            self.stills.clear();
                        }
                        self.stills.insert(id);
                        return;
                    }
                    // The header only: no pixels are decoded.
                    if let Some(shape) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok()) {
                        self.shapes.insert(id.clone(), shape);
                    }
                    self.thumbs.insert(id.clone(), Arc::new(Image::from_bytes(format, bytes)));
                    // A fade is over in `ENTER`; only those still running are kept.
                    self.thumb_at.retain(|_, at| at.elapsed() < motion::ENTER);
                    if (id.ends_with("#link") || id.ends_with("#quote")) && self.thumb_at.len() < MAX_THUMB_FADES {
                        self.thumb_at.insert(id.clone(), Instant::now());
                    }
                    self.thumb_order.push_back(id);
                    while self.thumb_order.len() > MAX_THUMBS {
                        // The screen's own pictures stay, up to `MAX_THUMBS_SHOWN`.
                        let on_screen = self.thumb_order.front().and_then(|old| self.thumb_drawn.get(old)).is_some_and(|at| at.elapsed() < THUMB_ON_SCREEN);
                        if on_screen && self.thumb_order.len() <= MAX_THUMBS_SHOWN {
                            break;
                        }
                        let Some(old) = self.thumb_order.pop_front() else { break };
                        self.thumb_drawn.remove(&old);
                        self.shapes.remove(&old);
                        // Forgetting the request lets it load again when scrolled back to.
                        self.asked.remove(&old);
                        if let Some(image) = self.thumbs.remove(&old) {
                            self.released.push(image, cx);
                        }
                    }
                }
            }
            Ev::Viewed(id, bytes) => self.viewed(id, bytes),
            Ev::ViewFailed(id, error) => self.view_failed(&id, error, cx),
            Ev::Fetched(id, path) => {
                self.fetching.remove(&id);
                let media = self.msgs.iter().find(|m| m.id == id).and_then(|m| m.media.as_ref()).or_else(|| self.info_media(&id));
                let sizeless = media.is_some_and(|media| media.size.is_none_or(|s| s == 0));
                if sizeless && let Some(len) = path.as_ref().and_then(|path| std::fs::metadata(path).ok()).map(|meta| meta.len()).filter(|&len| len > 0) {
                    if self.sizes.len() >= MAX_SIZES {
                        self.sizes.clear();
                    }
                    self.sizes.insert(id.clone(), len);
                }
                if let Some(path) = path.filter(|path| !self.voice_fetched(&id, path, cx)) {
                    let media = self.msgs.iter().find(|m| m.id == id).and_then(|m| m.media.as_ref()).or_else(|| self.info_media(&id)).cloned();
                    let app = cx.entity().downgrade();
                    if let Some(player) = media.as_ref().and_then(|media| video::open(&path, media, app, cx)) {
                        self.stop_player();
                        self.video = Some(player);
                        cx.notify();
                    } else if !media.as_ref().is_some_and(|media| video::play(&path, media)) {
                        let mime = media.as_ref().and_then(|media| media.mime.clone());
                        // On desktop a file lands in Downloads, as a browser's would, and opens from there.
                        #[cfg(not(target_os = "android"))]
                        if let Some(name) = media.filter(|m| m.kind == MediaKind::File).map(|m| m.name) {
                            let copy = cx.background_spawn(async move { crate::download(&path, &name).map_err(|e| (e, path)) });
                            cx.spawn(async move |_, cx| {
                                let path = copy.await.unwrap_or_else(|(e, path)| {
                                    log::warn!("download: {e}");
                                    path
                                });
                                cx.update(|cx| crate::open_file(cx, &path, mime.as_deref()));
                            })
                            .detach();
                        } else {
                            crate::open_file(cx, &path, mime.as_deref());
                        }
                        #[cfg(target_os = "android")]
                        crate::open_file(cx, &path, mime.as_deref());
                    }
                }
            }
            Ev::Attached => {
                self.uploads = self.uploads.saturating_sub(1);
                self.attaching = false;
                self.next_attach(cx);
            }
            Ev::OfferMp4 { room, path, reply_to, caption, why } => self.ask_mp4(room, path, reply_to, caption, why, cx),
            Ev::LinkPreview(url, draft) => {
                if let Some(link) = self.link.as_mut().filter(|l| l.url == url && matches!(l.made, Made::Reading)) {
                    link.made = match draft {
                        Some(d) => Made::Shown {
                            title: if d.title.is_empty() { d.site.clone().into() } else { d.title.into() },
                            site: d.site.into(),
                            picture: d.picture.and_then(|bytes| image_format(&bytes).map(|format| Arc::new(Image::from_bytes(format, bytes)))),
                        },
                        None => Made::Nothing,
                    };
                    cx.notify();
                }
            }
            Ev::Rooms(changed) => {
                // A chat both accounts are in is the shown one's.
                for r in &changed {
                    self.elsewhere.remove(&r.id);
                }
                self.merge_rooms(changed, cx);
            }
            Ev::MergeLimit(limit) => self.on_merge_limit(limit, cx),
            Ev::RoomGone(id) if self.elsewhere.contains_key(&id) => {}
            Ev::RoomGone(id) => {
                self.list_typing.remove(&id);
                self.rooms.retain(|r| r.id != id);
                // A merged chat gone gives its chats their rows back.
                self.fold_unions(cx);
                self.rooms.sort_unstable_by_key(|r| (!r.pinned, std::cmp::Reverse(r.ts)));
                self.refilter(cx);
                if self.open.as_ref() == Some(&id) {
                    self.close_room(cx);
                }
            }
            Ev::Timeline { room, diffs } => {
                if self.open.as_ref() != Some(&room) {
                    return;
                }
                // Rows added at the end, with what stood there before and the messages among them.
                let mut ends = Vec::new();
                for diff in diffs {
                    if let Diff::Set { index, value } = &diff
                        && let Some(old) = self.msgs.get(*index)
                    {
                        // The user's message reached the server: its transaction ID became the event's.
                        if let Some(arrival) = self.arrivals.iter_mut().find(|a| a.id == old.id) {
                            arrival.id = value.id.clone();
                        }
                        if let Some((on, ..)) = self.status_last.as_mut().filter(|(on, ..)| *on == old.id) {
                            *on = value.id.clone();
                        }
                        // An edit that swapped the file: its picture is asked for again, from the new URL.
                        if let (Some(was), Some(now)) = (&old.media, &value.media)
                            && !was.same_files(now)
                        {
                            self.asked.remove(&old.id);
                            self.thumb_failed.remove(&old.id);
                            self.thumb_order.retain(|k| *k != old.id);
                            self.shapes.remove(&old.id);
                            if let Some(image) = self.thumbs.remove(&old.id) {
                                self.released.push(image, cx);
                            }
                        }
                    }
                    let len_before = self.msgs.len();
                    match crate::backend::apply(&mut self.msgs, diff) {
                        Some((old, new)) => {
                            if old.start == len_before && old.is_empty() {
                                let added = &self.msgs[old.start..old.start + new];
                                let ids: Vec<String> = added.iter().filter(|m| m.kind == Kind::Message).map(|m| m.id.clone()).collect();
                                ends.push((len_before, new, ids));
                            }
                            self.timeline.splice(old, new);
                        }
                        None => self.timeline.reset(self.msgs.len()),
                    }
                }
                let appended = ends.iter().map(|(_, new, _)| new).sum();
                let open_for = self.opened_at.map_or(Duration::ZERO, |at| at.elapsed());
                let now = Instant::now();
                for (len_before, new, ids) in ends {
                    // Scrolled up, the user does not see the end: nothing there moves.
                    if arrived(len_before, appended, open_for) && !self.place.away {
                        self.arrivals.extend(ids.into_iter().map(|id| Arrival { id, at: now, height: None, since: None }));
                    }
                    self.count_missed(len_before, new);
                }
                self.seek_unread(false);
                self.place.check_seen = true;
                self.name_readers();
                if let Some((id, _)) = self.seek.as_ref().filter(|(id, _)| self.msgs.iter().any(|m| &m.id == id)) {
                    let id = id.clone();
                    self.reveal(&id, cx);
                }
                self.arrivals.retain(|a| now.duration_since(a.at) < Duration::from_secs(1));
                while self.arrivals.len() > 2 * MAX_ARRIVALS {
                    self.arrivals.pop_front();
                }
            }
            Ev::Paged { room, more } => {
                if self.open.as_ref() != Some(&room) {
                    return;
                }
                (self.loading, self.more) = (false, more);
                // The page's rows come on their own channel and may land after this: the first
                // unread one is looked for a moment longer before the chat counts as read to the end.
                if self.place.seek_unread {
                    let (room, opened) = (room.clone(), self.opened_at);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SEEK_GRACE).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.open.as_ref() == Some(&room) && this.opened_at == opened && this.place.seek_unread {
                                this.seek_unread(true);
                                this.place.seek_unread = false;
                                this.place.check_seen = true;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                self.place.check_seen = true;
                if let Some((id, pages)) = self.seek.take() {
                    if self.msgs.iter().any(|m| m.id == id) {
                        self.reveal(&id, cx);
                    } else if more && pages > 1 {
                        self.seek = Some((id, pages - 1));
                        self.load_older(cx);
                    } else if more && pages > 0 {
                        self.error = Some(t!("That message is further back than this app looks.").into());
                    } else if !more {
                        // The last page's rows can arrive after this; they are looked through then.
                        self.seek = Some((id, 0));
                    }
                }
            }
            Ev::ListTyping { room, names } => {
                if names.is_empty() {
                    self.list_typing.remove(&room);
                } else {
                    self.list_typing.insert(room, names);
                }
            }
            Ev::Typing { room, names } => {
                if self.open.as_ref() != Some(&room) {
                    return;
                }
                self.typing = names;
            }
            Ev::OwnRead { room, read } => {
                if self.open.as_ref() == Some(&room) {
                    self.own_read = read;
                }
            }
            Ev::Online(online) => {
                self.offline = !online;
                if online && self.synced {
                    self.unmute_due(true, cx);
                }
            }
            Ev::Synced => {
                self.synced = true;
                self.unmute_due(true, cx);
            }
            Ev::SyncStopped => self.sync_stopped = true,
            Ev::Exported(id, path, what) => self.exported(id, path, what, cx),
            Ev::Error(e) => {
                self.row_return(cx);
                // While offline the banner already says the server cannot be reached.
                let quiet = self.offline && !self.recovering && e.contains(crate::backend::UNREACHABLE);
                let e = (!quiet).then(|| crate::backend::told(&e).into());
                if std::mem::take(&mut self.recovering) { self.recovery_error = e } else { self.error = e }
                self.busy = false;
                self.loading = false;
                // A browser sign-in that failed is over; the backend has let it go.
                if self.screen == Screen::Matrix {
                    self.matrix.waiting = None;
                }
            }
            Ev::Contact(id, cards) => self.contacts.keep(id, cards),
            Ev::People(answer) => self.on_people(answer, cx),
            Ev::Gifs { query, page, found } => self.on_gifs(query, page, found),
            Ev::GifPreview(url, bytes) => self.on_gif_preview(url, bytes),
            Ev::Uploaded => self.uploads = self.uploads.saturating_sub(1),
            Ev::Members { room, list } => self.members_arrived(room, list, cx),
            Ev::EditHistory { id, versions } => self.edits_arrived(id, versions, cx),
            Ev::Stickers { room, packs } => self.stickers_arrived(room, packs, cx),
            Ev::StickerThumb(url, bytes) => self.sticker_thumb(url, bytes, cx),
            Ev::Forwarded(chats) => self.forwarded(chats, cx),
            ev @ (Ev::Devices(_) | Ev::DevicesFailed(_) | Ev::Verify(_) | Ev::Identities(..) | Ev::SignOutStep(_) | Ev::RecoveryCode(_)) => self.on_verify_event(ev, cx),
            Ev::Disappear { room, setting } => self.on_disappear(room, setting),
            Ev::Features { room, features, moderate } => {
                if self.open.as_ref() == Some(&room) {
                    self.features = Some((room, features, moderate));
                } else if self.open_lanes().contains(&room) && self.merged.lanes.len() < crate::backend::union::MAX_MEMBERS {
                    // A merged chat's composer and menus take what the chat they act on takes.
                    if self.merged.target.as_ref() == Some(&room) {
                        self.features = self.open.clone().map(|open| (open, features.clone(), moderate));
                    }
                    self.merged.lanes.insert(room, (features, moderate));
                }
            }
            Ev::Pins { room, pins } => self.on_pins(room, pins),
            Ev::Info(room, details) => self.info_details(room, *details, cx),
            Ev::Group { room, change } => self.group_changed(room, change, cx),
            Ev::Candidates { room, list } => self.candidates_arrived(room, list, cx),
            Ev::MemberIds(user, ids) => self.member_ids(user, ids, cx),
            Ev::Profile(profile) => self.profile_arrived(profile, cx),
            Ev::Update(step) => self.on_update(step),
            Ev::EmojiSet(step) => self.emoji_fetched(step, cx),
            Ev::Blocked(list) => self.blocked_arrived(list, cx),
            Ev::Peer(room, user) => self.peer_arrived(room, user, cx),
            Ev::PeerIds(room, ids) => {
                if self.chat_sheet.as_ref() == Some(&room) {
                    let network = self.rooms.iter().find(|r| r.id == room).and_then(|r| r.network.as_deref());
                    self.peer_link = crate::backend::profile_link(network, &ids).map(|(app, url)| (room, app, url));
                    cx.notify();
                }
            }
            Ev::InfoItems { room, items, scanned, done } => self.info_items(room, items, scanned, done, cx),
            Ev::Storage(usage) => self.storage_usage(usage),
            Ev::Found { room, query, filter, hits } => self.found(room, query, filter, hits, cx),
            // `account_event` takes it, for every account.
            Ev::SettingsAsked { .. } => {}
            Ev::SettingsArrived(raw) => self.settings_arrived(&raw),
            Ev::Handoff(step) => self.storage.sync.lan = Some(step),
        }
        cx.notify();
    }

    fn send_code(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().trim().to_string();
        if email.is_empty() || self.busy {
            return;
        }
        self.error = None;
        self.busy = self.send(Cmd::SendCode(email), cx);
    }

    fn submit_code(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let code = self.code.read(cx).value().trim().to_string();
        if code.is_empty() || self.busy {
            return;
        }
        self.error = None;
        self.busy = self.send(Cmd::SubmitCode(code), cx);
    }

    fn recover(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let key = self.recovery.read(cx).value().trim().to_string();
        if key.is_empty() || self.busy {
            return;
        }
        (self.error, self.recovery_error) = (None, None);
        self.busy = self.send(Cmd::Recover(key), cx);
        self.recovering = self.busy;
    }

    fn paste_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match crate::paste(cx) {
            Some(text) => self.recovery.update(cx, |r, cx| r.set_value(text.trim(), window, cx)),
            None => self.error = Some(t!("The clipboard has no text").into()),
        }
        cx.notify();
    }

    fn list_at_top(&self) -> bool {
        self.rooms_scroll.0.borrow().base_handle.offset().y >= px(-1.)
    }

    /// A touch counts as lifted after a few seconds even if its end was never seen.
    fn finger_down(&self) -> bool {
        self.finger.is_some_and(|at| at.elapsed() < Duration::from_secs(3))
    }

    /// Takes chats new or changed into the list, which moves its rows into their new places.
    fn merge_rooms(&mut self, mut changed: Vec<RoomSummary>, cx: &mut Context<Self>) {
        for r in &changed {
            self.nicks.arrived(&r.id);
        }
        self.nicks.rename(&mut changed);
        mute::keep_archived(&mut changed, self.settings.keep_muted_archived);
        let calm = !slide::Fly::quiet(changed.len()) && !cx.reduce_motion() && !self.rooms.is_empty() && self.list_at_top() && !self.finger_down();
        let before = calm.then(|| slide::snapshot(&self.shown, &self.rooms));
        let first = self.rooms.is_empty();
        let mut by_id: HashMap<_, _> = self.rooms.drain(..).map(|r| (r.id.clone(), r)).collect();
        by_id.extend(changed.into_iter().map(|r| (r.id.clone(), r)));
        self.rooms = by_id.into_values().collect();
        self.fold_unions(cx);
        self.rooms.sort_unstable_by_key(|r| (!r.pinned, std::cmp::Reverse(r.ts)));
        self.refilter(cx);
        if first && !self.rooms.is_empty() {
            self.list_in = Some(Instant::now());
        }
        if let Some(change) = before.and_then(|b| slide::reorder(&b, &slide::snapshot(&self.shown, &self.rooms))) {
            self.fly.start(change, ROOM_ROW_H);
        }
        self.publish_share_targets();
        if self.settings.mute_ends_of(self.accounts.active()).is_some_and(|ends| !ends.is_empty()) {
            self.unmute_due(false, cx);
        }
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        // The archive is its own tab and ignores the chips; elsewhere the chip says which section and filter.
        let pick = if self.view == View::Archive { folders::Pick::All } else { self.effective_pick() };
        if self.view != View::Archive {
            (self.view, self.only_unread) = (if pick == folders::Pick::LowPriority { View::LowPriority } else { View::Inbox }, pick == folders::Pick::Unread);
        }
        // A forum whose last topic is gone closes.
        if self.forum.as_ref().is_some_and(|f| !self.rooms.iter().any(|r| r.forum.as_ref() == Some(f))) {
            self.forum = None;
        }
        let passes = |r: &RoomSummary| {
            // A merged chat stands for its chats; one past the plan's limit is not shown.
            if self.merged.folded.hidden.contains(&r.id) {
                return false;
            }
            // A search looks through every section.
            if !query.is_empty() {
                return r.name.to_lowercase().contains(&query);
            }
            // An open forum lists all its topics, whatever the section and the chip.
            if let Some(forum) = &self.forum {
                return r.forum.as_ref() == Some(forum) && !replaced(&self.rooms, r);
            }
            in_view(self.view, r) && (!self.only_unread || r.is_unread()) && self.in_folder(&pick, r) && !replaced(&self.rooms, r)
        };
        // Outside a forum and a search, a forum is one row: its newest topic, standing for them all.
        let grouped = query.is_empty() && self.forum.is_none();
        let mut forum_rows: HashMap<String, forum::Totals> = HashMap::new();
        let mut shown = Vec::new();
        for (ix, r) in self.rooms.iter().enumerate().filter(|(_, r)| passes(r)) {
            if grouped && let Some(f) = &r.forum {
                if let Some(totals) = forum_rows.get_mut(f) {
                    totals.add(r);
                    continue;
                }
                forum_rows.insert(f.clone(), forum::Totals::of(r));
            }
            shown.push(ix);
        }
        (self.shown, self.forum_rows) = (shown, forum_rows);
        cx.notify();
    }

    /// Menu of what can be done to a chat; shared by the row's context menu and the chat header.
    /// Room pictures just asked for; past `MAX_AVATARS` the least recently shown are let go.
    fn asked_avatars(&mut self, ids: Vec<OwnedRoomId>, cx: &mut App) {
        for id in ids {
            self.avatar_seen.insert(id.clone(), self.avatar_tick);
            self.avatars.insert(id, None);
        }
        while self.avatars.len() > MAX_AVATARS {
            let Some(old) = self.avatars.keys().min_by_key(|id| self.avatar_seen.get(*id).copied().unwrap_or(0)).cloned() else { break };
            self.avatar_seen.remove(&old);
            if let Some(Some(image)) = self.avatars.remove(&old) {
                self.released.push(image, cx);
            }
        }
    }

    /// Asks the backend for avatars and previews of rows that just became visible.
    /// Uses at most half the command channel so user actions always fit.
    fn fetch_rows(&mut self, range: std::ops::Range<usize>, cx: &mut App) {
        self.avatar_tick += 1;
        for &ix in &self.shown[range.clone()] {
            if let Some(seen) = self.avatar_seen.get_mut(&self.rooms[ix].id) {
                *seen = self.avatar_tick;
            }
        }
        if self.cmd.capacity() < self.cmd.max_capacity() / 2 {
            return;
        }
        let rows: Vec<&RoomSummary> = self.shown[range].iter().map(|&ix| &self.rooms[ix]).collect();
        let avatars: Vec<_> = rows.iter().filter(|r| !self.avatars.contains_key(&r.id)).map(|r| r.id.clone()).collect();
        let previews: Vec<_> = rows
            .iter()
            .filter(|r| !self.peeked.contains(&r.id))
            .filter(|r| r.preview.as_deref().is_none_or(|p| !self.need_recovery && p.ends_with(crate::backend::utd())))
            .map(|r| r.id.clone())
            .collect();
        for (sender, avatars) in self.by_account(avatars) {
            if sender.try_send(Cmd::Avatars(avatars.clone())).is_ok() {
                self.asked_avatars(avatars, cx);
            }
        }
        for (sender, previews) in self.by_account(previews) {
            if sender.try_send(Cmd::Previews(previews.clone())).is_ok() {
                self.peeked.extend(previews);
            }
        }
    }

    /// Tells the others that the user is writing, every few seconds while they are, and when
    /// they stop.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let Some(room) = self.open.clone() else { return };
        let writing = !self.composer.read(cx).value().is_empty() && self.settings.send_typing && !self.settings.incognito;
        let fresh = self.typing_sent.is_some_and(|at| at.elapsed() < TYPING_EVERY);
        if writing != self.typing_sent.is_some() || writing && !fresh {
            self.typing_sent = writing.then(std::time::Instant::now);
            // Not worth an error when the channel is busy: the next keystroke tries again.
            let _ = self.cmd.try_send(Cmd::Typing(room, writing));
        }
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Enter picks from the list on a keyboard; on a phone the list is tapped and Send sends.
        if self.mention.open() && !base::is_mobile() {
            self.pick_mention(self.mention.selected, window, cx);
            return;
        }
        if self.emoji_hint.open() && !base::is_mobile() {
            self.pick_emoji_hint(self.emoji_hint.selected, window, cx);
            return;
        }
        let body = self.composer.read(cx).value().trim().to_string();
        let Some(room) = self.open.clone() else { return };
        let (reply_to, edit) = match self.compose.clone() {
            Compose::New => (None, None),
            Compose::Reply(id) => (Some(id), None),
            Compose::Edit(id) => (None, Some(id)),
        };
        // Files waiting in the tray go with what is typed, even nothing; an edit is sent on its own.
        let tray = edit.is_none() && self.tray_room() == Some(&room);
        if (body.is_empty() && !tray) || self.text_limit(cx).is_some_and(|(len, max)| len > max) {
            return;
        }
        let sent = if tray {
            self.send_tray(body, reply_to, window, cx)
        } else {
            let mentions = self.picked_mentions(cx);
            let preview = self.link.as_ref().filter(|l| l.room == room && edit.is_none() && matches!(l.made, Made::Shown { .. }) && body.contains(&l.url)).map(|l| l.url.clone());
            let with_preview = preview.is_some();
            let sent = self.send(Cmd::Send { room: room.clone(), body, reply_to, edit, mentions, preview }, cx);
            if sent {
                self.uploads += usize::from(with_preview);
            }
            sent
        };
        if sent {
            self.close_link(false, cx);
            self.link_closed = None;
            self.strip_sent = matches!(self.compose, Compose::Reply(_));
            self.compose = Compose::New;
            self.jump_to_newest(cx);
            // `set_value` emits no change, so the draft would outlive the message it became.
            self.composer.update(cx, |c, cx| c.set_value("", window, cx));
            self.drafts.set(&room, "");
        }
    }

    fn start_compose(&mut self, compose: Compose, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &compose {
            Compose::Edit(id) => self.msgs.iter().find(|m| &m.id == id).map(|m| m.body.clone()).unwrap_or_default(),
            _ => String::new(),
        };
        if matches!(compose, Compose::Edit(_)) || matches!(self.compose, Compose::Edit(_)) {
            self.composer.update(cx, |c, cx| c.set_value(text, window, cx));
        }
        self.compose = compose;
        self.close_menu(cx);
        self.composer.update(cx, |c, cx| c.focus(window, cx));
        cx.notify();
    }

    /// Escape, which is also Android's back gesture: undoes the innermost thing on screen.
    /// Returns whether there was anything to undo. A new branch ahead of the chat's pop belongs
    /// in `back_pops_chat` too, or the back gesture would slide the chat away under it.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let narrow = frame::viewport(window).width < px(NARROW);
        if self.verify_back(cx) {
            return true;
        }
        if self.share.open {
            self.close_share(cx);
        } else if self.viewer.is_some() && self.menu_open() {
            // The viewer's right-click menu goes before the viewer.
            self.close_menu(cx);
        } else if self.viewer.is_some() {
            // Android's back is a gesture and animates; a desktop's Escape is a key and does not.
            self.dismiss_viewer(base::is_mobile(), cx);
        } else if self.close_confirm(cx) || self.close_delete(cx) {
        } else if self.preview.open() && !caption::tray() {
            self.close_preview(true, window, cx);
        } else if self.menu_open() {
            self.close_menu(cx);
        } else if self.close_people(cx) {
        } else if self.chat_sheet.take().is_some() || std::mem::take(&mut self.gallery.menu) || std::mem::take(&mut self.keys.open) {
            cx.notify();
        } else if self.location.open {
            self.close_location(cx);
        } else if self.close_poll_form(cx) || self.close_forward_sheet(cx) {
        } else if self.gallery.open {
            self.close_gallery(cx);
        } else if self.gifs_open() {
            self.close_gifs(cx);
        } else if self.close_tone_menu(cx) {
        } else if self.emoji_open.is_some() {
            // The emoji panel and the mention list are part of the chat, under every sheet.
            self.close_emoji(cx);
        } else if self.mention.open() {
            self.mention.close();
            cx.notify();
        } else if self.emoji_hint.open() {
            self.emoji_hint.close();
            cx.notify();
        } else if self.selection_back(cx) {
        } else if self.info_open() {
            self.close_info(cx);
        } else if self.compose != Compose::New {
            self.strip_epoch += 1;
            self.start_compose(Compose::New, window, cx);
        } else if self.panel.is_some() {
            self.slide.jump = !cfg!(target_os = "android");
            // Beside the categories the one shown is no level of its own: Escape leaves Settings as from its list.
            let leave = !narrow && self.panel == Some(Panel::Settings) && self.settings_pages.len() == 1;
            self.back(cx);
            if leave && self.panel == Some(Panel::Settings) && self.settings_pages.is_empty() {
                self.panel = None;
            }
        } else if self.find.open {
            self.close_find(window, cx);
        } else if self.searching {
            self.set_searching(false, window, cx);
        } else if self.thread.is_some() {
            self.switch_thread(None, cx);
        } else if narrow && self.open.is_some() {
            if cfg!(target_os = "android") {
                self.pop_room(cx);
            } else {
                self.slide.jump = true;
                self.close_room(cx);
                cx.notify();
            }
        } else if self.forum.is_some() {
            self.close_forum(cx);
        } else if matches!(self.screen, Screen::Email | Screen::Matrix) && self.leave_sign_in(window, cx) {
        } else if self.screen == Screen::Email {
            self.screen = Screen::Matrix;
            self.error = None;
            cx.notify();
        } else {
            return false;
        }
        true
    }

    /// The picture stays in `viewer_last` while it fades out; `render` frees it after.
    fn close_viewer(&mut self, cx: &mut Context<Self>) {
        if let Some(closed) = self.viewer.take()
            && let Some((_, Some(image))) = self.viewer_last.replace(closed)
        {
            self.released.push(image, cx);
        }
        self.drop_near(cx);
        cx.notify();
    }

    /// A kept thumbnail is being drawn: it goes last in line to be let go.
    pub(super) fn drew_thumb(&mut self, key: &str) {
        if !self.thumbs.contains_key(key) {
            return;
        }
        self.thumb_drawn.insert(key.to_owned(), Instant::now());
        if let Some(ix) = self.thumb_order.iter().position(|k| k == key)
            && ix + 1 != self.thumb_order.len()
            && let Some(k) = self.thumb_order.remove(ix)
        {
            self.thumb_order.push_back(k);
        }
    }

    /// Requests the thumbnail of a message that is being drawn. Like `fetch_rows`, leaves half
    /// the command channel to user actions.
    fn want_thumb(&mut self, ix: usize) {
        self.prefetch(ix);
        let m = &self.msgs[ix];
        let pictured = m.media.as_ref().filter(|media| !media.once && matches!(media.kind, MediaKind::Image | MediaKind::Sticker | MediaKind::Video) && self.may_download(&m.id, media));
        let linked = m.link.as_ref().and_then(|link| link.image.as_ref());
        let quoted = m.reply.as_ref().and_then(|q| q.media.as_ref()).filter(|media| matches!(media.kind, MediaKind::Image | MediaKind::Sticker | MediaKind::Video));
        let wanted: Vec<(String, Media)> = pictured
            .map(|media| {
                let mut media = media.clone();
                media.looped &= !self.stills.contains(&m.id);
                (m.id.clone(), media)
            })
            .into_iter()
            .chain(linked.map(|image| {
                let key = link_key(&m.id);
                let mut image = image.clone();
                image.looped &= !self.stills.contains(&key);
                (key, image)
            }))
            .chain(quoted.map(|media| (quote_key(&m.id), media.clone())))
            .collect();
        for (key, media) in wanted {
            self.drew_thumb(&key);
            if self.asked.contains(&key) || self.cmd.capacity() < self.cmd.max_capacity() / 2 {
                continue;
            }
            if self.cmd.try_send(Cmd::Thumbs(vec![(key.clone(), media)])).is_ok() {
                self.asked.insert(key);
            }
        }
    }

    /// Asks once for the picture of whoever wrote this message.
    /// Show more: the message opens in full where it is.
    fn expand(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.expanded.len() >= MAX_EXPANDED {
            self.expanded.clear();
        }
        self.expanded.insert(id.to_owned());
        if let Some(ix) = self.msgs.iter().position(|m| m.id == id) {
            self.timeline.remeasure_items(ix..ix + 1);
        }
        cx.notify();
    }

    fn want_face(&mut self, from: OwnedUserId) {
        if self.faces.contains_key(&from) || self.faces.len() >= MAX_FACES || self.cmd.capacity() < self.cmd.max_capacity() / 2 {
            return;
        }
        let Some(room) = self.open.clone() else { return };
        if self.cmd.try_send(Cmd::Face(room, from.clone())).is_ok() {
            self.faces.insert(from.clone(), None);
        }
    }

    /// A tap on an attachment: pictures open full-screen, videos on Android in the app's player,
    /// everything else in the system's app.
    /// A tap on view-once media: a picture opens once and the bridge is told; nothing else opens.
    fn open_once(&mut self, id: String, media: Media, cx: &mut Context<Self>) {
        let Some(room) = self.open.clone() else { return };
        if media.kind != MediaKind::Image || self.opened_once.contains(&id) {
            return;
        }
        if self.send(Cmd::View(id.clone(), media), cx) {
            self.viewer = Some((id.clone(), None));
            self.open_zoom(cx);
            if self.opened_once.len() >= MAX_OPENED_ONCE {
                self.opened_once.remove(0);
            }
            self.opened_once.push(id.clone());
            let _ = self.cmd.try_send(Cmd::ViewedOnce(room, id));
            cx.notify();
        }
    }

    /// What stands in a bubble for view-once media.
    fn render_once(&self, m: &Msg, media: &Media, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let opened = self.opened_once.contains(&m.id);
        let (id, owned) = (m.id.clone(), media.clone());
        let label = match (opened, media.kind) {
            (true, _) => t!("Opened"),
            (false, MediaKind::Image) => t!("View-once photo"),
            (false, _) => t!("View-once video"),
        };
        h_flex()
            .id(SharedString::from(format!("{}-once", m.id)))
            .gap(px(8.))
            .py(px(6.))
            .items_center()
            .text_size(fs(15.))
            .text_color(p.muted)
            .child(Icon::new(IconName::EyeOff).size_4().text_color(p.faint))
            .child(label)
            .when(!opened && media.kind == MediaKind::Image, |el| {
                el.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_once(id.clone(), owned.clone(), cx);
                }))
            })
            .into_any_element()
    }

    fn open_media(&mut self, id: String, media: Media, cx: &mut Context<Self>) {
        if self.download_anyway(&id, &media, cx) {
            return;
        }
        // A failed thumbnail is asked for again with the tap.
        if self.thumb_failed.remove(&id) {
            self.asked.remove(&id);
        }
        if matches!(media.kind, MediaKind::Image | MediaKind::Sticker) {
            if self.send(Cmd::View(id.clone(), media), cx) {
                self.viewer = Some((id, None));
                self.open_zoom(cx);
            }
        } else if !self.fetching.contains(&id) && self.send(Cmd::Fetch(id.clone(), media), cx) {
            self.fetching.insert(id);
        }
    }

    fn attach(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if gallery::enabled() {
            self.open_gallery(cx);
        } else {
            (self.gallery.menu, self.sheet_at) = (true, Some(at));
            cx.notify();
        }
    }

    /// The system's picker, for documents and for anything on desktop.
    fn attach_file(&mut self, cx: &mut Context<Self>) {
        let picked = crate::pick_file(cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = picked.await else { return };
            let _ = this.update(cx, |this, cx| this.attach_paths(vec![path], cx));
        })
        .detach();
    }

    /// Files for the open chat, from the picker, a drop or a paste.
    fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(room) = self.open.clone().filter(|_| !paths.is_empty()) else { return };
        let reply_to = match std::mem::replace(&mut self.compose, Compose::New) {
            Compose::Reply(id) => Some(id),
            _ => None,
        };
        self.uploads += paths.len();
        self.queue_attach(room, paths, reply_to, cx);
    }

    /// Ctrl+V of a picture or of copied files: they go out as attachments. Text is the field's.
    fn paste_files(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_clipboard(gpui::ClipboardKind::Standard) else { return false };
        let (mut paths, mut images) = (Vec::new(), Vec::new());
        for entry in item.into_entries() {
            match entry {
                ClipboardEntry::ExternalPaths(copied) => paths.extend(copied.paths().iter().filter(|p| p.is_file()).cloned()),
                ClipboardEntry::Image(image) => images.push(image),
                ClipboardEntry::String(_) => {}
            }
        }
        if paths.is_empty() && images.is_empty() {
            return false;
        }
        let dir = self.account_dir().join(crate::backend::PASTED);
        cx.spawn(async move |this, cx| {
            let saved = cx.background_spawn(async move { save_pasted(&dir, images) }).await;
            let _ = this.update(cx, |this, cx| this.attach_paths(paths.into_iter().chain(saved).collect(), cx));
        })
        .detach();
        true
    }

    /// `room` is the width a bubble has for its content.
    /// `radius` is a picture's corner, concentric with the bubble around it.
    fn render_media(&self, m: &Msg, media: &Media, room: f32, caption_w: f32, radius: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if media.once {
            return self.render_once(m, media, cx);
        }
        if let Some(card) = self.contact_card(m, media, room, cx) {
            return card;
        }
        let (id, owned) = (m.id.clone(), media.clone());
        let open = cx.listener(move |this, _: &ClickEvent, _, cx| {
            // Not a tap on the bubble as well.
            cx.stop_propagation();
            this.open_media(id.clone(), owned.clone(), cx);
        });
        // Lighter than either kind of bubble it may sit in.
        let raised = cx.theme().foreground.opacity(0.1);
        if drawn_as_picture(media) {
            // The picture's own shape, within what a bubble may take.
            let (w, h) = picture_size(media, room, caption_w);
            let thumb = self.thumbs.get(&m.id).cloned();
            let video = media.kind == MediaKind::Video;
            // A bridged GIF that loops in place (`backend/video.rs`): no play mark, a tap opens it.
            let moving = video && thumb.as_ref().is_some_and(|image| image.format == ImageFormat::GIF);
            // Fades in when it loads; one already loaded is there at once. Left out while the
            // viewer draws this picture over its place, which stays as the slot it lands in.
            let arrived = transition((SharedString::from(m.id.clone()), "in"), if thumb.is_some() { 1. } else { 0. }, Transition::new(motion::THUMB_IN).easing(motion::EASE_OUT), window, cx);
            let alpha = if self.zoom.covers(&m.id) { 0. } else { arrived };
            // Where the viewer flies this picture from and back to: its bounds as painted each frame.
            let probe = matches!(media.kind, MediaKind::Image | MediaKind::Sticker).then(|| {
                let (weak, id) = (cx.entity().downgrade(), m.id.clone());
                let radius = if media.kind == MediaKind::Sticker { 0. } else { radius };
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        // The viewer is laid out in the app's area, not the window.
                        let home = Bounds { origin: frame::local(window, bounds.origin), size: bounds.size };
                        let _ = weak.update(cx, |this, _| this.zoom.seen(&id, home, radius));
                        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                            if phase.bubble() && e.button == MouseButton::Left && hitbox.is_hovered(window) {
                                let _ = weak.update(cx, |this, _| this.zoom.pressed(&id, home, radius));
                            }
                        });
                    },
                )
                .absolute()
                .inset_0()
            });
            return div()
                .id(SharedString::from(format!("{}-media", m.id)))
                .relative()
                .w(px(w))
                .h(px(h))
                .rounded(px(radius))
                .overflow_hidden()
                // A sticker stands free once it is there.
                .when(media.kind != MediaKind::Sticker || thumb.is_none(), |el| el.bg(raised))
                .cursor_pointer()
                .on_click(open)
                .children(probe)
                .map(|el| match thumb {
                    Some(image) if media.kind == MediaKind::Sticker => el.child(img(image).size_full().object_fit(ObjectFit::Contain).opacity(alpha)),
                    // The ring keeps a dark picture's edge from melting into the ground.
                    Some(image) => el.child(img(image).size_full().rounded(px(radius)).object_fit(ObjectFit::Cover).opacity(alpha)).child(
                        div().absolute().inset_0().rounded(px(radius)).border_1().border_color(Palette::of(cx).text.opacity(0.1)).opacity(alpha),
                    ),
                    None if !self.may_download(&m.id, media) => el.child(
                        v_flex().size_full().gap_1().items_center().justify_center().opacity(0.7).child(Icon::new(IconName::Download).size_6()).children(
                            media.size.filter(|&s| s > 0).filter(|_| !video).map(|size| div().text_size(fs(12.)).font_features(tabular()).child(file_size(size))),
                        ),
                    ),
                    None if self.thumb_failed.contains(&m.id) => {
                        let p = Palette::of(cx);
                        el.bg(p.warning_bg).child(
                            v_flex().size_full().gap_1().items_center().justify_center().text_color(p.warning).child(Icon::new(IconName::CircleAlert).size_6()).child(
                                div().text_size(fs(13.)).font_weight(FontWeight::MEDIUM).child(t!("Not available")),
                            ),
                        )
                    }
                    None => el.child(
                        div().size_full().flex().items_center().justify_center().opacity(0.5).child(
                            Icon::new(if video { IconName::Video } else { IconName::Image }).size_6(),
                        ),
                    ),
                })
                .when(moving, |el| {
                    el.child(
                        div()
                            .absolute()
                            .left_2()
                            .bottom_2()
                            .px_1p5()
                            .rounded_full()
                            .bg(gpui::black().opacity(0.55))
                            .text_color(gpui::white())
                            .text_size(fs(11.))
                            .child("GIF"),
                    )
                })
                .when(video && !moving, |el| {
                    el.child(
                        div().absolute().inset_0().flex().items_center().justify_center().child(
                            div()
                                .size(px(44.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(gpui::black().opacity(0.55))
                                .text_color(gpui::white())
                                .map(|el| {
                                    if self.fetching.contains(&m.id) {
                                        el.child(Spinner::new().color(gpui::white()))
                                    } else {
                                        el.child(Icon::new(IconName::Play).size_5())
                                    }
                                }),
                        ),
                    )
                    .children(media.duration.map(|d| {
                        div()
                            .absolute()
                            .left_2()
                            .bottom_2()
                            .px_1p5()
                            .rounded_full()
                            .bg(gpui::black().opacity(0.55))
                            .text_color(gpui::white())
                            .text_size(fs(11.))
                            .child(length(d))
                    }))
                })
                .into_any_element();
        }
        if matches!(media.kind, MediaKind::Voice | MediaKind::Audio) {
            return self.render_voice(m, media, cx);
        }
        let icon = match media.kind {
            MediaKind::Voice => IconName::Mic,
            MediaKind::Audio => IconName::Music,
            MediaKind::Video => IconName::Video,
            _ => IconName::File,
        };
        let detail = if self.fetching.contains(&m.id) {
            t!("Downloading…").to_owned()
        } else {
            // A sender may give no size, or 0: then it shows once the file was downloaded, or not at all.
            match (media.duration, media.size.filter(|&s| s > 0).or_else(|| self.sizes.get(&m.id).copied())) {
                (Some(d), _) => length(d),
                (None, Some(size)) => file_size(size),
                (None, None) => String::new(),
            }
        };
        h_flex()
            .id(SharedString::from(format!("{}-media", m.id)))
            .gap_2()
            .max_w(px(260.))
            .cursor_pointer()
            .on_click(open)
            .child(
                div()
                    .size(px(40.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(raised)
                    .child(Icon::new(icon).size_5()),
            )
            .child(
                v_flex()
                    .min_w_0()
                    // Two lines, so a long file name keeps its extension in sight more often.
                    .child(div().line_clamp(2).text_ellipsis().text_size(fs(15.)).line_height(fs(20.)).child(match media.kind {
                        MediaKind::Voice => t!("Voice message").to_owned(),
                        _ => media.name.clone(),
                    }))
                    .when(!detail.is_empty(), |el| el.child(div().text_size(fs(12.)).font_features(tabular()).opacity(0.7).child(detail))),
            )
            .into_any_element()
    }

    /// What the open chat's network takes; everything until its bridge has said otherwise.
    fn caps(&self) -> &crate::backend::Features {
        self.published().unwrap_or(&crate::backend::Features::ALL)
    }

    /// The open chat's features as its bridge publishes them; `None` without a bridge or until read.
    fn published(&self) -> Option<&crate::backend::Features> {
        self.features.as_ref().filter(|(room, ..)| self.open.as_ref() == Some(room)).and_then(|(_, f, _)| f.as_ref())
    }

    /// What the chat holding message `id` takes: in a merged chat, that message's own chat.
    fn caps_for(&self, id: &str) -> &crate::backend::Features {
        match self.msgs.iter().find(|m| m.id == id).and_then(|m| m.lane.as_ref()) {
            Some(lane) => self.merged.lanes.get(lane).and_then(|(f, _)| f.as_ref()).unwrap_or(&crate::backend::Features::ALL),
            None => self.caps(),
        }
    }

    /// The user may delete other people's messages in the open chat: a moderator of a plain Matrix
    /// chat. A bridge would only hide them on Matrix, so a bridged chat never offers it.
    fn moderates(&self) -> bool {
        self.features.as_ref().is_some_and(|(room, _, moderate)| self.open.as_ref() == Some(room) && *moderate) && self.open_network().is_none()
    }

    /// The composer's characters and the network's limit, when the chat has one.
    fn text_limit(&self, cx: &App) -> Option<(usize, usize)> {
        let max = self.published().map_or(0, |f| f.max_text);
        (max > 0).then(|| (self.composer.read(cx).value().chars().count(), max))
    }

    /// The open chat's network, by its bridge's name.
    fn open_network(&self) -> Option<&str> {
        self.open.as_ref().and_then(|id| self.rooms.iter().find(|r| &r.id == id)).and_then(|r| r.network.as_deref())
    }

    /// Adds the reaction, or removes it when it is already ours.
    fn toggle_reaction(&mut self, target: &str, key: &str, cx: &mut Context<Self>) {
        let Some(room) = self.open.clone() else { return };
        self.close_menu(cx);
        // The SDK takes a reaction back only by its exact key; the user's own may lack or carry U+FE0F.
        let own = self.msgs.iter().find(|m| m.id == target).and_then(|m| m.reactions.iter().find(|r| r.own && menu::same_emoji(&r.key, key)));
        let adding = own.is_none();
        if adding && !self.caps_for(target).reacts_with(key) {
            self.error = Some(t!("This chat does not take that reaction").into());
            cx.notify();
            return;
        }
        let key = own.map_or(key, |r| r.key.as_str()).to_owned();
        if adding {
            self.fresh_reaction = Some((target.to_owned(), key.clone(), None));
        }
        self.send(Cmd::React { room, target: target.to_owned(), key }, cx);
    }

    /// Desktop: the window closed while the app runs on. A closing window is not always told it
    /// went to the background first.
    #[cfg(not(target_os = "android"))]
    pub(crate) fn hidden(&mut self, cx: &mut Context<Self>) {
        crate::FOREGROUND.store(false, std::sync::atomic::Ordering::Relaxed);
        // Nothing records or plays without a window.
        self.stop_voice(cx);
        self.drafts.save();
        crate::backend::save_search();
        // Desktop shows no auto-lock choice: leaving locks at once, as Android's "Immediately".
        if self.settings.lock.mode != crate::applock::LockMode::Off {
            crate::applock::lock();
        }
    }

    /// Opens the chat a tapped notification was for.
    pub(crate) fn open_from_notification(&mut self, cx: &mut Context<Self>) {
        // Kept for later while the one account is not ready; another account's chat switches to it.
        if self.screen != Screen::Main && !self.accounts.others_signed_in() {
            return;
        }
        let Some(chat) = crate::pending_chat() else { return };
        let (slot, room) = crate::accounts::split(&chat);
        match OwnedRoomId::try_from(room) {
            Ok(id) => self.open_account_chat(slot, id, cx),
            Err(e) => log::warn!("notification chat: {e}"),
        }
    }

    fn open_room(&mut self, id: OwnedRoomId, cx: &mut Context<Self>) {
        if let Some(&slot) = self.elsewhere.get(&id) {
            return self.open_account_chat(slot, id, cx);
        }
        self.slide.leaving = None;
        if self.open.as_ref() == Some(&id) {
            // The chat picked again while one of its threads is shown leads back to the chat.
            if self.thread.is_some() {
                self.switch_thread(None, cx);
            }
            return;
        }
        self.close_room(cx);
        self.panel = None;
        // A topic opened from elsewhere (a notification, a search) leads back to its forum.
        let forum = self.rooms.iter().find(|r| r.id == id).and_then(|r| r.forum.clone());
        if forum.is_some() && forum != self.forum {
            self.forum = forum;
            self.refilter(cx);
        }
        self.open = Some(id.clone());
        self.opened_at = Some(Instant::now());
        self.show_draft(Some(&id));
        self.loading = self.send(Cmd::Open(id), cx);
        self.seed_target(cx);
    }

    /// Shows a thread of the open chat in its place (`root`, the thread's first message), or the
    /// chat again (`None`). The rows start over as for another chat; the draft stays the chat's.
    fn switch_thread(&mut self, root: Option<String>, cx: &mut Context<Self>) {
        let Some(room) = self.open.clone() else { return };
        self.close_room(cx);
        self.open = Some(room.clone());
        self.opened_at = Some(Instant::now());
        self.show_draft(Some(&room));
        self.thread = root.clone();
        self.loading = self.send(root.map_or(Cmd::Open(room.clone()), |root| Cmd::OpenThread(room, root)), cx);
        cx.notify();
    }

    fn open_forum(&mut self, forum: String, cx: &mut Context<Self>) {
        self.forum = Some(forum);
        self.rooms_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.refilter(cx);
    }

    fn close_forum(&mut self, cx: &mut Context<Self>) {
        self.forum = None;
        self.refilter(cx);
    }

    fn close_room(&mut self, cx: &mut Context<Self>) {
        self.slide.leaving = None;
        self.emoji_open = None;
        self.close_gallery(cx);
        self.close_gifs(cx);
        self.mention = mentions::Mentions::default();
        self.emoji_hint.close();
        self.close_link(false, cx);
        self.link_closed = None;
        self.stop_voice(cx);
        self.end_info();
        if let Some(room) = self.open.take() {
            if self.typing_sent.take().is_some() {
                let _ = self.cmd.try_send(Cmd::Typing(room, false));
            }
            self.send(Cmd::Close, cx);
        }
        self.msgs.clear();
        self.typing.clear();
        self.asked.clear();
        self.stills.clear();
        self.forget_stickers(cx);
        self.thumb_order.clear();
        self.thumb_failed.clear();
        self.thumb_drawn.clear();
        self.shapes.clear();
        self.thumb_at.clear();
        for (_, image) in self.thumbs.drain() {
            self.released.push(image, cx);
        }
        self.close_viewer(cx);
        self.fetching.clear();
        self.sizes.clear();
        (self.swipe, self.swipe_back, self.flash, self.seek, self.fresh_reaction, self.strip_last) = (None, None, None, None, None, None);
        (self.bubble_press, self.status_last, self.tapped, self.thread) = (None, None, None, None);
        (self.pins, self.pin_shown) = (None, None);
        self.expanded.clear();
        self.own_read = OwnRead::default();
        self.arrivals.clear();
        for image in self.faces.drain().filter_map(|(_, image)| image) {
            self.released.push(image, cx);
        }
        (self.menu, self.press, self.chat_sheet) = (None, None, None);
        self.close_people(cx);
        self.find.close();
        self.compose = Compose::New;
        self.timeline.reset(0);
        self.keynav.msg = None;
        self.drafts.save();
        self.show_draft(None);
        self.more = false;
        self.loading = false;
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        if self.more && !self.loading && self.open.is_some() {
            self.loading = self.send(Cmd::LoadOlder, cx);
        }
    }

    fn render_login(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_code = self.screen == Screen::Code;
        let (title, hint, input, label) = if on_code {
            (t!("Check your email"), t!("Enter the code from the email."), &self.code, t!("Sign in"))
        } else {
            (t!("Sign in with Beeper"), t!("We will email you a sign-in code."), &self.email, t!("Send code"))
        };
        let p = Palette::of(cx);
        sign_in_screen(
            "login-screen",
                v_flex()
                    .w_full()
                    .max_w(px(360.))
                    .gap(px(GAP))
                    .child(sign_in_brand(cx))
                    .child(sign_in_heading(title, hint, cx))
                    .child(Input::new(input).large())
                    .child(
                        Button::new("login-submit")
                            .primary()
                            .h(px(TAP))
                            .label(label)
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if on_code { this.submit_code(window, cx) } else { this.send_code(window, cx) }
                            })),
                    )
                    .when(on_code, |el| {
                        el.child(Button::new("login-back").ghost().label(t!("Use a different email")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.screen = Screen::Email;
                                this.error = None;
                                cx.notify();
                            }),
                        ))
                    })
                    .when(!on_code, |el| {
                        el.child(Button::new("login-matrix").h(px(TAP)).label(t!("Use a Matrix server instead")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.screen = Screen::Matrix;
                                this.error = None;
                                cx.notify();
                            }),
                        ))
                    })
                    .children(self.back_to_accounts(cx))
                    .children(self.error.clone().map(|e| div().text_size(fs(14.)).text_color(p.negative).child(e))),
            self.render_stickers(window, cx),
        )
    }

    fn tab(&self) -> Tab {
        match (self.panel, self.view) {
            (Some(Panel::Settings), _) => Tab::Settings,
            (Some(Panel::NewChat), _) => Tab::Chats,
            (Some(_), _) => Tab::Networks,
            (None, View::Archive) => Tab::Archive,
            (None, _) => Tab::Chats,
        }
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        // Chats is the new chat's tab too, yet pressing it there goes back to the list.
        if tab == self.tab() && self.panel != Some(Panel::NewChat) {
            if tab == Tab::Settings && !self.settings_pages.is_empty() {
                self.settings_pages.clear();
                cx.notify();
            }
            if tab == Tab::Chats && self.forum.is_some() {
                self.close_forum(cx);
                return;
            }
            if tab == Tab::Chats && !self.searching {
                self.to_top = Some((Instant::now(), f32::from(self.rooms_scroll.0.borrow().base_handle.offset().y)));
                cx.notify();
            }
            return;
        }
        if self.searching {
            self.set_searching(false, window, cx);
        }
        match tab {
            Tab::Chats | Tab::Archive => {
                self.cancel_login(cx);
                self.panel = None;
                self.only_unread = false;
                self.forum = None;
                self.set_view(if tab == Tab::Archive { View::Archive } else { View::Inbox }, cx);
            }
            Tab::Networks => self.open_panel(Panel::Networks, cx),
            Tab::Settings => self.open_panel(Panel::Settings, cx),
        }
        cx.notify();
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.refilter(cx);
    }

    /// The keys a desktop chat app answers, as listed in `keys::SHORTCUTS`.
    fn shortcut(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let locked = self.settings.lock.mode != crate::applock::LockMode::Off && crate::applock::is_locked();
        // The video player over the window takes its own keys, Escape among them.
        if self.screen != Screen::Main || locked || self.video.is_some() {
            return false;
        }
        let Some(act) = keys::find(k) else { return false };
        // The chat the keys act on: the one in view, not one under Settings.
        let chat = self.open.clone().filter(|_| self.panel.is_none());
        let room = chat.as_ref().and_then(|id| self.rooms.iter().find(|r| &r.id == id));
        match act {
            keys::Act::Search => self.set_searching(true, window, cx),
            keys::Act::NewChat => self.open_new_chat(window, cx),
            keys::Act::PrevChat | keys::Act::NextChat => self.step_chat(act == keys::Act::NextChat, false, cx),
            keys::Act::PrevUnread | keys::Act::NextUnread => self.step_chat(act == keys::Act::NextUnread, true, cx),
            keys::Act::FindInChat if chat.is_some() => self.open_find(window, cx),
            keys::Act::Settings => self.set_tab(Tab::Settings, window, cx),
            keys::Act::Emoji if chat.is_some() && !self.published().is_some_and(|f| !f.post) => {
                // The picker hangs over the button the pointer would have pressed.
                self.emoji_pick.at = self.emoji_pick.button.get();
                self.toggle_emoji_panel(window, cx);
            }
            keys::Act::Archive | keys::Act::MarkUnread => {
                let Some((id, room)) = chat.zip(room) else { return false };
                let [unread, _, _, archive, _] = chat_actions(room);
                let action = if act == keys::Act::Archive { archive.2 } else { unread.2 };
                self.chat_action(id, action, true, cx);
            }
            keys::Act::Shortcuts => {
                self.toggle_keys(cx);
                return true;
            }
            // In the composer, or with no text field focused at all (after a click into the chat).
            keys::Act::Paste
                if self.open.is_some()
                    && (self.composer.read(cx).focus_handle(cx).is_focused(window) || !window.context_stack().iter().any(|c| c.contains("Input"))) =>
            {
                return self.paste_files(cx);
            }
            keys::Act::EditLast if self.composer_idle(window, cx) => match self.last_editable() {
                Some(id) => self.start_compose(Compose::Edit(id), window, cx),
                None => return false,
            },
            _ => return false,
        }
        // Whatever the key did, the sheet that lists the keys is done.
        if std::mem::take(&mut self.keys.open) {
            cx.notify();
        }
        true
    }

    /// A chat is open and its composer has the keyboard, empty, writing nothing but a new message.
    fn composer_idle(&self, window: &Window, cx: &App) -> bool {
        let composer = self.composer.read(cx);
        self.open.is_some() && matches!(self.compose, Compose::New) && composer.value().is_empty() && composer.focus_handle(cx).is_focused(window)
    }

    /// Opens the chat under (`down`) or above the open one in the list, or the first when none is
    /// open; with `unread`, the nearest one that has unread messages.
    fn step_chat(&mut self, down: bool, unread: bool, cx: &mut Context<Self>) {
        let at = self.open.as_ref().and_then(|open| self.shown.iter().position(|&ix| &self.rooms[ix].id == open));
        let n = self.shown.len();
        let order: Vec<usize> = match at {
            Some(ix) if down => (ix + 1..n).collect(),
            Some(ix) => (0..ix).rev().collect(),
            None => (0..n).collect(),
        };
        if let Some(ix) = order.into_iter().map(|pos| self.shown[pos]).find(|&ix| !unread || self.rooms[ix].is_unread()) {
            self.open_room(self.rooms[ix].id.clone(), cx);
        }
    }

    fn set_searching(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = on;
        if on {
            self.search.update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.search.update(cx, |input, cx| input.set_value("", window, cx));
            // A hidden field keeping the focus would take Escape and every key from the root.
            if self.search.read(cx).focus_handle(cx).is_focused(window) {
                window.focus(&self.focus, cx);
            }
        }
        self.refilter(cx);
    }

    /// The destinations: a bar under a phone's screen, a column beside a wide window's.
    /// A desktop window too narrow for the labeled navigation beside a usable conversation.
    fn rail(window: &Window) -> bool {
        !base::is_mobile() && frame::viewport(window).width < px(RAIL_BELOW)
    }

    /// The rail beside the one pane of a tablet held upright; 0 on a phone and beside two panes.
    fn upright_rail(window: &Window) -> f32 {
        let w = frame::viewport(window).width;
        if base::is_mobile() && w >= px(MEDIUM) && w < px(NARROW) { TABLET_RAIL_W } else { 0. }
    }

    fn nav_w(window: &Window) -> f32 {
        if base::is_mobile() { TABLET_RAIL_W } else if Self::rail(window) { RAIL_W } else { NAV_W }
    }

    fn render_nav(&mut self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let current = self.tab();
        let rail = !narrow && Self::rail(window);
        // Networks are Beeper's bridges; a plain Matrix account has none.
        let tabs = TABS.into_iter().filter(|&(tab, ..)| tab != Tab::Networks || self.beeper);
        let items: Vec<_> = tabs.map(|(tab, label, icon)| {
            let ink = if tab == current { p.text } else { p.faint };
            let press = press::area(label, Duration::ZERO, p.surface, window, cx).when(!narrow, |el| el.rounded(px(RADIUS)));
            div()
                .id(label)
                .relative()
                .flex()
                .items_center()
                .text_color(ink)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(tab, window, cx)))
                .child(press)
                .map(|el| {
                    if narrow {
                        el.flex_1().h_full().flex_col().justify_center().gap(px(4.)).text_size(fs(12.))
                    } else if base::is_mobile() {
                        el.h(px(NAV_H)).flex_col().justify_center().gap(px(4.)).text_size(fs(12.)).rounded(px(RADIUS))
                    } else {
                        el.h(px(TAP))
                            .gap(px(GAP))
                            .rounded(px(RADIUS))
                            .map(|el| if rail { el.justify_center() } else { el.px(px(GAP)) })
                            .when(!base::is_mobile(), |el| el.hover(|el| el.bg(p.surface)).active(|el| el.bg(p.raised)))
                    }
                })
                // On a touch screen the open tab's icon sits in a pill, as in Signal; a desktop row stays plain.
                .map(|el| if narrow || base::is_mobile() {
                    el.child(div().px(px(16.)).py(px(4.)).rounded_full().when(tab == current, |el| el.bg(p.raised)).child(Icon::new(icon).size_5()))
                } else {
                    el.child(Icon::new(icon).size_5())
                })
                .map(|el| if rail { el.aria_label(tr(label)).tooltip(move |window, cx| Tooltip::new(tr(label)).build(window, cx)) } else { el.child(tr(label)) })
        }).collect();
        if narrow {
            h_flex().flex_none().h(px(NAV_H)).bg(p.ground).border_t_1().border_color(p.rule).children(items)
        } else {
            let name = h_flex().h(px(BAR_H)).text_size(fs(16.)).font_weight(FontWeight::SEMIBOLD);
            let name = if rail || base::is_mobile() { name } else { name.px(px(GAP)).child(crate::APP_NAME) };
            v_flex()
                .flex_none()
                .w(px(Self::nav_w(window)))
                .h_full()
                .px(px(8.))
                .gap(px(2.))
                .child(frame::drag(name, window, cx))
                .children(items)
        }
    }

    /// Watches fingers on the chat list: reordering waits for them, and tapping the Chats tab
    /// scrolls over a list the user has taken hold of only until they do.
    fn list_touch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let down = weak.clone();
                window.on_mouse_event(move |e: &TouchDragEvent, phase, _, cx| {
                    if phase.bubble() && e.phase == TouchPhase::Started {
                        let _ = down.update(cx, |this, _| this.finger = Some(Instant::now()));
                    }
                });
                let up = weak.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.bubble() {
                        let _ = up.update(cx, |this, _| this.finger = None);
                    }
                });
                let scroll = weak.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase.bubble() {
                        let _ = scroll.update(cx, |this, _| this.to_top = None);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// `banners` go over the list, where a wide desktop window keeps them to the list's column.
    fn render_rooms(&mut self, banners: Option<AnyElement>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        self.row_settle(cx);
        let list = uniform_list(
            "rooms",
            self.shown.len() + self.message_rows(),
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let chats = this.shown.len();
                this.fetch_rows(range.start.min(chats)..range.end.min(chats), cx);
                // In the shared inbox each row carries its account's picture.
                let faces: HashMap<usize, (String, Option<Arc<Image>>)> = if this.merged() {
                    this.settings.shared_inbox.iter().map(|&slot| (slot, this.account_face(slot))).collect()
                } else {
                    HashMap::new()
                };
                range
                    .map(|ix| {
                        if ix >= chats {
                            return this.message_row(ix - chats, cx);
                        }
                        let id = this.rooms[this.shown[ix]].id.clone();
                        let (dy, alpha) = this.fly.of(&id, window);
                        let key: ElementId = SharedString::from(id.to_string()).into();
                        let room = &this.rooms[this.shown[ix]];
                        // A forum's row stands for all its topics; inside the forum a topic goes by its own name.
                        let forum_row = room.forum.as_ref().and_then(|f| this.forum_rows.get(f).map(|totals| (f.clone(), *totals)));
                        let topic = this.forum.is_some().then(|| forum::topic_title(&room.name, room.parent.as_deref()).to_owned());
                        let open_in_forum = forum_row.as_ref().is_some_and(|(f, _)| {
                            this.open.as_ref().and_then(|open| this.rooms.iter().find(|r| &r.id == open)).is_some_and(|r| r.forum.as_ref() == Some(f))
                        });
                        // Lit while open, or while its sheet is; it fades back once it is neither.
                        let lit = this.open.as_ref() == Some(&id) || this.chat_sheet.as_ref() == Some(&id) || open_in_forum;
                        let lit_fade = if lit { Transition::new(Duration::ZERO) } else { Transition::new(motion::ROW_FADE).easing(motion::EASE_OUT) };
                        let lit_alpha = transition(ElementId::NamedChild(Arc::new(key.clone()), "lit".into()), if lit { 1.0f32 } else { 0. }, lit_fade, window, cx);
                        let press = press::area(key.clone(), ROW_PRESS_DELAY, p.raised, window, cx);
                        let (sx, armed) = this.row_offset(&id, window);
                        let backdrop = (sx != 0.).then(|| this.row_backdrop(&this.rooms[this.shown[ix]], sx, armed, window, cx)).flatten();
                        let room = &this.rooms[this.shown[ix]];
                        let selected = this.open.as_ref() == Some(&id) || open_in_forum;
                        let totals = forum_row.as_ref().map_or(forum::Totals::of(room), |(_, totals)| *totals);
                        let unread = if forum_row.is_some() { totals.is_unread() } else { room.is_unread() };
                        let mark = |icon: IconName| Icon::new(icon).size_3p5().flex_none().text_color(p.faint);
                        // Nothing readable to preview: an undecrypted message says no more than "Message".
                        let preview = room.preview.as_deref().filter(|p| !p.ends_with(crate::backend::utd()));
                        // A forum's row says which topic its newest message is in.
                        let forum_preview = forum_row.is_some().then(|| {
                            let title = forum::topic_title(&room.name, room.parent.as_deref());
                            preview.map_or_else(|| title.to_owned(), |p| format!("{title} · {p}"))
                        });
                        let preview = forum_preview.as_deref().or(preview);
                        let network = room.network.as_deref().map(short_network).filter(|_| topic.is_none());
                        let meta = match (network, short_time(room.ts)) {
                            (Some(network), time) => {
                                let network = match room.parent.as_deref().filter(|_| forum_row.is_none()) {
                                    Some(parent) => format!("{network} · {}", clip_chars(parent, PARENT_CHARS)),
                                    None => network.to_owned(),
                                };
                                if time.is_empty() { network } else { format!("{network} · {time}") }
                            }
                            (None, time) => time,
                        };
                        let pan_id = id.clone();
                        // What a screen reader says for the row: the chat, where and when, what is unread, the newest message.
                        let spoken = {
                            let name = topic.as_deref().or(forum_row.as_ref().and(room.parent.as_deref())).unwrap_or(&room.name);
                            let mut parts = vec![name.to_owned()];
                            parts.extend((!meta.is_empty()).then(|| meta.clone()));
                            match (totals.unread, unread) {
                                (0, true) => parts.push(t!("Unread").to_owned()),
                                (0, false) => {}
                                (n, _) => parts.push(tn!(n, "{n} unread", "{n} unread")),
                            }
                            parts.extend((totals.mentions > 0).then(|| t!("Mentions you").to_owned()));
                            parts.extend(totals.muted.then(|| t!("Muted").to_owned()));
                            parts.extend(preview.map(str::to_owned));
                            parts.join(", ")
                        };
                        let row = h_flex()
                            .id("row")
                            .role(Role::ListItem)
                            .aria_label(spoken)
                            .aria_selected(selected)
                            .when(this.keynav.chat == Some(ix) && this.keynav.chats.is_focused(window), |el| el.aria_active_descendant().child(keynav::ring(cx)))
                            .w_full()
                            .h(px(ROOM_ROW_H))
                            .px(px(GUTTER))
                            .gap(px(GAP))
                            .relative()
                            .left(px(sx))
                            .when(backdrop.is_some(), |el| el.bg(p.ground))
                            .when(!base::is_mobile(), |el| el.hover(|el| el.bg(if selected { p.raised } else { p.surface })).active(|el| el.bg(p.raised)))
                            .cursor_pointer()
                            .on_click(cx.listener({
                                let forum = forum_row.as_ref().map(|(f, _)| f.clone());
                                move |this, _, _, cx| match &forum {
                                    Some(f) => this.open_forum(f.clone(), cx),
                                    None => this.open_room(id.clone(), cx),
                                }
                            }))
                            .child(div().absolute().inset_0().bg(p.raised).opacity(lit_alpha))
                            .child(press)
                            .child(match (&forum_row, &topic) {
                                // The bridge carries no topic icons: a topic shows its initials, the forum its picture.
                                (_, Some(topic)) => avatar(topic, None, AVATAR, cx),
                                (Some(_), None) => avatar(room.parent.as_deref().unwrap_or(&room.name), this.avatars.get(&room.id), AVATAR, cx),
                                (None, None) => room_avatar(room, &this.avatars, AVATAR, cx),
                            }.when_some(faces.get(&this.slot_of_room(&room.id)), |el, (name, picture)| {
                                el.relative().child(
                                    div().absolute().right(px(-3.)).bottom(px(-3.)).p(px(2.)).rounded_full().bg(p.ground).child(avatar(name, Some(picture), ACCOUNT_BADGE, cx)),
                                )
                            })
                            // The network's mark on the avatar's corner, as Beeper's apps have it; the
                            // account's face takes the lower corner in the shared inbox, so it goes up.
                            .when_some(network.and_then(crate::network_mark), |el, (path, color)| {
                                let tint = if color == 0 { p.text } else { rgb(color).into() };
                                let badge = div().absolute().right(px(-3.)).p(px(3.)).rounded_full().bg(p.ground).child(svg().path(path).size(px(NETWORK_BADGE)).text_color(tint));
                                let badge = if faces.contains_key(&this.slot_of_room(&room.id)) { badge.top(px(-3.)) } else { badge.bottom(px(-3.)) };
                                el.relative().child(badge)
                            }))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(3.))
                                    .child(
                                        h_flex()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(fs(16.))
                                                    .line_height(fs(22.))
                                                    .when(unread, |el| el.font_weight(FontWeight::SEMIBOLD))
                                                    .child(match (&forum_row, topic) {
                                                        (Some(_), _) => room.parent.clone().unwrap_or_else(|| room.name.clone()),
                                                        (None, Some(topic)) => topic,
                                                        (None, None) => room.name.clone(),
                                                    }),
                                            )
                                            .child(div().flex_none().text_size(fs(12.)).font_features(tabular()).text_color(p.faint).child(meta)),
                                    )
                                    .child(
                                        h_flex()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(fs(14.))
                                                    .line_height(fs(20.))
                                                    .text_color(if unread { p.text } else { p.muted })
                                                    .child(match (&room.pending, this.draft_of(&room.id).filter(|_| forum_row.is_none())) {
                                                        (Some(pending), _) => div()
                                                            .text_color(p.text)
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .child(match pending {
                                                                Pending::Invite { .. } => t!("Invitation"),
                                                                Pending::Request => t!("Message request"),
                                                            })
                                                            .into_any_element(),
                                                        (None, Some(draft)) => h_flex()
                                                            .gap(px(4.))
                                                            .child(div().flex_none().text_color(p.faint).child(t!("Draft:")))
                                                            .child(div().flex_1().min_w_0().truncate().child(crate::emoji::styled(draft.replace('\n', " "), Vec::new())))
                                                            .into_any_element(),
                                                        (None, None) => this.row_preview(room, preview, cx),
                                                    }),
                                            )
                                            .when(room.pinned, |el| el.child(mark(IconName::Pin)))
                                            .when(totals.muted, |el| el.child(mark(IconName::BellOff)))
                                            .when(totals.mentions > 0, |el| {
                                                el.child(Icon::new(IconName::AtSign).size_4().flex_none().text_color(p.accent_ink))
                                            })
                                            .when(unread && room.pending.is_none(), |el| el.child(count_pill(totals.unread, totals.muted, cx))),
                                    ),
                            )
                            // A forum's row has no sheet: what it offers belongs to each topic.
                            .when(forum_row.is_none(), |el| el.child(press::long_press(cx.listener({
                                let id = room.id.clone();
                                move |this, e: &LongPressEvent, _, cx| {
                                    #[cfg(target_os = "android")]
                                    motion::haptic(gpui_platform_android::HapticFeedback::Heavy);
                                    // A held mouse button: the list opens where it is, as for the right button.
                                    this.open_chat_sheet(id.clone(), Some(e.start_position), false, cx);
                                }
                            }))))
                            // The right button of a mouse.
                            .when(forum_row.is_none(), |el| el.on_aux_click(cx.listener({
                                let id = room.id.clone();
                                move |this, event: &ClickEvent, _, cx| {
                                    if event.is_secondary() {
                                        this.open_chat_sheet(id.clone(), Some(event.position()), false, cx);
                                    }
                                }
                            })));
                        // Clipped only while swiped: a row settling after a reorder travels past its slot.
                        div()
                            .id(key)
                            .relative()
                            .w_full()
                            .h(px(ROOM_ROW_H))
                            .top(px(dy))
                            .when(alpha < 1., |el| el.opacity(alpha))
                            // A pan's events land where it began, which a swiped row may have left: the slot listens.
                            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| this.row_pan(&pan_id, event, window, cx)))
                            .when_some(backdrop, |el, backdrop| el.overflow_hidden().child(backdrop))
                            .child(row)
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.rooms_scroll)
        .size_full();
        if let Some((at, from)) = self.to_top {
            let t = at.elapsed().as_secs_f32() / motion::SCROLL_TOP.as_secs_f32();
            let y = if cx.reduce_motion() || t >= 1. { 0. } else { from * (1. - motion::ease_out(t)) };
            if y == 0. {
                self.to_top = None;
            } else {
                window.request_animation_frame();
            }
            let handle = self.rooms_scroll.0.borrow().base_handle.clone();
            handle.set_offset(point(handle.offset().x, px(y)));
        }
        let fade = self.list_in.map(|at| at.elapsed().as_secs_f32() / motion::ENTER.as_secs_f32());
        if fade.is_some_and(|t| t >= 1.) {
            self.list_in = None;
        } else if fade.is_some() {
            window.request_animation_frame();
        }
        let list = div()
            .id("chat-list")
            .role(Role::List)
            .aria_label(t!("Chats"))
            .when(!base::is_mobile(), |el| {
                el.track_focus(&self.keynav.chats).on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if this.chat_list_key(&e.keystroke, cx) {
                        cx.stop_propagation();
                    }
                }))
            })
            .size_full()
            .when_some(fade.filter(|t| *t < 1.), |el, t| el.opacity(motion::ease_out(t)))
            .child(list)
            .when(!base::is_mobile(), |el| el.vertical_scrollbar(&self.rooms_scroll));

        let archive = self.view == View::Archive;
        let has_query = !self.search.read(cx).value().trim().is_empty();
        let state = list_state(self.synced, self.rooms.is_empty(), has_query);
        // How a chat gets there: a long press on a phone, the right button under a mouse.
        let how = |action: &str| {
            if base::is_mobile() { t!("Hold a chat and choose \"{action}\".", action = action) } else { t!("Right-click a chat and choose \"{action}\".", action = action) }
        };
        let (empty, hint) = if has_query {
            (t!("No chat or message matches"), None)
        } else if self.only_unread {
            (t!("Nothing unread"), None)
        } else if self.folder_is_custom() {
            (t!("Nothing in this folder"), Some(how(t!("Add to folder"))))
        } else {
            match self.view {
                View::Inbox => (t!("No chats here yet"), None),
                View::Archive => (t!("Nothing archived"), Some(how(t!("Archive|verb")))),
                View::LowPriority => (t!("Nothing in low priority"), Some(how(t!("Move to low priority")))),
            }
        };
        let narrowed = !matches!(self.effective_pick(), folders::Pick::All | folders::Pick::LowPriority);
        let show_all = (narrowed && !archive && !has_query).then(|| {
            Button::new("show-all")
                .mt(px(10.))
                .h(px(TAP))
                .px(px(GUTTER))
                .label(t!("Show all"))
                .on_click(cx.listener(|this, _, _, cx| this.set_pick(folders::Pick::All, cx)))
        });
        // Alone on a narrow window, the list's top row ends under the window buttons.
        let end = if frame::viewport(window).width < px(NARROW) { frame::reserve(window) } else { 0. };
        let forum_name = self.forum.as_ref().and_then(|f| self.rooms.iter().find(|r| r.forum.as_ref() == Some(f))).and_then(|r| r.parent.clone());
        let in_forum = self.forum.is_some();
        let top = if let Some(name) = forum_name.filter(|_| !self.searching) {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(round_button("leave-forum", IconName::ArrowLeft, t!("Back"), cx).on_click(cx.listener(|this, _, _, cx| this.close_forum(cx))))
                .child(frame::drag(
                    div().flex_1().min_w_0().when(!base::is_mobile(), |el| el.h_full().flex().items_center()).child(screen_title(name).min_w_0().truncate()),
                    window,
                    cx,
                ))
        } else if self.searching {
            h_flex()
                .flex_1()
                .h(px(TAP))
                .pl(px(GAP))
                .pr(px(4.))
                .rounded_full()
                .bg(p.surface)
                .child(Icon::new(IconName::Search).size_4().flex_none().text_color(p.faint))
                .child(div().flex_1().min_w_0().child(Input::new(&self.search).appearance(false)).child(crate::ime::marks(&self.search)))
                .child(round_button("close-search", IconName::X, t!("Close search"), cx).on_click(cx.listener(|this, _, window, cx| {
                    this.set_searching(false, window, cx);
                })))
        } else {
            h_flex()
                .flex_1()
                .child(frame::drag(
                    div().flex_1().when(!base::is_mobile(), |el| el.h_full().flex().items_center()).child(screen_title(if archive { t!("Archive") } else { t!("Chats") })),
                    window,
                    cx,
                ))
                .children(self.read_all_button(cx))
                .child(round_button("new-chat", IconName::Plus, t!("New chat"), cx).on_click(cx.listener(|this, _, window, cx| this.open_new_chat(window, cx))))
                .child(round_button("search", IconName::Search, t!("Search"), cx).on_click(cx.listener(|this, _, window, cx| {
                    this.set_searching(true, window, cx);
                })))
        };
        let filters = self.render_chips(window, cx);
        v_flex()
            .size_full()
            .child(h_flex().flex_none().h(px(BAR_H)).pl(px(if in_forum && !self.searching { GUTTER - 10. } else { GUTTER })).pr(px(if self.searching { GUTTER } else { GUTTER - 10. } + end)).child(top))
            .when(!archive && !self.searching && !in_forum, |el| {
                el.child(filters)
            })
            .children(banners)
            .when(self.sync_stopped, |el| el.child(self.render_sync_stopped(cx)))
            .children((!archive && !self.searching).then(|| self.render_attention(cx)).flatten())
            .when(!archive && !self.searching, |el| el.children(self.render_recovery(cx)))
            .child(self.list_touch(cx))
            .child(div().flex_1().min_h_0().child(if state == RoomsView::Skeleton {
                skeleton(p).into_any_element()
            } else if state == RoomsView::Empty {
                let note = v_flex().size_full().items_center().justify_center().gap(px(4.)).px(px(GUTTER));
                let note = note.child(div().text_size(fs(16.)).text_color(p.muted).child(t!("No chats yet")));
                note.child(div().text_size(fs(14.)).text_color(p.faint).child(t!("Start one with +."))).into_any_element()
            } else if self.shown.is_empty() && self.message_rows() == 0 {
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .px(px(GUTTER))
                    .text_center()
                    .child(div().text_size(fs(16.)).text_color(p.muted).child(empty))
                    .children(hint.map(|hint| div().text_size(fs(14.)).text_color(p.faint).child(hint)))
                    .children(show_all)
                    .into_any_element()
            } else {
                list.into_any_element()
            }))
    }

    fn render_sync_stopped(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        h_flex()
            .mx(px(GUTTER))
            .mt(px(8.))
            .pl(px(GAP))
            .pr(px(6.))
            .py(px(6.))
            .gap(px(8.))
            .rounded(px(RADIUS))
            .bg(p.surface)
            .text_size(fs(14.))
            .child(div().flex_1().min_w_0().text_color(p.muted).child(t!("Sync stopped.")))
            .child(
                h_flex()
                    .id("resync")
                    .h(px(TAP))
                    .px(px(GAP))
                    .flex_none()
                    .rounded_full()
                    .bg(p.raised)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.send(Cmd::Resync, cx) {
                            this.sync_stopped = false;
                        }
                    }))
                    .child(t!("Try again")),
            )
    }

    /// What the window buttons take from the right end of the chat's top row: all they need,
    /// unless the chat's info stands to its right.
    fn chat_end(&self, window: &Window) -> f32 {
        let narrow = frame::viewport(window).width < px(NARROW);
        if !narrow && self.info_open() && Self::info_beside(window) { 0. } else { frame::reserve(window) }
    }

    fn render_chat(&mut self, narrow: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        // The top of the messages is on screen: they do not fill it, or the user has scrolled up to
        // them. A list too short to scroll reports no scrolling, so this is not left to its handler.
        // Told by the offset, not by the oldest row: rows that draw nothing take no height, and the
        // list then puts its top at the first row that does.
        if self.timeline.scroll_px_offset_for_scrollbar().y >= px(0.) {
            self.load_older(cx);
        }
        let room = self.open.as_ref().and_then(|id| self.rooms.iter().find(|r| &r.id == id));
        // A topic goes by its own name; the forum's stands under it with the network.
        let name = room.map(|r| if r.forum.is_some() { forum::topic_title(&r.name, r.parent.as_deref()).to_owned() } else { r.name.clone() }).unwrap_or_default();
        let network = room.and_then(|r| match (&r.network, &r.parent) {
            (Some(network), Some(parent)) => Some(format!("{network} · {parent}")),
            (network, _) => network.clone(),
        });
        // A thread is titled as one, with its chat under it.
        let (name, network) = if self.thread.is_some() { (t!("Thread").to_owned(), Some(name)) } else { (name, network) };
        let header_avatar = room.map(|r| room_avatar(r, &self.avatars, 36., cx));
        let dm = room.is_some_and(|r| r.dm);
        // The newest message: the user's tells its way to the others, someone else's what its sender sees.
        self.tail = self.msgs.iter().rposition(|m| m.kind == Kind::Message && !self.is_hidden(&m.id));
        // A wide pane keeps the conversation to a column a glance can cross, as desktop chat apps do.
        let column = if narrow { 0. } else { ((f32::from(frame::viewport(window).width) - Self::nav_w(window) - LIST_W - self.info_aside(window) - THREAD_W) / 2.).max(0.) };
        let timeline = list(
            self.timeline.clone(),
            cx.processor(move |this, ix: usize, window, cx| {
                if this.is_hidden(&this.msgs[ix].id) {
                    return div().into_any_element();
                }
                this.want_thumb(ix);
                this.want_card(ix);
                let flash = this.flash_level(ix, window, cx);
                let (link_fade, quote_fade) = if this.thumb_at.is_empty() {
                    (None, None)
                } else {
                    (this.thumb_level(&link_key(&this.msgs[ix].id), window, cx), this.thumb_level(&quote_key(&this.msgs[ix].id), window, cx))
                };
                let pressed = this.press_level(&this.msgs[ix].id.clone(), window, cx);
                let reaction_since = this.reaction_since(ix);
                let m = &this.msgs[ix];
                if m.kind != Kind::Message {
                    return this.render_line(ix, cx);
                }
                // What a bubble has inside: its share of the row, less its padding and a mention's bar.
                let row = f32::from(frame::viewport(window).width) - 2. * GUTTER - this.info_aside(window);
                // Wide, the pane beside the lists also holds a face and the hover buttons.
                let room = if narrow { row * BUBBLE_SHARE } else { BUBBLE_W.min(row - Self::nav_w(window) - LIST_W - SENDER - 8. - SIDE_ROOM).max(TAP * 4.) } - 2. * GAP - 9.;
                // A picture sits in its bubble with a thin margin, concentric with it; alone, it is the bubble.
                let pictured = !m.deleted && m.media.as_ref().is_some_and(drawn_as_picture);
                // A few emoji on their own are drawn large and free, as the phones do.
                let jumbo = this.settings.large_emoji && m.media.is_none() && m.reply.is_none() && m.link.is_none() && m.poll.is_none() && m.place.is_none() && emoji_only(&m.body);
                let bare = jumbo || (pictured && m.body.is_empty() && m.reply.is_none() && m.link.is_none());
                // A place alone fills its bubble, its card concentric with it.
                let place_only = !m.deleted && m.place.is_some() && m.body.is_empty() && m.reply.is_none();
                let (pad_x, pad_y) = if bare {
                    (0., 0.)
                } else if pictured {
                    (4., 4.)
                } else if place_only {
                    (8., 8.)
                } else {
                    (GAP, 9.)
                };
                let text_x = if pictured { GAP - pad_x } else { 0. };
                // A caption wider than its picture widens both, up to the picture's limit, where it wraps.
                // Rows that draw nothing do not come between two messages.
                let drawn = |row: &&Msg| !matches!(row.kind, Kind::Hidden | Kind::Unread | Kind::Status { .. }) && !this.is_hidden(&row.id);
                // A run: one person's messages with no long pause, and no other row, between them.
                let joined = |a: &Msg, b: &Msg| {
                    b.kind == a.kind && a.from == b.from && a.lane == b.lane && b.ts.saturating_sub(a.ts) < RUN_PAUSE_MS && this.place.unread.as_ref() != Some(&b.id)
                };
                // Pictures sent together, as Matrix has no albums: a run of them within a minute, only the
                // first with a caption, drawn as one pile. A picture someone reacted to or answered stays apart.
                let piled = |a: &Msg, b: &Msg| {
                    joined(a, b) && b.ts.saturating_sub(a.ts) < PILE_MS && pileable(a) && pileable(b) && b.body.is_empty() && b.reactions.is_empty() && b.replies == 0
                };
                let prev = this.msgs[..ix].iter().rev().find(drawn);
                if prev.is_some_and(|p| piled(p, m)) {
                    return div().id(SharedString::from(format!("{}-row", m.id))).into_any_element();
                }
                let mut pile: Vec<&Msg> = Vec::new();
                for row in this.msgs[ix + 1..].iter().filter(drawn) {
                    if !piled(pile.last().copied().unwrap_or(m), row) {
                        break;
                    }
                    pile.push(row);
                }
                let next = this.msgs[ix + 1..].iter().filter(drawn).nth(pile.len());
                let lift = PILE_STEP * pile.len().min(2) as f32;
                let caption_w = if pictured && !bare && !m.body.is_empty() { text_width(&m.body, window) + 2. * text_x - lift } else { 0. };
                // A picture whose event gives no size or a wrong one takes its thumbnail's shape once it loads.
                let media = m.media.as_ref().map(|media| match this.shapes.get(&m.id) {
                    Some(&seen) if media.dims != Some(true_dims(media.dims, seen)) => {
                        let mut shaped = media.clone();
                        shaped.dims = Some(true_dims(media.dims, seen));
                        std::borrow::Cow::Owned(shaped)
                    }
                    _ => std::borrow::Cow::Borrowed(media),
                });
                let framed_w = media.as_deref().filter(|_| pictured && !bare).map(|media| picture_size(media, room, caption_w).0 + lift + 2. * pad_x);
                let attachment = media.as_deref().filter(|_| !m.deleted).map(|media| {
                    let top = this.render_media(m, media, room, caption_w, RADIUS - pad_x, window, cx);
                    if pile.is_empty() {
                        return top;
                    }
                    // The others peek out below and to the right, the nearest on top, cut to the top
                    // one's shape so only the step shows.
                    let under: Vec<_> = pile.iter().take(2).enumerate().rev().filter_map(|(i, row)| {
                        let at = px(PILE_STEP * (i + 1) as f32);
                        let mut shaped = row.media.clone()?;
                        shaped.dims = media.dims;
                        Some(div().absolute().top(at).left(at).child(this.render_media(row, &shaped, room, caption_w, RADIUS - pad_x, window, cx)))
                    }).collect();
                    let count = div().absolute().top(px(8.)).right(px(lift + 8.)).px(px(8.)).py(px(2.)).rounded_full().bg(gpui::black().opacity(0.55)).text_color(gpui::white()).text_size(fs(12.)).child((pile.len() + 1).to_string());
                    div().relative().pr(px(lift)).pb(px(lift)).children(under).child(top).child(count).into_any_element()
                });
                let first = prev.is_none_or(|p| !joined(p, m));
                let last = next.is_none_or(|n| !joined(m, n));
                let faded = m.deleted || crate::backend::undecrypted(&m.body);
                // Copy and Forward still take the whole body.
                let collapsed = !faded && !this.expanded.contains(&m.id) && long(&m.body);
                // As in Signal, an edit is told in the line under the bubble, before the time.
                let edited = m.edited && !m.deleted;
                // Where a run's bubbles meet, their corners on the sender's side are tighter; a picture
                // keeps its round corners.
                let joins = !pictured;
                let top_r = if first || !joins { RADIUS } else { JOINED };
                let bottom_r = if last || !joins { RADIUS } else { JOINED };
                // A pointer's menu marks its message; the touch overlay lifts it instead.
                let picked = this.menu.as_ref().is_some_and(|menu| menu.id == m.id && menu.kind != MenuKind::Touch);
                let quote = m.reply.as_ref().map(|quote| {
                    let thumb = this.thumbs.get(&quote_key(&m.id)).cloned().map(|image| (image, quote_fade.unwrap_or(1.)));
                    let target = quote.id.clone();
                    let inset = quote_inset(quote, None, inside_of(m, p), thumb).id(SharedString::from(format!("{}-quote", m.id))).mx(px(8. - pad_x)).mt(px(8. - pad_y));
                    match quote.state {
                        QuoteState::Missing => inset,
                        _ => inset.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.reveal(&target, cx);
                        })),
                    }
                });
                let style = this.settings.receipts;
                let asked = match this.settings.incoming {
                    receipt::IncomingStatus::Always => this.tail == Some(ix) || this.tapped.as_ref() == Some(&m.id),
                    receipt::IncomingStatus::OnTap => this.tapped.as_ref() == Some(&m.id),
                };
                let said = if m.own { this.delivery_line(ix, dm) } else if asked && !m.deleted { this.heard(ix) } else { None };
                let state = said.and_then(|r| Some((receipt::mark(&r, style)?, r)));
                // Still only here, not yet with the server.
                let leaving = m.delivery == Delivery::Sending && !m.id.starts_with('$');
                let (id, held) = (m.id.clone(), m.id.clone());
                // The finger's pan, followed 1:1 with resistance past the reply point; once it has let
                // go, a spring brings the message back.
                let dragged = this.swipe.as_ref().filter(|s| s.id == m.id && s.lock == Some(true)).map(|s| rubber(s.far));
                let back = this.swipe_back.as_mut().filter(|(on, ..)| *on == m.id).map(|(_, g, _)| (g.step(Instant::now()), g.running()));
                let swiped = match (dragged, back) {
                    (Some(far), _) => far,
                    (None, Some((at, running))) => {
                        if running {
                            window.request_animation_frame();
                        }
                        at
                    }
                    (None, None) => 0.,
                };
                let armed = dragged.is_some_and(|far| far >= SWIPE_REPLY);
                let arrow_scale = if swiped > 0.5 {
                    let grow = Transition::new(Duration::from_millis(120)).easing(motion::EASE_OUT);
                    transition((SharedString::from(m.id.clone()), "armed"), if armed { 1.15 } else { 1. }, grow, window, cx)
                } else {
                    1.
                };
                // The next message joining this one's run takes its time line; the line shrinks as it arrives.
                let shrink = next.filter(|n| !last && state.is_none() && joined(m, n)).and_then(|n| this.arrival_level(&n.id, cx));
                // What is drawn inside the bubble: an own one may carry a color of the user's choosing.
                let inside = inside_of(m, p);
                let ink = HighlightStyle { color: Some(inside.accent_ink), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
                let underline = HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.), ..Default::default() }), ..Default::default() };
                // The accent is for what addresses the user; a mention of someone else is only bold.
                let bold = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
                let mut marks: Vec<_> = m.mentions.iter().map(|r| (r.clone(), if m.mentioned && m.to_me.contains(r) { ink } else { bold })).collect();
                let apart = |u: &std::ops::Range<usize>| m.mentions.iter().all(|r| r.end <= u.start || u.end <= r.start);
                let found: Vec<_> = taps(&m.body).into_iter().filter(|(r, _)| apart(r)).collect();
                marks.extend(found.iter().map(|(r, _)| (r.clone(), underline)));
                marks.sort_by_key(|(r, _)| r.start);
                // The preview its sender attached to a link, drawn as Discord draws an embed: the
                // page's color down the side, its picture under the text. A touch opens the link.
                let link_card = m.link.as_ref().filter(|_| !m.deleted).map(|link| {
                    let link_shown = link_fade.unwrap_or(1.);
                    let url = link.url.clone();
                    let width = room.min(LINK_W);
                    let bar: Hsla = link.color.map_or(inside.text.opacity(0.25), |c| rgb(c).into());
                    let picture = link.image.as_ref().map(|image| {
                        let (w, h) = image.dims.unwrap_or((1200, 630));
                        // The picture's own shape; one taller than the limit is cut to it, since a
                        // picture drawn to cover its box is not clipped by it.
                        let height = ((width - LINK_INSET) * h.max(1) as f32 / w.max(1) as f32).clamp(60., LINK_PICTURE_H);
                        div()
                            .relative()
                            .w_full()
                            .h(px(height))
                            .mt(px(6.))
                            .overflow_hidden()
                            .rounded(px(8.))
                            .bg(inside.text.opacity(0.07))
                            .when_some(this.thumbs.get(&link_key(&m.id)), |el, thumb| {
                                // The id keeps a GIF's frame from one draw to the next: without it, it stays on its first.
                                el.child(img(thumb.clone()).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover).opacity(link_shown).id(SharedString::from(format!("{}-link-picture", m.id))))
                            })
                            .when(link.video, |el| {
                                el.child(
                                    div().absolute().inset_0().flex().items_center().justify_center().child(
                                        div().size(px(44.)).flex().items_center().justify_center().rounded_full().bg(gpui::black().opacity(0.55)).text_color(gpui::white()).child(Icon::new(IconName::Play).size_5()),
                                    ),
                                )
                            })
                    });
                    let line = |size: f32, height: f32| div().text_size(fs(size)).line_height(fs(height));
                    h_flex()
                        .id(SharedString::from(format!("{}-link", m.id)))
                        .w(px(width))
                        .items_stretch()
                        .rounded(px(10.))
                        .bg(inside.text.opacity(0.07))
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            crate::open_link(cx, &url);
                        }))
                        .child(div().flex_none().w(px(4.)).rounded_l(px(10.)).bg(bar))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .px(px(10.))
                                .py(px(8.))
                                .gap(px(2.))
                                .child(line(12., 16.).text_color(inside.faint).truncate().child(link.site.clone()))
                                .when(!link.title.is_empty(), |el| {
                                    el.child(line(14., 19.).font_weight(FontWeight::SEMIBOLD).text_color(inside.accent_ink).line_clamp(2).text_ellipsis().child(link.title.clone()))
                                })
                                .when(!link.description.is_empty(), |el| {
                                    el.child(line(13., 18.).text_color(inside.muted).line_clamp(3).text_ellipsis().child(link.description.clone()))
                                })
                                .children(picture),
                        )
                });
                let poll_card = m.poll.as_ref().filter(|_| !m.deleted).map(|poll| cards::poll(m, poll, this.user.as_ref(), room, inside, pressed.and_then(|(part, level)| Some((part?, level))), window, cx));
                let place_card = m.place.as_ref().filter(|_| !m.deleted).map(|place| cards::place(m, place, room, inside, cx));
                let bubble = v_flex()
                    .id(SharedString::from(m.id.clone()))
                    // Without this a flex child is as wide as its longest line and leaves the screen.
                    .min_w_0()
                    .px(px(pad_x))
                    .pt(px(pad_y))
                    .pb(px(if pictured && !m.body.is_empty() { 9. } else { pad_y }))
                    .gap(px(4.))
                    .when_some(framed_w, |el, w| el.w(px(w)))
                    .map(|el| corners(el, m.own, top_r, bottom_r))
                    .when(!bare, |el| el.bg(if m.own { p.own } else if picked { p.raised } else { p.surface }))
                    .text_color(inside.text)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        // A drag or double click that selected text is not a tap on the message.
                        if !base::TextSelection::has_selection(window, cx) {
                            this.bubble_click(&id, event, cx);
                        }
                    }))
                    // The right button of a mouse; a touch's long press is claimed before it gets here.
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_secondary() {
                            this.open_menu(held.clone(), MenuKind::List, event.position(), None, false, cx);
                            this.picked = Some(base::TextSelection::selected_text(window, cx)).filter(|text| !text.is_empty());
                        }
                    }))
                    // Where a quote led: the tint sits under the content and fades.
                    .when_some(flash, |el, level| {
                        el.relative().child(corners(div().absolute().inset_0(), m.own, top_r, bottom_r).bg(inside.text.opacity(0.16 * level)))
                    })
                    // A finger resting on it, before the long press lifts it.
                    .when_some(pressed.filter(|(part, _)| part.is_none()), |el, (_, level)| {
                        el.relative().child(corners(div().absolute().inset_0(), m.own, top_r, bottom_r).bg(inside.text.opacity(0.08 * level)))
                    })
                    .children(quote)
                    .children(attachment)
                    .when(!m.body.is_empty(), |el| {
                        el.child(
                            div()
                                .px(px(text_x))
                                .map(|el| if jumbo { el.text_size(fs(40.)).line_height(fs(48.)) } else { el.text_size(fs(16.)).line_height(fs(22.)) })
                                .when(faded, |el| el.italic().text_color(inside.faint))
                                .when(collapsed, |el| el.max_h(fs(22.) * SHORT_LINES as f32).overflow_hidden())
                                .child(match m.rich.as_ref().filter(|_| !faded) {
                                    Some(rich) => rich::body(m, ix, rich, inside, ink, cx.entity_id(), cx),
                                    None => {
                                        let cut = if collapsed { m.body.char_indices().nth(SHORT_CHARS).map_or(m.body.len(), |(at, _)| at) } else { m.body.len() };
                                        let text = SharedString::from(m.body[..cut].to_owned());
                                        let styled = crate::emoji::styled(text.clone(), marks.into_iter().filter(|(r, _)| r.end <= cut).collect());
                                        let (links, targets) = found.into_iter().filter(|(r, _)| r.end <= cut).unzip();
                                        rich::linked(format!("{}-text", m.id), rich::order(ix, 0), text, styled, links, targets)
                                    }
                                }),
                        )
                    })
                    .when(collapsed, |el| {
                        let id = m.id.clone();
                        el.child(
                            div()
                                .id(SharedString::from(format!("{}-more", m.id)))
                                .px(px(text_x))
                                .text_size(fs(14.))
                                .line_height(fs(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.expand(&id, cx);
                                }))
                                .child(t!("Show more")),
                        )
                    })
                    .children(link_card)
                    .children(poll_card)
                    .children(place_card);
                // Replies in a thread stay out of the chat: a line under its first message opens them.
                let thread_link = (m.replies > 0 && this.thread.is_none()).then(|| {
                    let root = m.id.clone();
                    h_flex()
                        .id(SharedString::from(format!("{}-thread", m.id)))
                        .px(px(8.))
                        .py(px(4.))
                        .gap(px(4.))
                        .text_size(fs(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.accent_ink)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.switch_thread(Some(root.clone()), cx)))
                        .child(Icon::new(IconName::Reply).size_4())
                        .child(tn!(m.replies, "{n} reply", "{n} replies"))
                });
                // Badges pinned over the bubble's lower edge, ringed in the ground's color: standing
                // free under it they read as small messages of their own.
                let reactions = (!m.reactions.is_empty()).then(|| {
                    // A wall of badges is cut to a row or two; "+k" lists them all, as a tap on one does.
                    let shown = if m.reactions.len() > MAX_CHIPS + 1 { MAX_CHIPS } else { m.reactions.len() };
                    let rest = m.reactions.len() - shown;
                    let all = m.id.clone();
                    // Before the next message of the run, the badges keep a little room under them.
                    h_flex().flex_wrap().gap(px(2.)).mt(px(-REACTION_LAP)).px(px(8.)).when(!last, |el| el.pb(px(4.))).children(m.reactions.iter().take(shown).enumerate().map(|(n, reaction)| {
                        let (key, count, mine) = (reaction.key.as_str(), reaction.count, reaction.own);
                        let (id, key_owned) = (m.id.clone(), key.to_owned());
                        // The one the user just gave rises into place; others appear as they are.
                        let rising = reaction_since.as_ref().filter(|(given, _)| mine && menu::same_emoji(given, key)).and_then(|(_, at)| fresh(*at, motion::ENTER, window, cx));
                        h_flex()
                            .id(SharedString::from(format!("{}-reaction-{n}", m.id)))
                            .when_some(rising, |el, v| el.relative().top(px(6. * (1. - v))).opacity(v))
                            .h(px(32.))
                            .px(px(7.))
                            .gap(px(4.))
                            .rounded_full()
                            .border_2()
                            // The user's own reaction is the ringed one.
                            .border_color(if mine { p.text } else { p.ground })
                            .bg(p.lifted)
                            .text_size(fs(13.))
                            .line_height(fs(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            // As in Signal, a tap shows who gave it; the user's own row there takes it back.
                            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                                this.open_people(people::Shown::Reactions(id.clone(), Some(key_owned.clone())), Some(e.position()), cx)
                            }))
                            .child(crate::emoji::styled(menu::clip_key(key), Vec::new()))
                            .when(count > 1, |el| el.child(div().font_features(tabular()).child(count.to_string())))
                    }))
                    .when(rest > 0, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("{}-reaction-more", m.id)))
                                .h(px(32.))
                                .px(px(9.))
                                .flex()
                                .items_center()
                                .rounded_full()
                                .border_2()
                                .border_color(p.ground)
                                .bg(p.lifted)
                                .text_size(fs(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .font_features(tabular())
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| this.open_people(people::Shown::Reactions(all.clone(), None), Some(e.position()), cx)))
                                .child(format!("+{rest}")),
                        )
                    })
                });
                // In a group, the sender's picture stands beside the last message of the run.
                let faces = !dm && !m.own;
                if faces && last {
                    this.want_face(m.from.clone());
                }
                let arriving = this.arriving(ix, window, cx);
                let state_level = state.as_ref().filter(|_| this.tail == Some(ix)).and_then(|(mark, _)| this.status_level(ix, mark, window, cx));
                if let Some((Mark::Faces(readers, _), _)) = &state {
                    for (user, _) in readers.clone() {
                        this.want_face(user);
                    }
                }
                let m = &this.msgs[ix];
                let side = if faces { px(SENDER + 8.) } else { px(0.) };
                let row = v_flex()
                    .id(SharedString::from(format!("{}-row", m.id)))
                    .role(Role::ListItem)
                    .aria_label(spoken(m))
                    .when(this.keynav.msg == Some(ix) && this.keynav.msgs.is_focused(window), |el| el.aria_active_descendant().child(keynav::ring(cx)))
                    .group("message")
                    .w_full()
                    .relative()
                    // The user's own message is already known; another's fades in as it rises.
                    .when_some(arriving.filter(|_| !m.own), |el, (v, _)| el.opacity(v))
                    .px(px(GUTTER))
                    .pt(if first { px(GAP) } else { px(3.) })
                    // In a merged chat, the network a run came through heads it.
                    .when(first, |el| el.children(this.lane_tag(m, cx).map(|tag| tag.pl(side + px(GAP)).when(m.own, |tag| tag.text_right().pr(px(GAP))))))
                    .when(faces && first, |el| {
                        el.child(
                            div()
                                .pl(side + px(GAP))
                                .pb(px(4.))
                                .text_size(fs(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.muted)
                                .truncate()
                                .child(this.shown_name(&m.from, &m.sender)),
                        )
                    })
                    .on_scroll(cx.listener({
                        let id = m.id.clone();
                        move |this, event: &ScrollEvent, window, cx| this.swipe(&id, event, window, cx)
                    }))
                    .when(swiped > 0.5, |el| {
                        // What letting go will do, shown where the message came from.
                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(GUTTER))
                                .flex()
                                .items_center()
                                .opacity((swiped / SWIPE_REPLY).min(1.))
                                .text_color(if armed { p.text } else { p.faint })
                                .child(Icon::new(IconName::Reply).size_5().transform(Transformation::scale(size(arrow_scale, arrow_scale)))),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .relative()
                            .left(px(swiped))
                            .items_end()
                            .gap(px(8.))
                            .when(m.own, |el| el.flex_row_reverse())
                            .when(faces, |el| {
                                el.child(if last {
                                    let shown = this.faces.get(&m.from).is_some_and(Option::is_some);
                                    let (room, from, name) = (this.open.clone(), m.from.clone(), m.sender.clone());
                                    let face = avatar(&m.sender, this.faces.get(&m.from), SENDER, cx);
                                    viewable(face, SharedString::from(format!("face-{}", m.id)), shown && room.is_some(), move |this, cx| {
                                        if let Some(room) = room.clone() {
                                            this.open_picture(room, Some(from.clone()), name.clone(), cx);
                                        }
                                    }, cx)
                                } else {
                                    div().w(px(SENDER)).flex_none().into_any_element()
                                })
                            })
                            .child(
                                h_flex()
                                    .max_w(if narrow { relative(BUBBLE_SHARE) } else { px(BUBBLE_W).into() })
                                    .min_w_0()
                                    .items_stretch()
                                    .gap(px(6.))
                                    // Addressed to the user: the one place a message carries color.
                                    .when(m.mentioned, |el| el.child(div().w(px(3.)).flex_none().rounded_full().bg(p.accent)))
                                    .when(leaving, |el| el.opacity(0.6))
                                    .child(this.lifted(bubble, &m.id, cx)),
                            )
                            .when(!narrow && !m.deleted, |el| el.child(this.side_buttons(m, cx))),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .pl(side)
                            .map(|el| if m.own { el.items_end() } else { el.items_start() })
                            .children(reactions)
                            .children(thread_link)
                            .when(last || state.is_some() || shrink.is_some() || edited, |el| {
                                let failed = state.as_ref().is_some_and(|(_, r)| matches!(r, Receipt::Failed(_)));
                                // Words follow the time after a dot, icons after a space.
                                let worded = state.as_ref().is_some_and(|(mark, _)| matches!(mark, Mark::Words(_) | Mark::Failed { .. }));
                                // A new state fades in where the old one was; the time stays.
                                let time = if worded { format!("{} \u{b7} ", clock(m.ts)) } else { clock(m.ts) };
                                let said = state.as_ref().map(|(mark, r)| this.receipt_mark(r, mark, state_level.as_ref().map(|(v, before)| (before.as_ref(), *v)), cx));
                                let ink = if failed { p.negative } else { this.on_wallpaper(p.faint, cx) };
                                let read = state.as_ref().is_some_and(|(_, r)| matches!(r, Receipt::Seen { .. }));
                                let details = m.id.clone();
                                el.child(
                                    h_flex()
                                        .id("status-line")
                                        .max_w_full()
                                        // Who read it, and when, is one tap away, as the menu's Info.
                                        .when(read, |el| {
                                            el.cursor_pointer().on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.open_people(people::Shown::Details(details.clone()), Some(e.position()), cx);
                                            }))
                                        })
                                        .gap(px(3.))
                                        // A little over its padding and one line at GPUI's default 1.618 leading, so it starts unclipped.
                                        .when_some(shrink, |el, v| el.max_h((px(4.) + fs(20.)) * (1. - v)).overflow_hidden().opacity(1. - v))
                                        .px(px(GAP))
                                        .pt(px(4.))
                                        .text_size(fs(12.))
                                        .font_features(tabular())
                                        .text_color(ink)
                                        .when(this.disappears(ix), |el| el.child(Icon::new(IconName::Timer).size_3().text_color(ink)))
                                        // One line however many read it: the time stays whole, the words end in an ellipsis.
                                        .child(
                                            h_flex()
                                                .min_w_0()
                                                .when(edited, |el| {
                                                    let id = m.id.clone();
                                                    el.child(
                                                        div()
                                                            .id("edited")
                                                            .flex_none()
                                                            .cursor_pointer()
                                                            .child(format!("{} \u{b7} ", t!("Edited")))
                                                            // Its earlier versions, as Signal shows them from the same tap.
                                                            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                                                                cx.stop_propagation();
                                                                this.open_people(people::Shown::Edits(id.clone()), Some(e.position()), cx);
                                                            })),
                                                    )
                                                })
                                                .child(div().flex_none().child(time))
                                                .children(said),
                                        ),
                                )
                            }),
                    )
                    .children(this.selection_mark(m, cx));
                let row = if this.place.unread.as_ref() == Some(&m.id) { v_flex().w_full().child(Self::unread_line(this.place.unread_count, cx)).child(row) } else { div().w_full().child(row) };
                // A list lays its items out across its full width, ignoring side padding, so each row keeps the column itself.
                let row = div().w_full().px(px(column)).child(row);
                match arriving {
                    // It grows from nothing over the composer, so the messages above move up with it
                    // instead of jumping; the row hangs from the top and rises as the space opens.
                    Some((v, Some(height))) => {
                        let probe = this.arrival_probe(m.id.clone(), cx);
                        div().w_full().overflow_hidden().h(px(height * v)).child(row.flex_none().child(probe)).into_any_element()
                    }
                    _ => row.into_any_element(),
                }
            }),
        )
        .size_full();
        // Windows and macOS have no microphone.
        let mic = self.mic_shown(cx);
        let read_only = self.published().is_some_and(|f| !f.post);
        let limit = self.text_limit(cx);
        let over = limit.is_some_and(|(len, max)| len > max);
        let typed = !self.composer.read(cx).value().trim().is_empty() || self.tray_room().is_some_and(|r| self.open.as_ref() == Some(r));
        let own_frame = frame::reserve(window) > 0.;
        let end = self.chat_end(window);

        let drop_tint = p.surface;
        let pending = self.render_pending_bar(cx).or_else(|| self.render_blocked_bar(cx));
        let composing = pending.is_none();
        self.composer_drawn = composing;
        v_flex()
            .size_full()
            .relative()
            .when(self.open.is_some(), |el| {
                el.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_tint))
                    .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| this.attach_paths(dropped.paths().iter().filter(|p| p.is_file()).cloned().collect(), cx)))
            })
            .children(self.find_bar(cx).map(|el| el.pr(px(GUTTER + end))))
            .child(
                header()
                    .when(self.find.open, |el| el.hidden())
                    .when(end > 0., |el| el.pr(px(GUTTER - 10. + end)))
                    .when(narrow || self.thread.is_some(), |el| {
                        el.child(round_button("back", IconName::ArrowLeft, t!("Back"), cx).on_click(cx.listener(|this, _, _, cx| match this.thread {
                            Some(_) => this.switch_thread(None, cx),
                            None => this.pop_room(cx),
                        })))
                    })
                    .when(!narrow && self.thread.is_none(), |el| el.pl(px(GUTTER)))
                    .child(
                        h_flex()
                            .id("chat-title")
                            // Under the app's own window frame the empty rest of the row moves the window.
                            .map(|el| if own_frame { el.flex_initial() } else { el.flex_1() })
                            .min_w_0()
                            .h_full()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_info(cx)))
                            .children(header_avatar)
                            .child(
                                v_flex()
                                    .map(|el| if own_frame { el.flex_initial() } else { el.flex_1() })
                                    .min_w_0()
                                    .pl(px(8.))
                                    .child(div().text_size(fs(16.)).line_height(fs(20.)).font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                                    .children(self.header_subline(network, cx)),
                            ),
                    )
                    .when(own_frame, |el| el.child(frame::drag(div().flex_1().h_full(), window, cx)))
                    .when(room.is_some(), |el| el.child(self.find_button(cx)))
                    .when(room.is_some(), |el| {
                        el.child(round_button("chat-menu", IconName::Ellipsis, t!("More options"), cx).on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                            if let Some(id) = this.open.clone() {
                                this.open_chat_sheet(id, Some(e.position()), true, cx);
                            }
                        })))
                    }),
            )
            .children(self.selection_bar(window, cx))
            .children(self.pin_bar(end, cx))
            .children(self.identity_bar(end, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(self.wallpaper_layer(0., cx))
                    .child(
                        div()
                            .id("messages")
                            .role(Role::List)
                            .aria_label(t!("Messages"))
                            .size_full()
                            .when(!base::is_mobile(), |el| {
                                el.track_focus(&self.keynav.msgs).on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                                    if this.msg_list_key(&e.keystroke, window, cx) {
                                        cx.stop_propagation();
                                    }
                                }))
                            })
                            .child(timeline),
                    )
                    .when(!base::is_mobile(), |el| el.vertical_scrollbar(&self.timeline))
                    .child(self.press_tracker(cx))
                    .child(self.bubble_release(cx))
                    .children(self.jump_button(window, cx))
                    .children(self.date_pill(window, cx))
                    .children(self.find_results(cx))
                    .when(self.loading && self.msgs.is_empty(), |el| {
                        el.child(
                            timeline_skeleton(p, column)
                                .id("timeline-loading")
                                .absolute()
                                .inset_0()
                                .role(Role::ProgressIndicator)
                                .aria_label(t!("Loading messages…"))
                                // Shown only when the wait is long enough to notice.
                                .with_animations(
                                    "loading",
                                    vec![Animation::new(Duration::from_millis(300)), Animation::new(motion::ENTER).with_easing(motion::ease_out)],
                                    |el, ix, t| el.opacity(if ix == 0 { 0. } else { t }),
                                ),
                        )
                    }),
            )
            .when_some(pending, |el, bar| el.child(div().px(px(column)).child(bar)))
            .when(composing, |el| el.child(
                v_flex()
                    .px(px(column))
                    .children(self.render_unlock_hint(cx))
                    .children(self.render_typing(window, cx))
                    .children(self.render_merge_banner(cx))
                    .children(self.render_lane_picker(cx))
                    .children(self.render_compose_strip(window, cx))
                    .children(self.render_tray(window, cx))
                    .children(self.render_link_card(window, cx))
                    .children(self.render_mentions(cx))
                    .children(self.render_emoji_hints(cx))
                    .when_some(limit.filter(|&(len, max)| len * 5 >= max * 4), |el, (len, max)| {
                        el.child(
                            div()
                                .px(px(GUTTER))
                                .pt(px(8.))
                                .text_right()
                                .text_size(fs(12.))
                                .font_features(tabular())
                                .text_color(if over { p.negative } else { p.faint })
                                .child(if over {
                                    t!("Too long for this network: {len} of {max}", len = len, max = max)
                                } else {
                                    format!("{len} / {max}")
                                }),
                        )
                    })
                    .when(self.uploads > 0, |el| {
                        el.child(div().px(px(GUTTER)).pt(px(8.)).text_size(fs(12.)).text_color(p.faint).child(t!("Sending attachment…")))
                    })
                    .when(read_only, |el| {
                        el.child(
                            div()
                                .w_full()
                                .px(px(GUTTER))
                                .py(px(18.))
                                .text_center()
                                .text_size(fs(14.))
                                .text_color(p.faint)
                                .child(t!("Only admins can send messages")),
                        )
                    })
                    .when(!read_only, |el| el.child(
                        // As Signal lays it out: the emoji button inside the field on the left; on its right the
                        // camera and the microphone while nothing is typed, a + once something is; beside the
                        // field the + to attach, which turns into Send.
                        h_flex()
                            .items_end()
                            .gap(px(6.))
                            .px(px(GUTTER))
                            .py(px(8.))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_end()
                                    .rounded(px(TAP / 2.))
                                    // A scrolled field's top line is cut at the pill, not drawn over the chat.
                                    .overflow_hidden()
                                    .bg(p.surface)
                                    .child(
                                        round_button("emoji", IconName::FaceSlightlySmiling, t!("Emoji picker"), cx)
                                            .relative()
                                            .child({
                                                let button = self.emoji_pick.button.clone();
                                                canvas(|_, _, _| {}, move |bounds, _, _, _| button.set(bounds.center())).absolute().inset_0()
                                            })
                                            .text_color(if self.emoji_open == Some(emojipick::Target::Composer) { p.text } else { p.muted })
                                            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                                                this.emoji_pick.at = e.position();
                                                this.toggle_emoji_panel(window, cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .min_h(px(TAP))
                                            .flex()
                                            .items_center()
                                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                                // The field is already focused, so only a press tells that the keyboard is wanted back.
                                                if this.emoji_open == Some(emojipick::Target::Composer) {
                                                    this.close_emoji(cx);
                                                    crate::show_keyboard(Keyboard::Text);
                                                }
                                            }))
                                            .text_size(fs(16.))
                                            .map(|el| self.mention_keys(el, cx))
                                            .map(|el| self.emoji_hint_keys(el, cx))
                                            .child(Textarea::new(&self.composer).appearance(false).text_size(fs(16.)).token(|t, _, cx| mentions::token(t, cx)))
                                            .child(crate::ime::marks(&self.composer)),
                                    )
                                    .map(|el| {
                                        if typed {
                                            el.child(round_button("attach-in", IconName::Plus, t!("Attach"), cx).text_color(p.muted).on_click(cx.listener(|this, e: &ClickEvent, _, cx| this.attach(e.position(), cx))))
                                        } else {
                                            el.when(cfg!(target_os = "android") && self.open.is_some(), |el| {
                                                el.child(round_button("camera", IconName::Camera, t!("Camera"), cx).text_color(p.muted).on_click(cx.listener(|this, _, _, cx| this.capture(false, cx))))
                                            })
                                            .when(mic, |el| {
                                                el.child(
                                                    round_button("mic", IconName::Mic, t!("Record voice message"), cx)
                                                        .relative()
                                                        .text_color(p.muted)
                                                        .when(cfg!(not(target_os = "android")), |el| el.on_click(cx.listener(|this, _, _, cx| this.mic_click(cx))))
                                                        .when(cfg!(target_os = "android"), |el| el.child(self.mic_touch(cx))),
                                                )
                                            })
                                        }
                                    }),
                            )
                            .child(if typed {
                                voice::send_button("send", p)
                                    .child(Icon::new(IconName::ArrowUp).size_5())
                                    .when(over, |el| el.opacity(0.4))
                                    .when(!base::is_mobile(), |el| el.hover(|el| el.bg(p.muted)))
                                    // The press would hand focus to the root and drop the keyboard; Signal keeps it up.
                                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                                    .on_click(cx.listener(|this, _, window, cx| this.send_message(window, cx)))
                            } else {
                                round_button("attach", IconName::Plus, t!("Attach"), cx).bg(p.raised).on_click(cx.listener(|this, e: &ClickEvent, _, cx| this.attach(e.position(), cx)))
                            })
                            .relative()
                            .children(self.render_recorder(window, cx)),
                    ))
            ))
            .children(self.render_emoji_panel(window, cx))
    }

    /// Rows that rise from the bottom over a dimmed screen: the app's menus. Touch has no
    /// right-click, and a popup's rows are too small for a finger.
    /// `title` says what the rows act on; a different `key` is a different set of rows, which the
    /// sheet grows or shrinks to. While it falls it takes no input, so taps reach the screen under
    /// it. The title can be dragged down; `motion` finds the sheet's motion again in the listener.
    #[expect(clippy::too_many_arguments, reason = "one call site per sheet, each with its own motion")]
    fn sheet(
        &self,
        state: &sheet::SheetMotion,
        frame: sheet::SheetFrame,
        key: usize,
        title: String,
        rows: Vec<Stateful<Div>>,
        motion: fn(&mut Self) -> &mut sheet::SheetMotion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::of(cx);
        let (_, bottom) = crate::insets();
        let live = frame.live;
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.chat_sheet = None;
            this.gallery.menu = false;
            this.keys.open = false;
            cx.notify();
        };
        if let Some(at) = self.sheet_at.filter(|_| !base::is_mobile()) {
            return self.pointer_sheet(at, key, title, rows, live, window, cx);
        }
        let head = div()
            .id("sheet-title")
            .h(px(44.))
            .pt(px(8.))
            .px(px(GUTTER + 4.))
            .flex()
            .items_center()
            .truncate()
            .text_size(fs(14.))
            .text_color(p.faint)
            .relative()
            .child(title)
            .when(live, |el| el.child(sheet::grip(cx, motion, close)));
        let view = cx.entity_id();
        let body = state.fit("sheet-rows", key, v_flex().child(head).children(rows), view, window, cx);
        sheet::scrim("sheet", frame)
            .when(live, |el| el.on_click(cx.listener(move |this, _, _, cx| close(this, cx))))
            .child(
                v_flex()
                    .id("sheet-rows")
                    .relative()
                    .top(px(frame.y))
                    .w_full()
                    .max_w(px(SHEET_W))
                    .pb(px(bottom + 8. + frame.lift()))
                    .rounded_t(px(RADIUS))
                    .bg(p.surface)
                    // A tap between the rows is not a tap outside the sheet.
                    .when(live, |el| el.on_click(|_, _, cx| cx.stop_propagation()))
                    .child(state.probe(view))
                    .child(body),
            )
            .into_any_element()
    }

    /// A sheet a mouse opened on a desktop: a list where the pointer is, like a message's menu.
    /// A click or right click outside closes it, and nothing is dimmed.
    #[expect(clippy::too_many_arguments, reason = "the sheet's own arguments, handed on")]
    fn pointer_sheet(&self, at: Point<Pixels>, key: usize, title: String, rows: Vec<Stateful<Div>>, live: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !live {
            return div().into_any_element();
        }
        let p = Palette::of(cx);
        let view = frame::viewport(window);
        let (top, bottom) = crate::insets();
        let (head_h, row_h) = (32., menu::POINTER_ROW_H);
        let h = head_h + row_h * rows.len() as f32 + 12.;
        let w = f32::from(fs(POINTER_SHEET_W));
        let at = frame::local(window, at);
        let (ax, ay, vw, vh) = (f32::from(at.x), f32::from(at.y), f32::from(view.width), f32::from(view.height));
        let x = if ax + w <= vw - GUTTER { ax } else { ax - w };
        let y = if ay + h <= vh - bottom - GUTTER { ay } else { ay - h };
        let x = x.clamp(GUTTER, (vw - w - GUTTER).max(GUTTER));
        let y = y.clamp(top + GUTTER, (vh - bottom - h - GUTTER).max(top + GUTTER));
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            (this.chat_sheet, this.gallery.menu) = (None, false);
            cx.notify();
        };
        let head = div().h(px(head_h)).px(px(GUTTER)).flex().items_center().truncate().text_size(fs(13.)).text_color(p.faint).child(title);
        let rows = rows.into_iter().map(|row| row.h(px(row_h)).px(px(GUTTER)).gap(px(GUTTER)));
        let list = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .child(v_flex().id("sheet-list").w(px(w)).pb(px(6.)).rounded(px(14.)).bg(p.lifted).occlude().child(head).children(rows))
            .with_animation(SharedString::from(format!("sheet-list-{key}-{ax}-{ay}")), Animation::new(motion::ENTER).with_easing(motion::ease_out), move |el, t| {
                el.top(px(y + 4. * (1. - t))).opacity(t)
            });
        div()
            .id("sheet-list-barrier")
            .absolute()
            .inset_0()
            .occlude()
            .on_click(cx.listener(move |this, _, _, cx| close(this, cx)))
            .on_aux_click(cx.listener(move |this, _, _, cx| close(this, cx)))
            .child(list)
            .into_any_element()
    }
    fn unread_line(n: usize, cx: &App) -> Div {
        let p = Palette::of(cx);
        let rule = || div().h(px(1.)).flex_1().bg(p.rule);
        h_flex().w_full().px(px(GUTTER)).pt(px(GAP)).gap(px(8.)).items_center().text_size(fs(12.)).text_color(p.accent_ink).child(rule()).child(tn!(n, "{n} unread message", "{n} unread messages")).child(rule())
    }

    /// A row that is not a message: a day, a line about the chat. The SDK's read marker draws
    /// nothing; `unread_line` stands where it was when the chat opened.
    fn render_line(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let m = &self.msgs[ix];
        let (text, ink) = match &m.kind {
            Kind::Day => (day_label(m.ts), self.on_wallpaper(p.faint, cx)),
            Kind::Notice => (m.body.clone(), self.on_wallpaper(p.faint, cx)),
            // Joins that follow one another are told once, by the last of them.
            Kind::Joined if self.msgs.get(ix + 1).is_none_or(|next| next.kind != Kind::Joined) => {
                let mut names: Vec<&str> =
                    self.msgs[..=ix].iter().rev().take(MAX_JOINED).take_while(|m| m.kind == Kind::Joined).map(|m| m.sender.as_str()).collect();
                names.reverse();
                (joined_line(&names), self.on_wallpaper(p.faint, cx))
            }
            // So are invitations one person sends one after another.
            Kind::Invited { by } if self.msgs.get(ix + 1).is_none_or(|next| next.kind != m.kind || next.from != m.from) => {
                let mut names: Vec<&str> =
                    self.msgs[..=ix].iter().rev().take(MAX_JOINED).take_while(|row| row.kind == m.kind && row.from == m.from).map(|row| row.sender.as_str()).collect();
                names.reverse();
                let who = people(&names).0;
                let text = if m.own { t!("You invited {object}", object = who) } else { t!("{actor} invited {object}", actor = by, object = who) };
                (text, self.on_wallpaper(p.faint, cx))
            }
            _ => return div().into_any_element(),
        };
        div().w_full().px(px(GUTTER)).pt(px(GAP)).flex().justify_center().text_size(fs(12.)).text_color(ink).child(text).into_any_element()
    }

    /// What became of the user's message at `ix`. Said of the newest message of the chat when it
    /// is the user's, of a tapped one, and of any that failed.
    fn delivery_line(&self, ix: usize, dm: bool) -> Option<Receipt> {
        let m = &self.msgs[ix];
        // The bridge's word on it follows it; the latest counts, except as a step back from delivered.
        let mut state = m.delivery.clone();
        for row in &self.msgs[ix + 1..] {
            if let Kind::Status { target, delivery } = &row.kind
                && *target == m.id
                && !(state == Delivery::Delivered && *delivery == Delivery::Sent)
            {
                state = delivery.clone();
            }
        }
        if let Delivery::Failed(why) = state {
            return Some(Receipt::Failed(why));
        }
        if self.tail != Some(ix) && self.tapped.as_deref() != Some(m.id.as_str()) {
            return None;
        }
        let readers = self.readers(ix);
        if !readers.is_empty() {
            return Some(Receipt::Seen { group: !dm, readers });
        }
        let waited = (chrono::Utc::now().timestamp_millis() as u64).saturating_sub(m.ts) > BRIDGE_WAIT_MS;
        Some(match state {
            Delivery::Sending if m.id.starts_with('$') && waited => Receipt::Sent,
            Delivery::Sending => Receipt::Sending,
            Delivery::Delivered => Receipt::Delivered,
            Delivery::Sent | Delivery::Failed(_) => Receipt::Sent,
        })
    }

    /// Who has read message `ix`, by the receipts on it or under it, each with a name.
    fn readers(&self, ix: usize) -> Vec<(OwnedUserId, String)> {
        let mut readers: Vec<&OwnedUserId> = Vec::new();
        for (user, _) in self.msgs[ix..].iter().flat_map(|row| &row.seen) {
            if !readers.contains(&user) {
                readers.push(user);
            }
        }
        readers.iter().map(|user| ((*user).clone(), self.person_name(user))).collect()
    }

    /// Someone else's message `ix` as its sender's app shows it, where the network says.
    fn heard(&self, ix: usize) -> Option<Receipt> {
        let view = receipt::their_view(self.open_network(), receipt::heard(&self.msgs, ix, &self.own_read))?;
        let me = self.user.clone()?;
        let name = self.msgs.iter().rev().find(|m| m.own && !m.sender.is_empty()).map_or_else(|| me.localpart().to_owned(), |m| m.sender.clone());
        Some(Receipt::Theirs { view, me: (me, name) })
    }

    /// Scrolls to a message and tints it for a moment; one not loaded yet is looked for among
    /// older pages.
    fn reveal(&mut self, id: &str, cx: &mut Context<Self>) {
        self.reveal_within(id, SEEK_PAGES, cx);
    }

    fn reveal_within(&mut self, id: &str, pages: u8, cx: &mut Context<Self>) {
        if let Some(ix) = self.msgs.iter().position(|m| m.id == id) {
            self.seek = None;
            self.timeline.scroll_to_reveal_item(ix);
            self.flash = Some((id.to_owned(), None));
            cx.notify();
        } else if self.more {
            self.seek = Some((id.to_owned(), pages));
            self.load_older(cx);
        }
    }

    /// The emoji the user just gave this message and when its badge was first drawn, once it is.
    /// How far message `ix` has arrived: eased progress and the height its row grows to, while it
    /// grows. Its first frame has no height yet: it is drawn at none and measured. With less motion
    /// nothing grows and only another's message fades in, over `EXIT`.
    fn arriving(&mut self, ix: usize, window: &mut Window, cx: &App) -> Option<(f32, Option<f32>)> {
        let m = &self.msgs[ix];
        let still = cx.reduce_motion();
        if still && m.own {
            return None;
        }
        let arrival = self.arrivals.iter_mut().find(|a| a.id == m.id)?;
        if !still && arrival.height.is_none() {
            // Never measured (not laid out, say): drawn as it is rather than kept at no height.
            if arrival.at.elapsed() > Duration::from_millis(500) {
                return None;
            }
            window.request_animation_frame();
            return Some((0., Some(0.)));
        }
        let since = *arrival.since.get_or_insert_with(Instant::now);
        let length = if still { motion::EXIT } else { motion::ENTER };
        let t = since.elapsed().as_secs_f32() / length.as_secs_f32();
        if t >= 1. {
            return None;
        }
        window.request_animation_frame();
        Some(if still { (t, None) } else { (motion::ease_out(t), arrival.height) })
    }

    /// How far message `id` has grown in, read without starting its clock: 0 until it has.
    fn arrival_level(&self, id: &str, cx: &App) -> Option<f32> {
        let arrival = self.arrivals.iter().find(|a| a.id == id).filter(|_| !cx.reduce_motion())?;
        let Some(since) = arrival.since else { return Some(0.) };
        let t = since.elapsed().as_secs_f32() / motion::ENTER.as_secs_f32();
        (t < 1.).then(|| motion::ease_out(t))
    }

    /// How far the newest own message's state (Sending, Sent, Seen) has faded in since it last
    /// changed, and what it replaced; the first state seen for a message is shown as it is.
    fn status_level(&mut self, ix: usize, mark: &Mark, window: &mut Window, cx: &App) -> Option<(f32, Option<Mark>)> {
        let id = &self.msgs[ix].id;
        match &mut self.status_last {
            Some((on, shown, before, at)) if on == id => {
                if shown != mark {
                    *before = Some(std::mem::replace(shown, mark.clone()));
                    *at = Instant::now();
                }
                fresh(*at, motion::EXIT, window, cx).map(|v| (v, before.clone()))
            }
            last => {
                // A long-past change: nothing to fade.
                *last = Some((id.clone(), mark.clone(), None, Instant::now().checked_sub(motion::EXIT).unwrap_or_else(Instant::now)));
                None
            }
        }
    }

    /// How far the link or quote picture under `key` has faded in since it landed; None once it has.
    fn thumb_level(&mut self, key: &str, window: &mut Window, cx: &App) -> Option<f32> {
        let at = *self.thumb_at.get(key)?;
        let level = fresh(at, motion::ENTER, window, cx);
        if level.is_none() {
            self.thumb_at.remove(key);
        }
        level
    }

    fn bubble_pressed(&mut self, id: String, cx: &mut Context<Self>) {
        if self.menu_open() || self.fwd.selecting() {
            return;
        }
        let since = Instant::now();
        self.bubble_press = Some(BubblePress { id, part: None, since, released: None });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ROW_PRESS_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.bubble_press.as_ref().is_some_and(|b| b.since == since && b.released.is_none()) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The finger that pressed message `id` is on its answer `n`; the bubble's own probe saw it first.
    pub(super) fn part_pressed(&mut self, id: &str, n: usize) {
        if let Some(press) = self.bubble_press.as_mut().filter(|b| b.id == id && b.released.is_none()) {
            press.part = Some(n);
        }
    }

    /// Ends a bubble's press: the finger lifted (a tap), started scrolling, or let go of a long press.
    fn bubble_release(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        let release = move |cx: &mut App| {
            let _ = weak.update(cx, |this, cx| this.bubble_released(cx));
        };
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let scroll = release.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase.bubble() {
                        scroll(cx);
                    }
                });
                let up = release.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.bubble() {
                        up(cx);
                    }
                });
                window.on_mouse_event(move |e: &LongPressEvent, phase, _, cx| {
                    if phase.bubble() && matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                        release(cx);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// The press ended: a tint already shown fades, one not yet shown never comes.
    fn bubble_released(&mut self, cx: &mut Context<Self>) {
        let Some(press) = self.bubble_press.as_mut().filter(|b| b.released.is_none()) else { return };
        if press.since.elapsed() < ROW_PRESS_DELAY {
            self.bubble_press = None;
        } else {
            press.released = Some(Instant::now());
        }
        cx.notify();
    }

    /// How strongly message `id`'s bubble shows a press: at once in full, then fading over `EXIT`.
    /// Also says which of its poll's answers, if any, holds the press.
    fn press_level(&mut self, id: &str, window: &mut Window, cx: &App) -> Option<(Option<usize>, f32)> {
        let press = self.bubble_press.as_ref().filter(|b| b.id == id)?;
        let part = press.part;
        let Some(released) = press.released else { return (press.since.elapsed() >= ROW_PRESS_DELAY).then_some((part, 1.)) };
        let t = released.elapsed().as_secs_f32() / motion::EXIT.as_secs_f32();
        if t >= 1. || cx.reduce_motion() {
            self.bubble_press = None;
            return None;
        }
        window.request_animation_frame();
        Some((part, 1. - motion::ease_out(t)))
    }

    /// Measures an arriving row as it is laid out, for the next frame to grow it to.
    fn arrival_probe(&self, id: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        canvas(
            move |bounds, _, cx| {
                let height = f32::from(bounds.size.height);
                let _ = weak.update(cx, |this, _| {
                    if let Some(arrival) = this.arrivals.iter_mut().find(|a| a.id == id) {
                        arrival.height = Some(height);
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn reaction_since(&mut self, ix: usize) -> Option<(String, Instant)> {
        let (id, key, since) = self.fresh_reaction.as_mut()?;
        let m = &self.msgs[ix];
        if *id != m.id || !m.reactions.iter().any(|r| r.own && menu::same_emoji(&r.key, key)) {
            return None;
        }
        Some((key.clone(), *since.get_or_insert_with(Instant::now)))
    }

    /// How strongly a message a quote led to is tinted, 1 to 0; `None` when it is not.
    fn flash_level(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<f32> {
        let (hold, fade) = (motion::FLASH_HOLD, motion::FLASH_FADE);
        let Some((id, since)) = &mut self.flash else { return None };
        if *id != self.msgs[ix].id {
            return None;
        }
        let since = *since.get_or_insert_with(|| {
            if cx.reduce_motion() {
                // Nothing else asks for a frame when the tint should go.
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(hold + fade).await;
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
                .detach();
            }
            Instant::now()
        });
        let elapsed = since.elapsed();
        if elapsed >= hold + fade {
            self.flash = None;
            return None;
        }
        if cx.reduce_motion() {
            return Some(1.);
        }
        window.request_animation_frame();
        Some(if elapsed < hold { 1. } else { 1. - motion::ease_out((elapsed - hold).as_secs_f32() / fade.as_secs_f32()) })
    }

    /// Follows a pan to the right over a message, as in Signal and iMessage; one that travels far
    /// enough starts a reply.
    fn swipe(&mut self, id: &str, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.fwd.selecting() || self.caps_for(id).reply < 1 {
            return;
        }
        let delta = event.delta.pixel_delta(px(20.), Size::default());
        let now = Instant::now();
        let far = |swipe: &Option<Swipe>| swipe.as_ref().filter(|s| s.lock == Some(true)).map(|s| s.far);
        let before = far(&self.swipe);
        // A message springing back is caught where it is drawn instead of jumping under the finger.
        let caught = match (event.touch_phase, self.swipe_back.as_mut()) {
            (TouchPhase::Started, Some((on, g, _))) if on == id && g.running() => Some(g.step(now)),
            _ => None,
        };
        if caught.is_some() {
            self.swipe_back = None;
        }
        // Where the drawn message is and how fast, for the spring that takes it back.
        let let_go = match event.touch_phase {
            TouchPhase::Ended | TouchPhase::Cancelled => self.swipe.as_ref().filter(|s| s.lock == Some(true)).map(|s| {
                let mut drawn: VecDeque<_> = s.samples.iter().map(|&(at, far)| (at, rubber(far))).collect();
                drawn.push_back((now, rubber(s.far)));
                (rubber(s.far), if event.touch_phase == TouchPhase::Ended { gallery::speed(&drawn) } else { 0. })
            }),
            _ => None,
        };
        let reply = swipe_step(&mut self.swipe, id, f32::from(delta.x), f32::from(delta.y), event.touch_phase, caught, now);
        let after = far(&self.swipe);
        // Following the finger sideways, the pan is the message's: the list must not scroll with it.
        if after.is_some() {
            cx.stop_propagation();
        }
        if let Some((at, speed)) = let_go {
            // Reduced motion: home at once, still remembered so the release is no tap.
            let (at, speed) = if cx.reduce_motion() { (0., 0.) } else { (at, speed) };
            let mut g = motion::Glide::new(motion::RETURN.0, motion::RETURN.1, 0.5, at);
            g.release(0., speed, now);
            self.swipe_back = Some((id.to_owned(), g, now));
        }
        // A tick each way across the reply point.
        #[cfg(target_os = "android")]
        if let (Some(b), Some(a)) = (before, after)
            && (b >= SWIPE_REPLY) != (a >= SWIPE_REPLY)
        {
            motion::haptic(gpui_platform_android::HapticFeedback::Light);
        }
        if let Some(target) = reply {
            self.start_compose(Compose::Reply(target), window, cx);
        } else if before != after {
            cx.notify();
        }
    }

    fn open_chat_sheet(&mut self, id: OwnedRoomId, at: Option<Point<Pixels>>, inside: bool, cx: &mut Context<Self>) {
        self.chat_sheet_inside = inside;
        let network = self.rooms.iter().find(|r| r.id == id).and_then(|r| r.network.as_deref());
        // One profile lookup at the homeserver, which already holds it, so the row shows only when it leads somewhere.
        if self.peer_link.as_ref().is_none_or(|(room, ..)| *room != id) && crate::backend::links_profiles(network) && !self.elsewhere.contains_key(&id) {
            self.peer_link = None;
            self.send(Cmd::PeerIds(id.clone()), cx);
        }
        self.chat_sheet = Some(id);
        self.sheet_at = at;
        (self.disappear.picking, self.mute_picking, self.folders.picking, self.select_text) = (false, false, false, None);
        (self.info.member, self.look.chat_page) = (None, None);
        cx.notify();
    }

    /// Actions for the open chat. Rises with Vaul's sheet curve and falls quicker; the scrim
    /// follows the same progress, so the two never drift apart when reversed halfway.
    fn render_chat_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.chat_sheet.is_some() {
            self.sheet_last = self.chat_sheet.clone();
        }
        let Some(frame) = self.chat_motion.sample(self.chat_sheet.is_some(), window, cx) else {
            (self.sheet_last, self.folders.picking, self.merged.picking, self.look.chat_page, self.select_text) = (None, false, false, None, None);
            return None;
        };
        let live = frame.live;
        let p = Palette::of(cx);
        let room = self.sheet_last.as_ref().and_then(|id| self.rooms.iter().find(|r| &r.id == id))?;
        let (id, title) = (room.id.clone(), room.name.clone());
        if let Some(rows) = self.select_text_rows(cx) {
            return Some(self.sheet(&self.chat_motion, frame, 9, t!("Select text").to_owned(), rows, |this| &mut this.chat_motion, window, cx));
        }
        if self.info.member.is_some()
            && let Some((key, rows)) = self.member_sheet(live, window, cx)
        {
            return Some(self.sheet(&self.chat_motion, frame, key, title, rows, |this| &mut this.chat_motion, window, cx));
        }
        if self.disappear.picking
            && let Some((title, rows)) = self.disappear_sheet(&id, live, cx)
        {
            return Some(self.sheet(&self.chat_motion, frame, 1, title, rows, |this| &mut this.chat_motion, window, cx));
        }
        if self.mute_picking {
            let (title, rows) = self.mute_sheet(room, live, cx);
            return Some(self.sheet(&self.chat_motion, frame, 4, title, rows, |this| &mut this.chat_motion, window, cx));
        }
        if self.folders.picking {
            let (title, rows) = self.folder_sheet(&id, live, cx);
            return Some(self.sheet(&self.chat_motion, frame, 5, title, rows, |this| &mut this.chat_motion, window, cx));
        }
        if self.merged.picking {
            let (title, rows) = self.merge_sheet(room, live, window, cx);
            return Some(self.sheet(&self.chat_motion, frame, 8, title, rows, |this| &mut this.chat_motion, window, cx));
        }
        if let Some((key, title, rows)) = self.chat_page_sheet(room, live, window, cx) {
            return Some(self.sheet(&self.chat_motion, frame, key, title, rows, |this| &mut this.chat_motion, window, cx));
        }
        if self.chat_sheet_inside {
            let [_, _, mute, archive, _] = chat_actions(room);
            return Some(self.inside_sheet(id, title, [mute, archive], frame, window, cx));
        }
        let mut rows: Vec<_> = chat_actions(room)
            .into_iter()
            .map(|(label, icon, action)| {
                let id = id.clone();
                let row = sheet_row(label, icon, label, p.text, window, cx);
                if !live {
                    return row;
                }
                row.on_click(cx.listener(move |this, _, _, cx| {
                    if !this.chat_action(id.clone(), action, true, cx) || !this.mute_picking {
                        this.chat_sheet = None;
                    }
                    cx.notify();
                }))
            })
            .collect();
        if let Some((_, app, url)) = self.peer_link.as_ref().filter(|(room, ..)| *room == id) {
            let url = url.clone();
            let row = sheet_row("open-in-app", IconName::ExternalLink, t!("Open in {app}", app = app), p.text, window, cx);
            rows.push(if live {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    crate::open_link(cx, &url);
                    this.chat_sheet = None;
                    cx.notify();
                }))
            } else {
                row
            });
        }
        // Another account's chat in the shared inbox: what takes its backend's answers waits for the chat to be open.
        let foreign = self.elsewhere.contains_key(&id);
        if !foreign {
            rows.extend(self.disappear_entry(&id, live, cx));
        }
        rows.push(self.folder_entry(live, window, cx));
        let room = room.clone();
        rows.extend(self.merge_entry(&room, live, window, cx));
        if !foreign {
            rows.push(self.leave_row(id, live, window, cx));
        }
        Some(self.sheet(&self.chat_motion, frame, 0, title, rows, |this| &mut this.chat_motion, window, cx))
    }

    /// The open chat's own actions, as Signal has them inside a conversation; the rest stay on the list's sheet.
    fn inside_sheet(
        &mut self,
        id: OwnedRoomId,
        title: String,
        acts: [(&'static str, IconName, ChatAction); 2],
        frame: sheet::SheetFrame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (p, live) = (Palette::of(cx), frame.live);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.chat_sheet = None;
            cx.notify();
        };
        let mut rows = vec![
            sheet_row("chat-info", IconName::Info, t!("Chat info"), p.text, window, cx).when(live, |row| {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    if !this.info_open() {
                        this.toggle_info(cx);
                    }
                }))
            }),
            sheet_row("chat-find", IconName::Search, t!("Search"), p.text, window, cx).when(live, |row| {
                row.on_click(cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.open_find(window, cx);
                }))
            }),
        ];
        for (label, icon, action) in acts {
            let id = id.clone();
            rows.push(sheet_row(label, icon, label, p.text, window, cx).when(live, |row| {
                // Mute opens the same choice of how long as the list's sheet.
                row.on_click(cx.listener(move |this, _, _, cx| {
                    if !this.chat_action(id.clone(), action, true, cx) || !this.mute_picking {
                        close(this, cx);
                    }
                    cx.notify();
                }))
            }));
        }
        // Seen, not read: the chat goes back to the list marked, as one left for later.
        rows.push(sheet_row("chat-unread", IconName::Mail, t!("Mark as unread"), p.text, window, cx).when(live, |row| {
            let id = id.clone();
            row.on_click(cx.listener(move |this, _, _, cx| {
                close(this, cx);
                if this.chat_action(id.clone(), ChatAction::Unread(true), false, cx) {
                    if cfg!(target_os = "android") { this.pop_room(cx) } else { this.close_room(cx) }
                }
                cx.notify();
            }))
        }));
        // Above Archive, as Signal orders them.
        if let Some(row) = self.disappear_entry(&id, live, cx) {
            rows.insert(3, row);
        }
        rows.push(self.folder_entry(live, window, cx));
        if let Some(room) = self.rooms.iter().find(|r| r.id == id).cloned() {
            rows.extend(self.merge_entry(&room, live, window, cx));
        }
        rows.push(self.leave_row(id, live, window, cx));
        self.sheet(&self.chat_motion, frame, 0, title, rows, |this| &mut this.chat_motion, window, cx)
    }

    /// Who is writing, over the composer. It grows from nothing and shrinks back, so the messages
    /// above it move with it instead of jumping; a second writer joining only changes the words.
    fn render_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = Palette::of(cx);
        let present = !self.typing.is_empty();
        if present {
            let names: Vec<&str> = self.typing.iter().map(String::as_str).collect();
            let (who, many) = people(&names);
            self.typing_last = if many { t!("{who} are typing…", who = who) } else { t!("{who} is typing…", who = who) }.into();
        }
        let room = self.open.as_ref().map(ToString::to_string).unwrap_or_default();
        let shown = Presence::new(("typing", room), present).transition(if present { motion::enter() } else { motion::exit() }).sample(window, cx);
        if !shown.should_render() {
            return None;
        }
        let (v, faint) = (shown.progress, p.faint);
        // Each frame of it redraws the whole window (gpui marks every ancestor view dirty), and a
        // bridge may keep someone typing for minutes: 8 frames a second still reads as a pulse.
        let pulse = Animation::new(Duration::from_millis(1200)).repeat().with_max_fps(8.);
        let dots = h_flex().gap(px(3.)).with_animation("typing-dots", pulse, move |el, t| {
            el.children((0..3).map(|n| {
                let phase = (t - n as f32 * 0.2).rem_euclid(1.);
                let level = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
                div().size(px(4.)).rounded_full().bg(faint).opacity(0.3 + 0.7 * level)
            }))
        });
        Some(
            div().flex_none().overflow_hidden().h((px(6.) + fs(16.)) * v).opacity(v).child(
                h_flex()
                    .px(px(GUTTER + GAP))
                    .pt(px(6.))
                    .gap(px(6.))
                    .text_size(fs(12.))
                    .line_height(fs(16.))
                    .text_color(faint)
                    .child(dots)
                    .child(self.typing_last.clone()),
            ),
        )
    }

    /// What the composer is replying to or editing, with a way out. It opens and closes over the
    /// composer rather than pushing the chat at once; Escape takes it away at once.
    fn render_compose_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = Palette::of(cx);
        let target = match &self.compose {
            Compose::New => None,
            Compose::Reply(id) | Compose::Edit(id) => Some(id),
        };
        let current = target.map(|id| {
            let found = self.msgs.iter().find(|m| &m.id == id);
            let quote = found.map_or_else(|| Quote::unknown(id.clone(), QuoteState::Missing), Msg::quote);
            let (icon, title) = match (&self.compose, found) {
                (Compose::Edit(_), _) => (Some(IconName::Pencil), t!("Editing message").into()),
                (_, Some(m)) if m.own => (None, t!("You").into()),
                (_, Some(m)) => (None, m.sender.clone().into()),
                _ => (None, t!("Replying").into()),
            };
            (icon, title, quote)
        });
        let present = current.is_some();
        if current.is_some() {
            self.strip_last = current;
            self.strip_sent = false;
        }
        let room = self.open.as_ref().map(ToString::to_string).unwrap_or_default();
        // Closed by sending, it shrinks as the message grows in, on the same curve and length, so
        // the two add up to one movement.
        let shown = Presence::new((("compose-strip", self.strip_epoch), room), present)
            .transition(if present || self.strip_sent { motion::enter() } else { motion::exit() })
            .sample(window, cx);
        if !shown.should_render() {
            self.strip_last = None;
            self.strip_sent = false;
            return None;
        }
        let (icon, title, quote) = self.strip_last.clone()?;
        let thumb = self.thumbs.get(&quote.id).cloned().map(|image| (image, 1.));
        let leaving = shown.phase == PresencePhase::Exiting;
        let v = shown.progress;
        Some(
            div().flex_none().overflow_hidden().max_h(px(STRIP_H * v)).opacity(v).child(
                h_flex()
                    .mx(px(GUTTER))
                    .mt(px(8.))
                    .p(px(8.))
                    .gap(px(8.))
                    .rounded(px(RADIUS))
                    .bg(p.surface)
                    .child(quote_inset(&quote, Some((icon, title)), p, thumb).flex_1())
                    .child(round_button("cancel-compose", IconName::X, t!("Cancel"), cx).when(!leaving, |el| {
                        el.on_click(cx.listener(|this, _, window, cx| {
                            this.start_compose(Compose::New, window, cx);
                        }))
                    })),
            ),
        )
    }

    /// Locked encrypted messages: one row under the chat list's filters, the code's field only once asked for.
    fn render_recovery(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.need_recovery || self.recovery_later {
            return None;
        }
        let p = Palette::of(cx);
        let open = self.recovery_open;
        let head = h_flex()
            .id("recovery-row")
            .min_h(px(TAP))
            .py(px(6.))
            .pl(px(GAP))
            .gap(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.recovery_open = !this.recovery_open;
                cx.notify();
            }))
            .child(Icon::new(IconName::LockOpen).size_4().flex_none().text_color(p.warning))
            // A narrow column wraps it rather than cut the words short.
            .child(div().flex_1().min_w_0().text_color(p.warning).child(t!("Unlock encrypted messages")))
            .child(Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown }).size_4().flex_none().text_color(p.faint));
        let later = h_flex()
            .id("recovery-later")
            .h(px(TAP))
            .px(px(GAP))
            .flex_none()
            .rounded_full()
            .cursor_pointer()
            .text_color(p.muted)
            .on_click(cx.listener(|this, _, _, cx| {
                this.recovery_later = true;
                cx.notify();
            }))
            .child(t!("Later"));
        Some(
            v_flex()
                .flex_none()
                .mx(px(GUTTER))
                .mt(px(4.))
                .rounded(px(RADIUS))
                .bg(p.warning_bg)
                .text_size(fs(14.))
                .line_height(fs(20.))
                .child(h_flex().child(head.flex_1().min_w_0()).child(later))
                .when(open, |el| {
                    el.child(
                        v_flex()
                            .px(px(GAP))
                            .pb(px(GAP))
                            .gap(px(10.))
                            .child(div().text_color(p.muted).child(t!(
                                "Encrypted messages are locked on this device. Copy your recovery code from another device where you are signed in (in Unisend: Settings, Devices), then paste it here."
                            )))
                            .child(div().w_full().child(Input::new(&self.recovery)))
                            .children(self.recovery_error.clone().map(|e| div().text_color(p.negative).child(e)))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .justify_end()
                                    .child(
                                        Button::new("paste-recovery")
                                            .h(px(TAP))
                                            .px(px(GUTTER))
                                            .label(t!("Paste"))
                                            .on_click(cx.listener(|this, _, window, cx| this.paste_recovery(window, cx))),
                                    )
                                    .child(
                                        Button::new("recover")
                                            .primary()
                                            .h(px(TAP))
                                            .px(px(GUTTER))
                                            .label(t!("Unlock"))
                                            .loading(self.busy)
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| this.recover(window, cx))),
                                    ),
                            ),
                    )
                }),
        )
    }

    fn render_banners(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        // Fades and opens in, closes and fades out; it sits above everything, so opening its
        // height moves the screen down instead of covering it.
        let offline = Presence::new("offline", self.offline).transition(if self.offline { motion::enter() } else { motion::exit() }).sample(window, cx);
        // The card keeps its words while it leaves; its measured height lets the space open and close with it.
        let live_error = self.error.is_some();
        let error = Presence::new("error-card", live_error).transition(if live_error { motion::enter() } else { motion::exit() }).sample(window, cx);
        let probe = window.use_keyed_state("error-card-last", cx, |_, _| ErrorCard { last: None, height: Rc::new(Cell::new(0.)) });
        if let Some(e) = &self.error {
            if probe.read(cx).last.as_ref() != Some(e) {
                probe.update(cx, |c, _| c.last = Some(e.clone()));
            }
        } else if !error.should_render() && probe.read(cx).last.is_some() {
            probe.update(cx, |c, _| c.last = None);
        }
        let (text, card_h) = probe.read_with(cx, |c, _| (c.last.clone().unwrap_or_default(), c.height.clone()));
        let update = self.render_update_notice(cx);
        let card = || v_flex().mx(px(GUTTER)).mt(px(8.)).p(px(GAP)).gap(px(10.)).rounded(px(RADIUS)).text_size(fs(14.)).line_height(fs(20.));
        v_flex()
            // Being retried: a state, said quietly, that goes away by itself.
            .when(offline.should_render(), |el| {
                el.child(
                    div()
                        .h(px(28. * offline.progress))
                        .overflow_hidden()
                        .opacity(offline.progress)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(fs(12.))
                        .text_color(p.faint)
                        .child(t!("Connection lost. Reconnecting…")),
                )
            })
            .children(update)
            .when(error.should_render(), |el| {
                let measured = card_h.get();
                el.child(
                    div()
                        .overflow_hidden()
                        .opacity(error.progress)
                        .when(error.progress < 1., |el| el.h(px(measured * error.progress)))
                        .child(
                            card()
                                .relative()
                                .bg(p.surface)
                                .child(canvas(|_, _, _| {}, move |bounds, _, _, _| card_h.set(f32::from(bounds.size.height))).absolute().inset_0())
                                .child(div().text_color(p.negative).child(text))
                                .child(h_flex().justify_end().child(
                                    h_flex()
                                        .id("dismiss-error")
                                        .h(px(TAP))
                                        .px(px(GUTTER + 4.))
                                        .rounded_full()
                                        .bg(p.raised)
                                        .cursor_pointer()
                                        .when(live_error, |el| {
                                            el.on_click(cx.listener(|this, _, _, cx| {
                                                this.error = None;
                                                cx.notify();
                                            }))
                                        })
                                        .child(t!("Dismiss")),
                                )),
                        ),
                )
            })
    }
}

/// The error card's words, kept while it fades out, and its height as last painted.
struct ErrorCard {
    last: Option<SharedString>,
    height: Rc<Cell<f32>>,
}

/// Bar across the top of a screen. It shares the ground: no line, no fill.
fn header() -> Div {
    h_flex().h(px(BAR_H)).flex_none().px(px(GUTTER - 10.)).gap(px(4.)).items_center()
}

/// A sign-in card in the middle of the screen, scrolled instead of cut when the keyboard leaves
/// less room than it needs.
/// `stickers` lie under the card, in the room it leaves.
fn sign_in_screen(id: &'static str, card: impl IntoElement, stickers: impl IntoElement) -> Stateful<Div> {
    div().id(id).size_full().overflow_y_scroll().child(v_flex().relative().w_full().min_h_full().items_center().justify_center().p(px(GUTTER + 8.)).child(stickers).child(card))
}

/// The app's face over each sign-in screen: its icon, its name and what it is.
fn sign_in_brand(cx: &App) -> Div {
    static LOGO: std::sync::LazyLock<Arc<Image>> = std::sync::LazyLock::new(|| {
        let png = include_bytes!("../packaging/linux/icons/hicolor/256x256/apps/dev.gpui.beeper.png");
        Arc::new(Image::from_bytes(ImageFormat::PNG, png.to_vec()))
    });
    v_flex()
        .items_center()
        .gap(px(6.))
        .pb(px(GAP))
        .child(img(LOGO.clone()).size(px(80.)).mb(px(6.)))
        .child(screen_title("Unisend"))
        .child(div().text_size(fs(14.)).line_height(fs(20.)).text_color(Palette::of(cx).muted).text_center().child(t!("All your chats in one private app.")))
}

/// What a sign-in screen asks for, over its fields.
fn sign_in_heading(title: impl Into<SharedString>, hint: impl Into<SharedString>, cx: &App) -> Div {
    v_flex()
        .gap(px(2.))
        .pb(px(4.))
        .child(div().text_size(fs(16.)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(div().text_size(fs(14.)).line_height(fs(20.)).text_color(Palette::of(cx).muted).child(hint.into()))
}

fn screen_title(title: impl Into<SharedString>) -> Div {
    div().text_size(fs(22.)).line_height(fs(28.)).font_weight(FontWeight::SEMIBOLD).child(title.into())
}

/// An icon to tap, with a finger-sized target.
/// A round icon button; `label` is what a screen reader says for it and, on a desktop, its tooltip.
fn round_button(id: impl Into<ElementId>, icon: IconName, label: &'static str, cx: &App) -> Stateful<Div> {
    let p = Palette::of(cx);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .when(!base::is_mobile(), |el| el.tooltip(move |window, cx| Tooltip::new(label).build(window, cx)))
        .size(px(TAP))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .when(!base::is_mobile(), |el| el.hover(|el| el.bg(p.surface)))
        .active(|el| el.bg(p.raised))
        .when(!base::is_mobile(), |el| keynav::reachable(el, cx))
        .child(Icon::new(icon).size_5())
}

/// A profile picture the user can open full-screen, when there is one to open.
fn viewable(avatar: Div, id: impl Into<ElementId>, shown: bool, open: impl Fn(&mut BeeperApp, &mut Context<BeeperApp>) + 'static, cx: &mut Context<BeeperApp>) -> AnyElement {
    if !shown {
        return avatar.into_any_element();
    }
    avatar
        .id(id)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            open(this, cx);
        }))
        .into_any_element()
}

/// A chat's or a person's picture; until there is one, initials on a neutral disc.
fn avatar(name: &str, image: Option<&Option<Arc<Image>>>, size: f32, cx: &App) -> Div {
    let p = Palette::of(cx);
    let disc = div().size(px(size)).flex_none();
    match image.cloned().flatten() {
        Some(image) => disc.child(img(image).size_full().rounded_full().object_fit(ObjectFit::Cover)),
        None => {
            let initials = crate::initials(name);
            disc.flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(p.raised)
                .text_color(p.muted)
                .text_size(px(size * 0.36))
                .font_weight(FontWeight::SEMIBOLD)
                .child(initials)
        }
    }
}

/// A chat's picture: its own; the note to self's notebook; else the name's initials.
fn room_avatar(r: &RoomSummary, avatars: &HashMap<OwnedRoomId, Option<Arc<Image>>>, size: f32, cx: &App) -> Div {
    let image = avatars.get(&r.id);
    if r.note && image.is_none_or(Option::is_none) {
        let p = Palette::of(cx);
        return div().size(px(size)).flex_none().flex().items_center().justify_center().rounded_full().bg(p.raised).text_color(p.muted).child(Icon::new(IconName::NotebookPen).size(px(size * 0.45)));
    }
    avatar(&r.name, image, size, cx)
}

/// What can be done with a chat, each as the opposite of its current state.
/// Whether a chat belongs to a section of the list, before the unread filter and the search.
/// An upgraded room leaves the list once the user is in the room that replaced it.
fn replaced(rooms: &[RoomSummary], r: &RoomSummary) -> bool {
    r.moved_to.as_ref().is_some_and(|next| rooms.iter().any(|s| &s.id == next && s.pending.is_none()))
}

fn in_view(view: View, r: &RoomSummary) -> bool {
    match view {
        View::Inbox => !r.archived && !r.low_priority,
        View::Archive => r.archived,
        View::LowPriority => r.low_priority && !r.archived,
    }
}

fn chat_actions(room: &RoomSummary) -> [(&'static str, IconName, ChatAction); 5] {
    [
        if room.is_unread() {
            (t!("Mark as read"), IconName::MailOpen, ChatAction::Unread(false))
        } else {
            (t!("Mark as unread"), IconName::Mail, ChatAction::Unread(true))
        },
        if room.pinned { (t!("Unpin"), IconName::PinOff, ChatAction::Pin(false)) } else { (t!("Pin"), IconName::Pin, ChatAction::Pin(true)) },
        if room.muted {
            (t!("Unmute"), IconName::Bell, ChatAction::Mute(RoomNotificationMode::AllMessages))
        } else {
            (t!("Mute"), IconName::BellOff, ChatAction::Mute(mute::MUTE))
        },
        if room.archived {
            (t!("Unarchive"), IconName::ArchiveRestore, ChatAction::Archive(false))
        } else {
            (t!("Archive|verb"), IconName::Archive, ChatAction::Archive(true))
        },
        if room.low_priority {
            (t!("Move to chats"), IconName::Inbox, ChatAction::LowPriority(false))
        } else {
            (t!("Move to low priority"), IconName::ChevronsDown, ChatAction::LowPriority(true))
        },
    ]
}

/// Who joined, one after another, as one line: "You and Ann joined" takes the plural of "you".
fn joined_line(names: &[&str]) -> String {
    let who = people(names).0;
    match names {
        [one] if *one == t!("You") => t!("You joined").to_owned(),
        _ if names.contains(&t!("You")) => t!("{who} joined|with you", who = who),
        _ => tn!(names.len(), "{who} joined", "{who} joined", who = who),
    }
}

/// Names as a phrase, and whether it stands for more than one person: "Ann", "Ann and Bob",
/// "Ann, Bob and 3 others".
fn people(names: &[&str]) -> (String, bool) {
    match names {
        [] => (String::new(), false),
        [one] => ((*one).to_owned(), *one == t!("You")),
        [one, two] => (t!("{one} and {two}", one = one, two = two), true),
        [one, two, three] => (t!("{one}, {two} and {three}", one = one, two = two, three = three), true),
        [one, two, rest @ ..] => (tn!(rest.len(), "{one}, {two} and {n} other", "{one}, {two} and {n} others", one = one, two = two), true),
    }
}

/// Where a link preview's picture is kept among the thumbnails.
fn link_key(message: &str) -> String {
    format!("{message}#link")
}

/// A picture's size in a bubble: its own shape, within what a bubble may take. `room` is the
/// bubble's width for content.
/// A picture's size in a bubble: its own shape, within what a bubble may take, widened to `at_least`
/// (its caption's width) up to that limit; a picture so widened past the height limit is cropped.
fn picture_size(media: &Media, room: f32, at_least: f32) -> (f32, f32) {
    let max = if media.kind == MediaKind::Sticker { (140., 140.) } else { (room.min(260.), 320.) };
    fit(media.dims, max, at_least)
}

/// The size to lay a picture out by: the event's, unless the thumbnail's shape (`seen`) differs
/// from it by more than a small thumbnail's rounding, as when a bridge sends none or the wrong one;
/// then `seen`'s shape at the larger of the two sizes.
fn true_dims(said: Option<(u32, u32)>, seen: (u32, u32)) -> (u32, u32) {
    let ratio = |(w, h): (u32, u32)| w.max(1) as f32 / h.max(1) as f32;
    match said {
        Some(said) if (ratio(said) / ratio(seen) - 1.).abs() < 0.04 => said,
        _ => {
            let long = said.map_or(0, |(w, h)| w.max(h)).max(seen.0.max(seen.1)) as f32;
            let scale = long / seen.0.max(seen.1).max(1) as f32;
            (((seen.0 as f32 * scale).round() as u32).max(1), ((seen.1 as f32 * scale).round() as u32).max(1))
        }
    }
}

fn fit(dims: Option<(u32, u32)>, (max_w, max_h): (f32, f32), at_least: f32) -> (f32, f32) {
    let (w, h) = dims.map_or((max_w, max_w * 0.75), |(w, h)| (w.max(1) as f32, h.max(1) as f32));
    let scale = (max_w / w).min(max_h / h).min(1.);
    let (w, h) = ((w * scale).max(80.), (h * scale).max(60.));
    let grow = (at_least.min(max_w) / w).max(1.);
    (w * grow, (h * grow).min(max_h))
}

/// The width a message's text takes unwrapped: its widest line, at the bubble's text size.
fn text_width(text: &str, window: &Window) -> f32 {
    let style = window.text_style();
    let size = fs(16.);
    // shortcut: the widest of the first 20 lines, enough for a caption to reach the limit.
    text.lines().take(20).map(|line| f32::from(window.text_system().shape_line(line.to_owned().into(), size, &[style.to_run(line.len())], None).width)).fold(0., f32::max)
}

/// Writes pasted pictures to `dir` as files to send, named only by kind and order.
fn save_pasted(dir: &std::path::Path, images: Vec<Image>) -> Vec<PathBuf> {
    if images.is_empty() {
        return Vec::new();
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    if let Err(e) = std::fs::create_dir_all(dir) {
        log::warn!("pasted picture: {e}");
        return Vec::new();
    }
    let one = images.len() == 1;
    images
        .into_iter()
        .enumerate()
        .filter_map(|(ix, image)| {
            // The name travels with a picture sent as a file; the stamp keeps two pastes apart on disk.
            let ext = match image.format.mime_type() {
                "image/jpeg" => "jpg",
                "image/svg+xml" => "svg",
                mime => mime.strip_prefix("image/").filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("bin"),
            };
            let name = if one { format!("image.{ext}") } else { format!("image-{}.{ext}", ix + 1) };
            let folder = dir.join(format!("{stamp}-{ix}"));
            let path = folder.join(name);
            std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&path, &image.bytes)).map_err(|e| log::warn!("pasted picture: {e}")).ok().map(|()| path)
        })
        .collect()
}

/// Rounds a bubble: `top` and `bottom` are its corners on the sender's side.
fn corners<E: Styled>(el: E, own: bool, top: f32, bottom: f32) -> E {
    if own {
        el.rounded_l(px(RADIUS)).rounded_tr(px(top)).rounded_br(px(bottom))
    } else {
        el.rounded_r(px(RADIUS)).rounded_tl(px(top)).rounded_bl(px(bottom))
    }
}

/// A body too long to show whole at first: past `LONG_LINES` lines, a long paragraph counting
/// as several.
fn long(body: &str) -> bool {
    body.lines().map(|line| line.chars().count().div_ceil(LINE_CHARS).max(1)).sum::<usize>() > LONG_LINES
}

/// Whether a message is one to three emoji and nothing else. Flags (two regional indicators),
/// skin tones and sequences joined by U+200D count as one.
fn emoji_only(text: &str) -> bool {
    let (mut count, mut joined, mut half_flag) = (0, false, false);
    for c in text.chars() {
        match u32::from(c) {
            0x200D => {
                joined = true;
                continue;
            }
            0xFE0F | 0x20E3 | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F => continue,
            0x1F1E6..=0x1F1FF => {
                if !half_flag {
                    count += 1;
                }
                half_flag = !half_flag;
            }
            0x1F000..=0x1FAFF | 0x2190..=0x21FF | 0x2300..=0x23FF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0xA9 | 0xAE | 0x2122 => {
                if !joined {
                    count += 1;
                }
            }
            _ if c.is_whitespace() => {}
            _ => return false,
        }
        joined = false;
    }
    (1..=3).contains(&count)
}

/// An attachment drawn as its picture rather than as a file's row. A video whose event leaves out
/// its size, as bridges' often do, takes `picture_size`'s 4:3 and still plays.
fn drawn_as_picture(media: &Media) -> bool {
    matches!(media.kind, MediaKind::Image | MediaKind::Sticker | MediaKind::Video)
}

/// A message that may join a pile of pictures: a photo or video alone, kept, not a reply or a link.
fn pileable(m: &Msg) -> bool {
    !m.deleted && m.reply.is_none() && m.link.is_none() && m.media.as_ref().is_some_and(|media| !media.once && matches!(media.kind, MediaKind::Image | MediaKind::Video))
}

/// Key of the thumbnail of the message a reply quotes, in the thumbnail cache.
fn quote_key(message: &str) -> String {
    format!("{message}#quote")
}

/// The palette of what is drawn inside a message's bubble: an own one may carry a color of the
/// user's choosing.
fn inside_of(m: &Msg, p: Palette) -> Palette {
    if m.own { p.in_own_bubble() } else { p }
}

/// A quoted message: who wrote it and what it says, behind a bar that tells it from a link's card.
/// `heading` takes the place of the sender (the compose strip's title), with one line of
/// text under it. `inside` is the palette of what it sits in.
/// `thumb` is the quoted picture with how far it has faded in.
fn quote_inset(q: &Quote, heading: Option<(Option<IconName>, SharedString)>, inside: Palette, thumb: Option<(Arc<Image>, f32)>) -> Stateful<Div> {
    let line = |size: f32, height: f32| div().text_size(fs(size)).line_height(fs(height));
    let lines = if heading.is_some() { 1 } else { 2 };
    let top = match heading {
        Some((icon, title)) => Some((icon, title)),
        None => (q.state == QuoteState::Ready).then(|| (None, if q.own { t!("You").into() } else { SharedString::from(q.sender.clone()) })),
    };
    let top = top.map(|(icon, title)| {
        h_flex()
            .gap(px(4.))
            .min_w_0()
            .text_color(inside.text)
            .children(icon.map(|icon| Icon::new(icon).size_3p5().flex_none()))
            .child(line(13., 18.).min_w_0().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
    });
    let quiet = |text: &'static str| line(14., 19.).italic().text_color(inside.faint).child(text);
    let body = match q.state {
        QuoteState::Loading => line(14., 19.).text_color(inside.faint).child(t!("Loading…")).into_any_element(),
        QuoteState::Missing => h_flex()
            .gap(px(4.))
            .text_color(inside.faint)
            .child(Icon::new(IconName::Unlink).size_3p5().flex_none())
            .child(quiet(t!("Message unavailable")))
            .into_any_element(),
        QuoteState::Ready if q.deleted => quiet(t!("Message deleted")).into_any_element(),
        QuoteState::Ready => {
            let (icon, text) = quote_label(q);
            h_flex()
                .items_start()
                .gap(px(4.))
                .min_w_0()
                .text_color(inside.muted)
                // Centerd on the first line of text.
                .children(icon.map(|icon| Icon::new(icon).size_3p5().flex_none().mt(px(2.5))))
                .child(line(14., 19.).flex_1().min_w_0().line_clamp(lines).text_ellipsis().child(text))
                .into_any_element()
        }
    };
    let pictured = q.media.as_ref().filter(|media| matches!(media.kind, MediaKind::Image | MediaKind::Video | MediaKind::Sticker));
    let picture = pictured.map(|media| {
        let sticker = media.kind == MediaKind::Sticker;
        div()
            .relative()
            .flex_none()
            .size(px(40.))
            .m(px(7.))
            .ml(px(0.))
            .overflow_hidden()
            .when(!sticker, |el| el.rounded(px(6.)))
            .map(|el| match thumb {
                Some((image, shown)) => el
                    // The placeholder's ground stays under the picture while it fades in.
                    .when(shown < 1. && !sticker, |el| el.bg(inside.text.opacity(0.07)))
                    .child(img(image).size_full().when(!sticker, |el| el.rounded(px(6.))).object_fit(if sticker { ObjectFit::Contain } else { ObjectFit::Cover }).opacity(shown)),
                None => el.flex().items_center().justify_center().bg(inside.text.opacity(0.07)).text_color(inside.faint).child(
                    Icon::new(match media.kind {
                        MediaKind::Video => IconName::Video,
                        MediaKind::Sticker => IconName::Sticker,
                        _ => IconName::Image,
                    })
                    .size_4(),
                ),
            })
            .when(media.kind == MediaKind::Video, |el| {
                el.child(
                    div().absolute().inset_0().flex().items_center().justify_center().child(
                        div().size(px(20.)).flex().items_center().justify_center().rounded_full().bg(gpui::black().opacity(0.5)).text_color(gpui::white()).child(Icon::new(IconName::Play).size_3()),
                    ),
                )
            })
    });
    h_flex()
        .id(SharedString::from(format!("{}#inset", q.id)))
        .min_w_0()
        .items_stretch()
        .rounded(px(12.))
        .bg(inside.text.opacity(0.07))
        // A neutral bar inside, where a mention's accent bar stands outside the bubble.
        .child(div().flex_none().w(px(3.)).ml(px(7.)).my(px(7.)).rounded_full().bg(inside.text.opacity(0.4)))
        .child(v_flex().flex_1().min_w_0().pl(px(8.)).pr(px(10.)).py(px(7.)).children(top).child(body))
        .children(picture)
}

/// What a quote says about a message's content: an icon for what is not text, and its caption or
/// a label.
/// What a screen reader says for a message: who, what, when, and what became of it.
fn spoken(m: &Msg) -> String {
    let who = if m.own { t!("You").to_owned() } else { m.sender.clone() };
    let media = m.media.as_ref().map(|media| match media.kind {
        MediaKind::Image => t!("Photo").to_owned(),
        MediaKind::Video => t!("Video").to_owned(),
        MediaKind::Sticker => t!("Sticker").to_owned(),
        MediaKind::Voice => t!("Voice message").to_owned(),
        MediaKind::Audio => format!("{}, {}", t!("Audio"), media.name),
        MediaKind::File => media.name.clone(),
    });
    let what = if m.deleted {
        t!("Message deleted").to_owned()
    } else if let Some(poll) = &m.poll {
        t!("Poll: {text}", text = poll.question)
    } else {
        [media, (!m.body.is_empty()).then(|| m.body.clone()), m.place.is_some().then(|| t!("Location").to_owned())].into_iter().flatten().collect::<Vec<_>>().join(", ")
    };
    let mut parts = vec![format!("{who}: {what}"), clock(m.ts)];
    parts.extend(m.edited.then(|| t!("Edited").to_owned()));
    parts.extend(m.reactions.iter().map(|r| format!("{} {}", r.key, r.count)));
    parts.extend((m.replies > 0).then(|| tn!(m.replies, "{n} reply", "{n} replies")));
    parts.join(", ")
}

fn quote_label(q: &Quote) -> (Option<IconName>, String) {
    let or = |label: &str| if q.text.is_empty() { label.to_owned() } else { q.text.clone() };
    if q.poll {
        return (Some(IconName::ChartBar), t!("Poll: {text}", text = q.text));
    }
    if q.place {
        return (Some(IconName::MapPin), or(t!("Location")));
    }
    let Some(media) = &q.media else { return (None, q.text.clone()) };
    match media.kind {
        MediaKind::Image => (Some(IconName::Image), or(t!("Photo"))),
        MediaKind::Video => (Some(IconName::Video), or(t!("Video"))),
        MediaKind::Sticker => (Some(IconName::Sticker), or(t!("Sticker"))),
        MediaKind::Voice => (Some(IconName::Mic), media.duration.map_or_else(|| t!("Voice message").to_owned(), |d| format!("{} \u{b7} {}", t!("Voice message"), length(d)))),
        MediaKind::Audio => (Some(IconName::Music), or(&format!("{} \u{b7} {}", t!("Audio"), media.name))),
        MediaKind::File => (Some(IconName::File), or(&media.name)),
    }
}

/// How far a message follows a sideways pan: all the way to the reply point, then a third of
/// the rest, so the pan meets resistance instead of a wall.
fn rubber(far: f32) -> f32 {
    if far <= SWIPE_REPLY { far } else { SWIPE_REPLY + motion::rubber_band(far - SWIPE_REPLY, SWIPE_STRETCH) }
}

fn unrubber(drawn: f32) -> f32 {
    if drawn <= SWIPE_REPLY { drawn } else { SWIPE_REPLY + motion::unrubber_band(drawn - SWIPE_REPLY, SWIPE_STRETCH) }
}

/// Whether messages added at the end of the open chat are news to show arriving: not the first
/// load (`len_before` 0), not a page of history (more than `MAX_ARRIVALS` in one go), and not
/// what the chat catches up on just after it opened.
fn arrived(len_before: usize, appended_in_batch: usize, open_for: Duration) -> bool {
    len_before > 0 && appended_in_batch <= MAX_ARRIVALS && open_for >= Duration::from_millis(500)
}

/// A finger on a message's bubble: when it landed, and when the press ended (it then fades).
struct BubblePress {
    id: String,
    /// A poll's answer under the finger, which then shows the press instead of the whole bubble.
    part: Option<usize>,
    since: Instant,
    released: Option<Instant>,
}

/// A message that just arrived at the end of the open chat.
struct Arrival {
    id: String,
    at: Instant,
    /// Its row's height, measured the frame after it was first drawn with none.
    height: Option<f32>,
    /// When it began to grow: the first frame its height was known.
    since: Option<Instant>,
}

/// Eased progress of a motion that began at `since`, asking for the next frame while it lasts;
/// `None` once it is over, or at once when the system asks for less motion. A clock kept by the
/// app rather than by the element, so a row scrolled away and back does not replay it.
fn fresh(since: Instant, length: Duration, window: &mut Window, cx: &App) -> Option<f32> {
    let t = since.elapsed().as_secs_f32() / length.as_secs_f32();
    (t < 1. && !cx.reduce_motion()).then(|| {
        window.request_animation_frame();
        motion::ease_out(t)
    })
}

/// Punctuation after an address ends the sentence, not the address; a closing bracket with no
/// opening one inside belongs to the sentence too.
fn trim_end(mut s: &str) -> &str {
    loop {
        let cut = s.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        let cut = if cut.ends_with(')') && !cut.contains('(') { &cut[..cut.len() - 1] } else { cut };
        if cut.len() == s.len() {
            return s;
        }
        s = cut;
    }
}

/// Byte ranges of the web addresses written in a text.
fn urls(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|at| from + at) {
        let rest = &text[at..];
        let scheme = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            0
        };
        let len = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"')).unwrap_or(rest.len());
        let url = trim_end(&rest[..len]);
        let inside_word = text[..at].ends_with(|c: char| c.is_alphanumeric());
        if scheme > 0 && !inside_word && url.len() > scheme {
            out.push(at..at + url.len());
        }
        from = at + len.max(4);
    }
    out
}

/// What a tap in a message's text hands to the view.
#[derive(Clone)]
pub(super) enum Tapped {
    /// A Matrix ID, room alias, `matrix.to` link or `matrix:` URI, which the view offers a chat with.
    Chat(String),
    /// A link whose text names another site than the one it opens (`misleading`).
    Check { url: String, shown: String },
}

impl Global for Tapped {}

/// A tap's target in a message, the byte range it covers and what the tap does with it.
type Tap = (std::ops::Range<usize>, String);

/// What a tap on a message's text follows, as `rich::follow` takes it: a web address, an e-mail
/// address (`mailto:`), a Matrix ID or room alias, a site named without `https://`, a phone number
/// (`tel:`) or a code to copy (its digits). An earlier kind wins where two overlap.
fn taps(text: &str) -> Vec<Tap> {
    let mut found: Vec<Tap> = urls(text).into_iter().map(|r| (r.clone(), text[r].to_owned())).collect();
    for more in [emails(text), matrix_ids(text), sites(text), numbers(text)] {
        let free: Vec<_> = more.into_iter().filter(|(c, _)| found.iter().all(|(u, _)| c.end <= u.start || u.end <= c.start)).collect();
        found.extend(free);
    }
    found.sort_by_key(|(r, _)| r.start);
    found
}

/// A link whose text reads as an address on another site than the one it opens, the way a phishing
/// message hides where it goes; Element X asks before opening one. A subdomain of the site named is
/// the same site.
pub(super) fn misleading(shown: &str, href: &str) -> bool {
    let host = |s: &str| {
        let url = matrix_sdk::reqwest::Url::parse(s).ok()?;
        url.host_str().map(|h| h.trim_start_matches("www.").to_ascii_lowercase())
    };
    let shown = shown.trim();
    let Some(goes) = host(href) else { return false };
    let read = taps(shown).into_iter().find(|(r, to)| r.len() == shown.len() && to.starts_with("http")).and_then(|(_, to)| host(&to));
    read.is_some_and(|read| goes != read && !goes.ends_with(&format!(".{read}")))
}

/// The character before `at`, which tells whether a find starts a word.
fn before(text: &str, at: usize) -> Option<char> {
    text[..at].chars().next_back()
}

/// A host name as a site or mail server has one: dotted labels, ending in letters.
fn host_like(host: &str) -> bool {
    let labels: Vec<_> = host.split('.').collect();
    labels.len() >= 2 && labels.iter().all(|l| !l.is_empty()) && labels.last().is_some_and(|end| end.len() >= 2 && end.chars().all(|c| c.is_ascii_alphabetic()))
}

fn emails(text: &str) -> Vec<Tap> {
    let local = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-');
    let host = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let mut out = Vec::new();
    for (at, _) in text.match_indices('@') {
        let start = text[..at].char_indices().rev().find(|&(_, c)| !local(c)).map_or(0, |(i, c)| i + c.len_utf8());
        let end = text[at + 1..].find(|c: char| !host(c)).map_or(text.len(), |n| at + 1 + n);
        let address = trim_end(&text[start..end]).trim_end_matches('-');
        let word = before(text, start).is_none_or(|c| !c.is_alphanumeric());
        if word && start < at && address.len() > at + 1 - start && host_like(&address[at + 1 - start..]) {
            out.push((start..start + address.len(), format!("mailto:{address}")));
        }
    }
    out
}

/// `@name:server` and `#room:server`, with a dotted server, so a hashtag or a time is not one.
fn matrix_ids(text: &str) -> Vec<Tap> {
    use matrix_sdk::ruma::{RoomAliasId, UserId};
    let mut out = Vec::new();
    for (at, sigil) in text.match_indices(['@', '#']) {
        if before(text, at).is_some_and(|c| c.is_alphanumeric() || matches!(c, '@' | '#' | '/' | '.' | '_' | '-' | ':')) {
            continue;
        }
        let len = text[at..].find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | ',')).unwrap_or(text.len() - at);
        let id = trim_end(&text[at..at + len]);
        let dotted = id.split_once(':').is_some_and(|(_, server)| server.split(':').next().is_some_and(|host| host.contains('.')));
        let valid = dotted && if sigil == "@" { UserId::parse(id).is_ok() } else { RoomAliasId::parse(id).is_ok() };
        if valid {
            out.push((at..at + id.len(), id.to_owned()));
        }
    }
    out
}

/// Endings a site named without `https://` is taken with; others are too often a file ("main.rs").
/// Any name that starts with `www.` is a site.
const SITE_ENDINGS: &[&str] = &["com", "org", "net", "pl", "eu", "de", "uk", "fr", "it", "es", "nl", "io", "app", "dev", "info", "gov", "edu"];

fn sites(text: &str) -> Vec<Tap> {
    let host = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(start) = text[from..].find(|c: char| c.is_ascii_alphanumeric()).map(|n| from + n) {
        let len = text[start..].find(|c: char| !host(c)).unwrap_or(text.len() - start);
        let name = text[start..start + len].trim_end_matches(['.', '-']);
        let word = before(text, start).is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '@' | '.' | '/' | ':' | '-' | '_' | '#')));
        let lower = name.to_ascii_lowercase();
        let ending = lower.rsplit('.').next().unwrap_or_default();
        if word && host_like(name) && (lower.starts_with("www.") || SITE_ENDINGS.contains(&ending)) {
            let mut end = start + name.len();
            // A path runs on as in a full address.
            if text[end..].starts_with('/') {
                let path = text[end..].find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"')).unwrap_or(text.len() - end);
                end = start + trim_end(&text[start..end + path]).len();
            }
            out.push((start..end, format!("https://{}", &text[start..end])));
        }
        from = start + len.max(1);
    }
    out
}

/// Phone numbers and codes. A phone number has 9 to 15 digits, or 8 to 15 after a `+`, written
/// whole or in groups of 2 to 4. A code is a run of at least 4 digits or groups of 3 or 4 ("123
/// 456"), so a card or account number counts. Groups are joined by one space or hyphen. Digits
/// inside a word or a decimal are neither, nor is a lone year.
fn numbers(text: &str) -> Vec<Tap> {
    let b = text.as_bytes();
    let digits_from = |at: usize| b[at..].iter().take_while(|c| c.is_ascii_digit()).count();
    // A letter or a decimal point with a digit beyond it means the digits belong to something else.
    let glued = |c: Option<char>, beyond: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | ',') && beyond.is_some_and(|d| d.is_ascii_digit()));
    let apart = |r: &std::ops::Range<usize>| {
        let (mut back, mut on) = (text[..r.start].chars().rev(), text[r.end..].chars());
        !glued(back.next(), back.next()) && !glued(on.next(), on.next())
    };
    let digits = |r: &std::ops::Range<usize>| text[r.clone()].chars().filter(char::is_ascii_digit).collect::<String>();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut groups = vec![(i, i + digits_from(i))];
        while let Some(&(s, e)) = groups.last()
            && (1..=4).contains(&(e - s))
            && matches!(b.get(e), Some(b' ' | b'-'))
            && (2..=4).contains(&digits_from(e + 1))
        {
            groups.push((e + 1, e + 1 + digits_from(e + 1)));
        }
        let lens = |want: std::ops::RangeInclusive<usize>| groups.iter().all(|(s, e)| want.contains(&(e - s)));
        let count: usize = groups.iter().map(|(s, e)| e - s).sum();
        let (first, end) = (groups[0].1, groups[groups.len() - 1].1);
        let plus = i > 0 && b[i - 1] == b'+' && before(text, i - 1).is_none_or(|c| !c.is_alphanumeric());
        let year = text[i..first].parse::<u16>().is_ok_and(|y| (1900..=2099).contains(&y));
        let tap = if plus && (8..=15).contains(&count) {
            Some((i - 1..end, true))
        } else if (9..=15).contains(&count) && (groups.len() == 1 || lens(2..=4)) {
            Some((i..end, true))
        } else if groups.len() > 1 && lens(3..=4) {
            Some((i..end, false))
        } else {
            (first - i >= 4 && !year).then_some((i..first, false))
        };
        match tap {
            Some((span, phone)) => {
                if apart(&span) {
                    let target = if phone { format!("tel:{}{}", if plus { "+" } else { "" }, digits(&span)) } else { digits(&span) };
                    out.push((span.clone(), target));
                }
                i = span.end;
            }
            None => i = first,
        }
    }
    out
}

/// A pan that began on a message, from its first event until the finger lifts.
struct Swipe {
    id: String,
    /// The whole pan so far, both ways: it decides the axis once past `SWIPE_SLOP`.
    moved: (f32, f32),
    /// Undecided, then whether the message follows the finger or the pan is not a swipe at all.
    lock: Option<bool>,
    /// How far right the message has been pulled.
    far: f32,
    /// The last few (time, far) pairs, for the speed at release.
    samples: VecDeque<(Instant, f32)>,
}

/// Advances a pan over a message by one event; gives the message to reply to when the pan has just
/// ended far enough, or short of that but flicked. Nothing moves until the pan is `SWIPE_SLOP` long;
/// then it follows only a pan mostly to the right, and any other is ignored until the finger lifts.
/// Only a pan that begins on a message counts, so a mouse wheel and the glide after a fling (neither
/// has a start) never reply. A message still springing back is `caught` where it is drawn.
fn swipe_step(swipe: &mut Option<Swipe>, id: &str, dx: f32, dy: f32, phase: TouchPhase, caught: Option<f32>, now: Instant) -> Option<String> {
    match phase {
        TouchPhase::Started => {
            *swipe = Some(Swipe { id: id.to_owned(), moved: (0., 0.), lock: caught.map(|_| true), far: caught.map_or(0., unrubber), samples: VecDeque::new() });
            return None;
        }
        TouchPhase::Moved => {}
        TouchPhase::Ended => {
            let s = swipe.take().filter(|s| s.lock == Some(true))?;
            let mut samples = s.samples;
            samples.push_back((now, s.far));
            let flicked = s.far >= SWIPE_FLICK && gallery::speed(&samples) >= SWIPE_SPEED;
            return (s.far >= SWIPE_REPLY || flicked).then_some(s.id);
        }
        TouchPhase::Cancelled => {
            *swipe = None;
            return None;
        }
    }
    let s = swipe.as_mut()?;
    match s.lock {
        None => {
            s.moved = (s.moved.0 + dx, s.moved.1 + dy);
            let (x, y) = s.moved;
            if x.hypot(y) < SWIPE_SLOP {
                return None;
            }
            let sideways = x > 0. && x.abs() > 1.5 * y.abs();
            s.lock = Some(sideways);
            // The message catches up with the finger instead of losing the slop.
            s.far = if sideways { x } else { 0. };
        }
        Some(true) => s.far = (s.far + dx).max(0.),
        Some(false) => return None,
    }
    s.samples.push_back((now, s.far));
    if s.samples.len() > 4 {
        s.samples.pop_front();
    }
    None
}

/// What the chat list shows until its first rows arrive: still, so it costs no frames.
#[derive(Debug, PartialEq)]
enum RoomsView {
    Skeleton,
    Empty,
    Filtered,
    List,
}

/// What the chat list shows: skeleton until the first sync answers, then the account's empty state.
fn list_state(synced: bool, empty: bool, filtered: bool) -> RoomsView {
    match (empty, filtered) {
        (false, _) => RoomsView::List,
        (true, true) => RoomsView::Filtered,
        (true, false) if synced => RoomsView::Empty,
        (true, false) => RoomsView::Skeleton,
    }
}

fn skeleton(p: Palette) -> Div {
    let bar = |w: f32, h: f32| div().w(relative(w)).h(px(h)).rounded_full().bg(p.surface);
    v_flex().size_full().children((0..8).map(|_| {
        h_flex()
            .h(px(ROOM_ROW_H))
            .px(px(GUTTER))
            .gap(px(GAP))
            .child(div().size(px(AVATAR)).flex_none().rounded_full().bg(p.surface))
            .child(v_flex().flex_1().gap(px(10.)).child(bar(0.45, 14.)).child(bar(0.75, 12.)))
    }))
}

/// A chat's first messages loading: bubbles where they will stand, others' on the left and the
/// user's on the right, newest at the bottom. Still, as the chat list's skeleton is: a wait costs no
/// frames.
fn timeline_skeleton(p: Palette, column: f32) -> Div {
    // Whose, share of the row's width, lines of text; oldest first.
    const SHAPES: [(bool, f32, u8); 7] = [(false, 0.55, 1), (false, 0.4, 2), (true, 0.5, 1), (false, 0.65, 1), (true, 0.35, 1), (true, 0.6, 2), (false, 0.45, 1)];
    v_flex().size_full().justify_end().gap(px(8.)).px(px(column + GUTTER)).pb(px(GUTTER)).children(SHAPES.map(|(mine, share, lines)| {
        h_flex()
            .w_full()
            .when(mine, |el| el.justify_end())
            .child(div().w(relative(share)).max_w(px(BUBBLE_W * share)).h(px(18. + 22. * f32::from(lines))).rounded(px(RADIUS)).bg(p.surface))
    }))
}

/// One action in a sheet.
fn sheet_row(id: &'static str, icon: IconName, label: impl Into<SharedString>, ink: Hsla, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let press = press::area(id, Duration::ZERO, Palette::of(cx).raised, window, cx);
    sheet_row_idle(id, icon, label, ink, cx).relative().child(press)
}

/// A sheet action drawn where there is no window to read touches in: it shows only a mouse's press.
fn sheet_row_idle(id: &'static str, icon: IconName, label: impl Into<SharedString>, ink: Hsla, cx: &App) -> Stateful<Div> {
    let p = Palette::of(cx);
    h_flex()
        .id(id)
        .h(px(SHEET_ROW_H))
        .when(!base::is_mobile(), |el| el.hover(|el| el.bg(p.raised)))
        .active(|el| el.bg(p.raised))
        .px(px(GUTTER + 4.))
        .gap(px(GAP))
        .text_size(fs(16.))
        .text_color(ink)
        .cursor_pointer()
        .child(Icon::new(icon).size_5())
        .child(label.into())
}

/// How many view-once messages the app remembers opening.
const MAX_OPENED_ONCE: usize = 64;

/// The parent's name in a chat row, shortened to what a phone's row can spare.
const PARENT_CHARS: usize = 14;

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let head: String = text.chars().take(max - 1).collect();
    format!("{}…", head.trim_end())
}

/// A network's name as the chat list has room for it: "Facebook Messenger" is Messenger there,
/// "Google Messages (SMS)" is SMS.
fn short_network(name: &str) -> &str {
    let inner = name.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map(|(inner, _)| inner);
    inner.unwrap_or_else(|| name.strip_prefix("Facebook ").unwrap_or(name))
}

/// Digits of one width, so times and counts do not shift as they change.
fn tabular() -> FontFeatures {
    FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)])
}

/// Unread count; a bare dot for a chat marked unread by hand, gray when muted.
fn count_pill(n: u64, muted: bool, cx: &App) -> Div {
    let p = Palette::of(cx);
    div()
        .flex_none()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(if muted { p.raised } else { p.accent })
        .text_color(if muted { p.text } else { p.on_accent })
        .text_size(fs(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular())
        .children((n > 0).then(|| if n > 99 { "99+".to_string() } else { n.to_string() }))
}

fn local(ts_ms: u64) -> Option<chrono::DateTime<Local>> {
    Local.timestamp_millis_opt(i64::try_from(ts_ms).ok()?).single()
}

/// "1:05" or "1:02:03".
fn length(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn file_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", bytes as f64 / 1024.),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

/// Separator between days: Today, Yesterday, the weekday within a week, else the date.
fn day_label(ts_ms: u64) -> String {
    let Some(t) = local(ts_ms) else { return String::new() };
    let today = Local::now().date_naive();
    match (today - t.date_naive()).num_days() {
        0 => t!("Today").to_owned(),
        1 => t!("Yesterday").to_owned(),
        2..=6 => crate::i18n::weekday(&t),
        _ => crate::i18n::date(&t, t.year() != today.year()),
    }
}

fn clock(ts_ms: u64) -> String {
    local(ts_ms).map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

/// Room list time: clock today, "Yesterday", weekday this week, date otherwise.
fn short_time(ts_ms: u64) -> String {
    // No message yet: nothing to date.
    let Some(t) = local(ts_ms).filter(|_| ts_ms != 0) else { return String::new() };
    let today = Local::now().date_naive();
    let days = (today - t.date_naive()).num_days();
    let format = match days {
        0 => "%H:%M",
        1 => return t!("Yesterday").to_owned(),
        2..=6 => return crate::i18n::weekday_short(&t),
        _ if t.year() == today.year() => return crate::i18n::date_short(&t),
        _ => "%-d.%m.%Y",
    };
    t.format(format).to_string()
}

/// Thumbnails come without a content type, so go by magic bytes.
fn image_format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::PNG),
        [0xFF, 0xD8, ..] => Some(ImageFormat::JPEG),
        [b'G', b'I', b'F', b'8', ..] => Some(ImageFormat::GIF),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(ImageFormat::WEBP),
        _ => None,
    }
}

/// Raises the on-screen keyboard while an input has focus. Android shows none by itself for a
/// GPUI input, so every input needs this.
fn keyboard_follows(event: &InputEvent, kind: Keyboard, cx: &mut Context<BeeperApp>) {
    thread_local! {
        /// The keyboard this turn's Focus and Blur events ask for (`Some(None)`: hidden), applied once after them.
        static WANTED: Cell<Option<Option<Keyboard>>> = const { Cell::new(None) };
    }
    let want = match event {
        InputEvent::Focus => Some(kind),
        InputEvent::Blur => None,
        _ => return,
    };
    // Moving between fields emits a Blur and a Focus in one turn, in field creation order: whichever
    // comes first, the Focus wins, so the keyboard stays up and only restarts its input.
    let queued = WANTED.get();
    WANTED.set(Some(want.or(queued.flatten())));
    if queued.is_none() {
        cx.defer(|_| match WANTED.take() {
            Some(Some(kind)) => crate::show_keyboard(kind),
            Some(None) => crate::hide_keyboard(),
            None => {}
        });
    }
    // shortcut: timed redraws, because gpui-mobile changes the insets when the keyboard has moved
    // without asking for a frame, and the layout then keeps the keyboard's gap until the next
    // touch. Replace with its callback once it has one.
    if cfg!(target_os = "android") {
        cx.spawn(async move |this, cx| {
            for wait_ms in [150, 350, 700] {
                cx.background_executor().timer(std::time::Duration::from_millis(wait_ms)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Images let go of since the last frame. `remove_asset` alone frees the decoded copy but leaves
/// the image's tile in the GPU atlas until the window closes, and the tile can only be freed with
/// the window at hand, hence the wait for the next frame.
#[derive(Default)]
struct Released(Vec<Arc<Image>>);

impl Released {
    fn push(&mut self, image: Arc<Image>, cx: &mut App) {
        if self.0.len() < MAX_RELEASED {
            self.0.push(image);
        } else {
            // No frame for a while: the decoded copy goes now, the tile stays with the window.
            image.remove_asset(cx);
        }
    }

    fn free(&mut self, window: &mut Window, cx: &mut App) {
        for image in self.0.drain(..) {
            // Asked first: `get_render_image` decodes an image that was never drawn.
            if image.is_asset_cached(cx)
                && let Some(render) = image.clone().get_render_image(window, cx)
            {
                cx.drop_image(render, Some(window));
            }
            image.remove_asset(cx);
        }
    }
}

impl Render for BeeperApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.switch_pending(window, cx);
        self.follow_chat_look(cx);
        self.released.free(window, cx);
        let locked = self.settings.lock.mode != crate::applock::LockMode::Off && crate::applock::is_locked();
        // The chat left open behind the lock is read once the lock is passed, as an opening is.
        if crate::LOCKED.swap(locked, std::sync::atomic::Ordering::Relaxed)
            && !locked
            && self.open.is_some()
        {
            self.place.check_seen = true;
        }
        if !locked && self.open.is_some() && std::mem::take(&mut self.place.check_seen) {
            cx.on_next_frame(window, |this, _, cx| this.mark_seen(cx));
        }
        if locked {
            let lock = self.render_lock(window, cx);
            return frame::wrap(lock, window, cx);
        }
        let screen = self.render_screen(window, cx);
        // The main screen places the window buttons itself, under its sheets and its viewer.
        if self.screen == Screen::Main { screen } else { frame::wrap(screen, window, cx) }
    }
}

impl BeeperApp {
    /// On a desktop, as Signal Desktop has it: a character typed while no field has the keyboard
    /// starts the open chat's message, without a click into the composer first.
    fn type_into_composer(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &key.modifiers;
        let free = self.composer_drawn && self.focus.is_focused(window) && self.viewer.is_none() && self.panel.is_none() && !self.confirm_open();
        // AltGr types Polish letters, so only Ctrl and the platform key mark a shortcut.
        let Some(text) = key.key_char.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) else { return false };
        if base::is_mobile() || !free || m.control || m.platform {
            return false;
        }
        self.composer.update(cx, |c, cx| {
            c.focus(window, cx);
            c.insert(text, window, cx);
        });
        true
    }

    fn render_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::of(cx);
        let (top, bottom) = crate::insets();
        self.apply_draft(window, cx);
        self.composer_drawn = false;
        if window.focused(cx).is_none() {
            // A message's menu opened from the keyboard hands the focus back to the messages.
            let back = if self.keynav.msg.is_some() && self.open.is_some() { &self.keynav.msgs } else { &self.focus };
            window.focus(back, cx);
        }
        let root = v_flex()
            .track_focus(&self.focus)
            // A drag selects only from a message's text; elsewhere a press is a click, a scroll or a swipe.
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                if !rich::press_on_text() {
                    base::GlobalState::suppress_text_selection(cx);
                }
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let m = &event.keystroke.modifiers;
                // Nothing binds Tab, so without this a keyboard never reaches a button or its focus ring.
                if event.keystroke.key == "tab" && !base::is_mobile() && !(m.control || m.alt || m.platform) {
                    if m.shift { window.focus_prev(cx) } else { window.focus_next(cx) }
                    cx.stop_propagation();
                } else if this.pad_keystroke(&event.keystroke.key, cx) || (event.keystroke.key == "escape" && this.go_back(window, cx)) || this.viewer_key(&event.keystroke.key, cx) || this.type_into_composer(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .pt(px(top))
            .pb(px(bottom))
            .font_family(crate::FACE)
            .when_some(crate::emoji::fallbacks(), |mut el, emoji| {
                el.text_style().font_fallbacks = Some(emoji);
                el
            })
            .bg(p.ground)
            .text_color(p.text)
            .child(crate::ime::taps())
            .when(!base::is_mobile(), |el| el.child(rich::end_released_selection()));
        match self.screen {
            Screen::Starting => root
                .items_center()
                .justify_center()
                .child(div().text_size(fs(14.)).text_color(p.faint).child(t!("Connecting…")))
                .into_any_element(),
            Screen::Email | Screen::Code => root.child(self.render_login(window, cx)).into_any_element(),
            Screen::Matrix => root.child(self.render_matrix_login(window, cx)).into_any_element(),
            Screen::Main => {
                let narrow = frame::viewport(window).width < px(NARROW);
                // A wide desktop window keeps them to the column they are about, not its full width.
                let in_column = !narrow && !base::is_mobile();
                let mut banners = in_column.then(|| self.render_banners(window, cx).into_any_element());
                // A new chat and the networks stand in the list's column on a wide window: laid out as narrow.
                let column = matches!(self.panel, Some(Panel::NewChat | Panel::Networks));
                let panel = self.panel.map(|panel| self.render_panel(panel, narrow || column, banners.take(), window, cx));
                let body = if narrow {
                    let deep_panel = matches!(self.panel, Some(Panel::Add | Panel::Account | Panel::Login | Panel::NewChat));
                    match self.panel {
                        Some(base @ (Panel::Settings | Panel::Networks)) => self.slide.base = Some(base),
                        None => self.slide.base = None,
                        Some(_) => {}
                    }
                    let in_chat = self.panel.is_none() && self.open.is_some();
                    if deep_panel {
                        self.slide.last_panel = self.panel;
                    } else if in_chat {
                        self.slide.last_panel = None;
                    }
                    let wanted = deep_panel || (in_chat && self.slide.leaving.is_none());
                    let has_over = deep_panel || in_chat || self.slide.last_panel.is_some();
                    self.slide.jump |= !has_over;
                    let v = self.slide.value(wanted, window, cx);
                    if !wanted && v == 0. {
                        self.slide.last_panel = None;
                    }
                    // Android's shared-axis move inside a chat: its info page comes in from the right.
                    let shift = self.info_slide(cx).filter(|_| in_chat);
                    if shift.is_some() {
                        window.request_animation_frame();
                    }
                    let (mut panel_over, mut panel_base) = (None, None);
                    if let Some(el) = panel {
                        if deep_panel {
                            panel_over = Some(el);
                        } else {
                            panel_base = Some(el);
                        }
                    }
                    let over = if !(wanted || v > 0.) {
                        None
                    } else if panel_over.is_some() {
                        panel_over
                    } else if in_chat {
                        Some(if self.info_open() { self.render_info(false, window, cx) } else { self.render_chat(true, window, cx).into_any_element() })
                    } else {
                        self.slide.last_panel.map(|last| self.render_panel(last, true, None, window, cx))
                    };
                    let g = slide::layers(v, f32::from(frame::viewport(window).width), cx.reduce_motion());
                    let under = if over.is_none() || v < 1. {
                        if deep_panel && let Some(base) = self.slide.base {
                            panel_base = Some(self.render_panel(base, true, None, window, cx));
                        }
                        let screen = panel_base.unwrap_or_else(|| self.render_rooms(None, window, cx).into_any_element());
                        let rail = Self::upright_rail(window) > 0.;
                        Some(
                            div().absolute().inset_0().child(
                                v_flex()
                                    .size_full()
                                    .relative()
                                    .left(px(g.under_x))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_h_0()
                                            .when(rail, |el| el.child(self.render_nav(false, window, cx)))
                                            .child(div().flex_1().min_w_0().h_full().child(screen)),
                                    )
                                    .when(!rail && !self.searching && !crate::keyboard_up(), |el| el.child(self.render_nav(true, window, cx)))
                                    .when(over.is_some() && v > 0., |el| el.child(div().absolute().inset_0().occlude().bg(p.ground).opacity(g.veil))),
                            ),
                        )
                    } else {
                        None
                    };
                    let leaving = self.slide.leaving.is_some();
                    div()
                        .relative()
                        .size_full()
                        .children(under)
                        .when_some(over, |el, screen| {
                            el.child(
                                div().absolute().inset_0().child(
                                    div()
                                        .size_full()
                                        .relative()
                                        .left(px(g.over_x))
                                        .opacity(g.over_alpha)
                                        .bg(p.ground)
                                        .child(div().size_full().when_some(shift, |el, (v, far)| el.relative().left(px(far * (1. - v))).opacity(v)).child(screen))
                                        .when(leaving, |el| el.child(div().absolute().inset_0().occlude())),
                                ),
                            )
                        })
                        .into_any_element()
                } else {
                    self.slide.jump = false;
                    let beside = Self::info_beside(window);
                    // A new chat is picked, and the networks are listed, in the list's column, as Settings
                    // are; the chat stays open beside them.
                    let main = match panel {
                        Some(panel) if !column => div().flex_1().min_w_0().h_full().child(panel).into_any_element(),
                        in_list => {
                            let list = in_list.unwrap_or_else(|| self.render_rooms(banners.take(), window, cx).into_any_element());
                            h_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            // The one line between the panes, so the list and the conversation read as two.
                            .child(div().w(px(LIST_W)).flex_none().h_full().border_r_1().border_color(p.rule).child(list))
                            .child(div().flex_1().min_w_0().h_full().child(if self.info_open() && !beside {
                                self.render_info(false, window, cx)
                            } else if self.open.is_some() {
                                self.render_chat(false, window, cx).into_any_element()
                            } else {
                                let strip = frame::drag(div().absolute().top_0().left_0().w_full().h(px(BAR_H)), window, cx);
                                v_flex()
                                    .size_full()
                                    .relative()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(10.))
                                    .text_size(fs(14.))
                                    .text_color(p.faint)
                                    .child(strip)
                                    .when(!base::is_mobile(), |el| el.child(Icon::new(IconName::MessageCircle).size_8()))
                                    .child(t!("Choose a chat"))

                                    .into_any_element()
                            }))
                            .when(self.info_open() && beside, |el| el.child(div().w(px(info::INFO_W)).flex_none().h_full().child(self.render_info(true, window, cx))))
                            .into_any_element()
                        }
                    };
                    h_flex().size_full().child(self.render_nav(false, window, cx)).child(main).into_any_element()
                };
                let body = self.render_share(window, cx).unwrap_or(body);
                let viewer = self.render_viewer(window, cx);
                // Sampled every frame, so a falling sheet finishes even when a message menu opens.
                let chat_sheet = self.render_chat_sheet(window, cx);
                let attach_menu = self.render_attach_menu(window, cx);
                let keys_sheet = self.render_keys_sheet(window, cx);
                let sheet = self.render_message_menu(window, cx).or(chat_sheet).or(attach_menu).or(keys_sheet);
                // The viewer's right-click menu opens over it.
                let (sheet, over_viewer) = if self.viewer.is_some() { (None, sheet) } else { (sheet, None) };
                // Its own layer over the menu's, so it can rise while the menu fades.
                let emoji_sheet = self.render_emoji_sheet(window, cx);
                let gallery = self.render_gallery(window, cx);
                let location = self.render_location(window, cx);
                let poll_form = self.render_poll_form(window, cx);
                let gifs = self.render_gifs(window, cx);
                let preview = self.render_preview(window, cx);
                let verify = self.render_verify_sheet(window, cx);
                root.relative()
                    .child(sheet::pan_guard(true))
                    .when(!in_column, |el| el.child(self.render_banners(window, cx)))
                    .child(div().flex_1().min_h_0().child(body))
                    .children(frame::controls(window, cx))
                    .children(sheet)
                    .children(emoji_sheet)
                    .children(self.render_emoji_popover(window, cx))
                    .children(gallery)
                    .children(location)
                    .children(poll_form)
                    .children(gifs)
                    .children(preview)
                    .children(self.render_forward_layers(window, cx))
                    .children(self.render_people(window, cx))
                    .children(viewer)
                    .children(over_viewer)
                    .children(self.video.clone())
                    .children(self.render_confirm(window, cx))
                    .children(verify)
                    .child(sheet::pan_guard(false))
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_caption_widens_its_picture_up_to_the_limit() {
        let tall = Some((1080, 2400));
        let (w, h) = super::fit(tall, (260., 320.), 0.);
        assert!((w - 144.).abs() < 0.1 && h == 320.);
        assert_eq!(super::fit(tall, (260., 320.), 100.), (w, h), "a short caption leaves it");
        assert_eq!(super::fit(tall, (260., 320.), 900.), (260., 320.), "a long one widens it to the limit, cropped");
        assert_eq!(super::fit(Some((400, 300)), (260., 320.), 200.), (260., 195.), "already at the limit");
    }

    #[test]
    fn a_thumbnail_corrects_a_missing_or_wrong_size() {
        let screen = (360, 800);
        assert_eq!(super::true_dims(Some((1080, 2400)), screen), (1080, 2400), "the event's, when it agrees");
        assert_eq!(super::true_dims(Some((1080, 2401)), (45, 100)), (1080, 2401), "a small thumbnail's rounding is not a disagreement");
        assert_eq!(super::true_dims(None, screen), screen, "none sent");
        assert_eq!(super::true_dims(Some((1920, 1080)), screen), (864, 1920), "a landscape size for a portrait picture");
    }

    // Not `super::*`: GPUI's own `test` attribute would shadow the standard one.
    use super::{long, Duration, MAX_ARRIVALS, SWIPE_REPLY, SWIPE_STRETCH, arrived, emoji_only, list_state, rubber, unrubber, save_pasted, swipe_step, taps, urls, RoomsView, Pending, RoomSummary, replaced, clip_chars, joined_line};
    use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};

    #[test]
    fn parent_names_clip_to_what_the_row_spares() {
        assert_eq!(clip_chars("Rust PL", 14), "Rust PL");
        assert_eq!(clip_chars("Serwer Rust Polska", 14), "Serwer Rust P…");
    }

    #[test]
    fn only_long_messages_are_collapsed() {
        assert!(!long("short"));
        assert!(!long(&"line\n".repeat(30)));
        assert!(long(&"line\n".repeat(31)));
        assert!(!long(&"a".repeat(1200)), "one paragraph of 30 lines");
        assert!(long(&"a".repeat(1201)));
    }

    #[test]
    fn joins_with_the_user_read_as_one_sentence() {
        assert_eq!(joined_line(&["You"]), "You joined");
        assert_eq!(joined_line(&["You", "Ann"]), "You and Ann joined");
        assert_eq!(joined_line(&["Ann", "Bob", "Cy", "Di"]), "Ann, Bob and 2 others joined");
    }

    #[test]
    fn pasted_pictures_land_apart_and_plainly_named() {
        let dir = std::env::temp_dir().join(format!("unisend-pasted-{}", std::process::id()));
        let image = |format| gpui::Image { format, bytes: vec![1, 2, 3], id: 0 };
        let saved = save_pasted(&dir, vec![image(gpui::ImageFormat::PNG), image(gpui::ImageFormat::JPEG)]);
        let names: Vec<_> = saved.iter().map(|p| p.file_name().unwrap().to_str().unwrap().to_owned()).collect();
        assert_eq!(names, ["image-1.png", "image-2.jpg"]);
        assert!(saved.iter().all(|p| std::fs::read(p).unwrap() == [1, 2, 3]));
        assert_ne!(saved[0].parent(), saved[1].parent());
        assert_eq!(save_pasted(&dir, vec![image(gpui::ImageFormat::GIF)])[0].file_name().unwrap(), "image.gif");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_upgraded_room_leaves_the_list_once_its_successor_is_joined() {
        let room = |id: &str, moved_to: Option<&str>, pending| RoomSummary {
            id: id.try_into().unwrap(),
            name: String::new(),
            preview: None,
            preview_id: None,
            ts: 0,
            network: None,
            parent: None,
            forum: None,
            unread: 0,
            mentions: 0,
            dm: false,
            note: false,
            union: None,
            net_blocked: false,
            peer: None,
            pinned: false,
            low_priority: false,
            muted: false,
            marked_unread: false,
            archived: false,
            archive_mark: false,
            order: 0,
            dated: true,
            pending,
            moved_to: moved_to.map(|m| m.try_into().unwrap()),
            own_last: false,
            read_by: Vec::new(),
        };
        let old = room("!old:x", Some("!new:x"), None);
        assert!(!replaced(std::slice::from_ref(&old), &old));
        let invited = room("!new:x", None, Some(Pending::Invite { by: None, name: String::new() }));
        assert!(!replaced(&[old.clone(), invited], &old));
        let joined = room("!new:x", None, None);
        assert!(replaced(&[old.clone(), joined.clone()], &old));
        assert!(!replaced(&[old, joined.clone()], &joined));
    }

    #[test]
    fn chat_list_state_follows_sync_and_filter() {
        assert_eq!(list_state(false, true, false), RoomsView::Skeleton);
        assert_eq!(list_state(true, true, false), RoomsView::Empty);
        assert_eq!(list_state(true, true, true), RoomsView::Filtered);
        assert_eq!(list_state(false, true, true), RoomsView::Filtered);
        assert_eq!(list_state(false, false, false), RoomsView::List);
        assert_eq!(list_state(true, false, true), RoomsView::List);
    }

    fn tapped(text: &'static str) -> Vec<(&'static str, String)> {
        taps(text).into_iter().map(|(r, to)| (&text[r], to)).collect()
    }

    fn pairs<'a>(want: &[(&'a str, &str)]) -> Vec<(&'a str, String)> {
        want.iter().map(|&(seen, to)| (seen, to.to_owned())).collect()
    }

    #[test]
    fn codes_are_long_numbers_on_their_own() {
        assert_eq!(tapped("Twój kod: 482913. Nie podawaj go nikomu."), pairs(&[("482913", "482913")]));
        assert_eq!(tapped("Code 123 456 or 123-456, PIN 4821"), pairs(&[("123 456", "123456"), ("123-456", "123456"), ("4821", "4821")]));
        assert_eq!(tapped("card 4111 1111 1111 1111"), pairs(&[("4111 1111 1111 1111", "4111111111111111")]));
        assert!(tapped("w 2024 roku, 2024-05-12, 12.05.2024, 3.14159, 12345.67, abc12345, 12345abc, 12 apples, 1 500 zł").is_empty());
    }

    #[test]
    fn phone_numbers_dial() {
        assert_eq!(tapped("call +48 600 700 800 now"), pairs(&[("+48 600 700 800", "tel:+48600700800")]));
        assert_eq!(tapped("600 700 800, 600-700-800, 22 123 45 67, 600700800"), pairs(&[
            ("600 700 800", "tel:600700800"),
            ("600-700-800", "tel:600700800"),
            ("22 123 45 67", "tel:221234567"),
            ("600700800", "tel:600700800"),
        ]));
        assert_eq!(tapped("+1 415 555 2671"), pairs(&[("+1 415 555 2671", "tel:+14155552671")]));
    }

    #[test]
    fn a_link_naming_another_site_is_misleading() {
        assert!(super::misleading("https://mbank.pl", "https://mbank.pl.evil.example/login"));
        assert!(super::misleading("mbank.pl", "https://evil.example"));
        assert!(super::misleading("www.mbank.pl", "https://mbank.pl@evil.example"));
        assert!(!super::misleading("mbank.pl", "https://www.mbank.pl/login"));
        assert!(!super::misleading("mbank.pl", "https://online.mbank.pl"));
        assert!(!super::misleading("click here", "https://evil.example"));
        assert!(!super::misleading("https://a.pl and more", "https://evil.example"));
        assert!(!super::misleading("mail me", "mailto:a@b.pl"));
    }

    #[test]
    fn mail_addresses_matrix_ids_and_sites() {
        assert_eq!(tapped("pisz na jan.kowalski+x@poczta.example.pl."), pairs(&[("jan.kowalski+x@poczta.example.pl", "mailto:jan.kowalski+x@poczta.example.pl")]));
        assert_eq!(tapped("ask @ann:matrix.org or join #team:hs.org!"), pairs(&[("@ann:matrix.org", "@ann:matrix.org"), ("#team:hs.org", "#team:hs.org")]));
        assert_eq!(tapped("see unisend.app, www.example.xyz/a/b. and allegro.pl/oferta"), pairs(&[
            ("unisend.app", "https://unisend.app"),
            ("www.example.xyz/a/b", "https://www.example.xyz/a/b"),
            ("allegro.pl/oferta", "https://allegro.pl/oferta"),
        ]));
        assert!(tapped("main.rs, e.g. this, #hashtag, #1:30, @ann, a@b, ann@localhost, x@y.z9").is_empty());
        assert_eq!(tapped("https://x.pl/order/123456 and 98765"), pairs(&[("https://x.pl/order/123456", "https://x.pl/order/123456"), ("98765", "98765")]));
        assert_eq!(tapped("ann@matrix.org"), pairs(&[("ann@matrix.org", "mailto:ann@matrix.org")]));
        assert!(crate::backend::rooms::room_link("https://matrix.to/#/#team:hs.org").is_some(), "New chat reads a tapped alias");
    }

    #[test]
    fn web_addresses_are_found_without_the_punctuation_around_them() {
        let found = |text: &'static str| urls(text).into_iter().map(|r| &text[r]).collect::<Vec<_>>();
        assert_eq!(found("see https://example.org/a?b=1, then (http://x.pl/ż)."), ["https://example.org/a?b=1", "http://x.pl/ż"]);
        assert_eq!(found("https://en.wikipedia.org/wiki/Queen_(band)"), ["https://en.wikipedia.org/wiki/Queen_(band)"]);
        assert_eq!(found("Zażółć https://a.pl! i xhttps://b.pl oraz https:// i http"), ["https://a.pl"]);
        assert!(found("no address, just httpd").is_empty());
    }

    #[test]
    fn a_pan_past_the_reply_point_meets_resistance() {
        assert_eq!(rubber(0.), 0.);
        assert_eq!(rubber(SWIPE_REPLY), SWIPE_REPLY);
        let past = rubber(2. * SWIPE_REPLY);
        assert!(past > SWIPE_REPLY && past < 2. * SWIPE_REPLY);
        assert!(rubber(10_000.) < SWIPE_REPLY + SWIPE_STRETCH);
        assert!((unrubber(past) - 2. * SWIPE_REPLY).abs() < 0.5);
        let mut swipe = None;
        swipe_step(&mut swipe, "$m", 0., 0., gpui::TouchPhase::Started, Some(past), std::time::Instant::now());
        assert!((swipe.unwrap().far - 2. * SWIPE_REPLY).abs() < 0.5, "caught where it is drawn");
    }

    #[test]
    fn only_a_few_new_messages_in_a_chat_open_a_moment_arrive() {
        let open = Duration::from_secs(2);
        assert!(arrived(10, 1, open));
        assert!(arrived(10, MAX_ARRIVALS, open));
        assert!(!arrived(0, 1, open), "the first load");
        assert!(!arrived(10, MAX_ARRIVALS + 1, open), "a page of history");
        assert!(!arrived(10, 1, Duration::from_millis(100)), "catching up after opening");
    }

    #[test]
    fn a_few_emoji_alone_are_drawn_large() {
        for big in ["👍", "🎉🎉🎉", "❤️", "👨‍👩‍👧", "🇵🇱", "👍🏽 🙏"] {
            assert!(emoji_only(big), "{big}");
        }
        for small in ["", "k", "ok 👍", "🎉🎉🎉🎉", "🇵🇱🇩🇪🇫🇷🇮🇹", "1"] {
            assert!(!emoji_only(small), "{small}");
        }
    }

    /// Feeds `(dx, dy, phase)` events 8 ms apart, or `gap` apart, and returns the reply.
    fn pan(events: &[(f32, f32, gpui::TouchPhase)], gap: Duration) -> Option<String> {
        let (t0, mut swipe) = (std::time::Instant::now(), None);
        events.iter().zip(1..).find_map(|(&(dx, dy, phase), n)| swipe_step(&mut swipe, "$m", dx, dy, phase, None, t0 + gap * n))
    }

    #[test]
    fn only_a_pan_to_the_right_that_began_on_a_message_replies() {
        let slow = Duration::from_millis(200);
        let far = SWIPE_REPLY / 2. + 1.;
        assert_eq!(pan(&[(0., 0., Started), (far, 1., Moved), (far, 0., Moved), (0., 0., Ended)], slow).as_deref(), Some("$m"));
        assert_eq!(pan(&[(0., 0., Started), (-far, 0., Moved), (-far, 2., Moved), (0., 0., Ended)], slow), None, "only to the right");
        assert_eq!(pan(&[(0., 0., Started), (far, 0., Moved), (0., 0., Ended)], slow), None, "too short");
        assert_eq!(pan(&[(0., 0., Started), (2., 300., Moved), (1., 300., Moved), (0., 0., Ended)], slow), None, "scrolling the chat");
        assert_eq!(pan(&[(far, 0., Moved), (far, 0., Moved), (0., 0., Ended)], slow), None, "a wheel has no start");
        assert_eq!(pan(&[(0., 0., Started), (far, 0., Moved), (far, 0., Moved), (0., 0., Cancelled), (0., 0., Ended)], slow), None);
    }

    #[test]
    fn a_pan_decides_its_axis_once() {
        let slow = Duration::from_millis(200);
        // Mostly down at first: a scroll, however far right it goes after.
        assert_eq!(pan(&[(0., 0., Started), (4., 12., Moved), (80., 0., Moved), (0., 0., Ended)], slow), None);
        // Right, but not 1.5 times more than down.
        assert_eq!(pan(&[(0., 0., Started), (12., 9., Moved), (80., 0., Moved), (0., 0., Ended)], slow), None);
        // Under the slop nothing is decided; the pan that follows decides.
        assert_eq!(pan(&[(0., 0., Started), (3., 3., Moved), (70., 2., Moved), (0., 0., Ended)], slow).as_deref(), Some("$m"));
    }

    #[test]
    fn a_short_flick_replies_and_a_pause_before_letting_go_does_not() {
        let quick = Duration::from_millis(8);
        assert_eq!(pan(&[(0., 0., Started), (15., 0., Moved), (15., 0., Moved), (0., 0., Ended)], quick).as_deref(), Some("$m"));
        assert_eq!(pan(&[(0., 0., Started), (10., 0., Moved), (5., 0., Moved), (0., 0., Ended)], quick), None, "too short to flick");
        let paused = [(0., 0., Started), (15., 0., Moved), (15., 0., Moved), (0., 0., Moved), (0., 0., Moved), (0., 0., Moved), (0., 0., Moved), (0., 0., Ended)];
        assert_eq!(pan(&paused, Duration::from_millis(40)), None);
    }
}
