//! End-to-end check of the backend against a real homeserver with JWT login.
//! Run: MATRIX_TEST_HS=http://127.0.0.1:8008 MATRIX_TEST_JWT_SECRET=... cargo test -- --ignored

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac as _};
use matrix_sdk::ruma::events::room::message::ReplacementMetadata;
use sha2::Sha256;

use matrix_sdk::ruma::api::client::receipt::create_receipt;
use matrix_sdk::ruma::events::{reaction::ReactionEventContent, receipt::ReceiptThread, relation::Annotation};

use super::*;

/// A suffix no other test in this run or an earlier one uses: tests running side by side start in
/// the same millisecond, and two of them creating the same user fails with "User ID already taken".
fn tag() -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    format!("{ms}x{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

pub(super) fn jwt(secret: &str, sub: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(serde_json::json!({ "sub": sub }).to_string());
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(format!("{header}.{payload}").as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{header}.{payload}.{sig}")
}

/// What a UI holds: the events coming in and the rows of the open conversation, which every
/// change has to reach in order, whatever else is being waited for.
struct Seat {
    rx: mpsc::Receiver<Ev>,
    rows: Vec<Msg>,
}

impl Seat {
    async fn next(&mut self, what: &str, deadline: tokio::time::Instant) -> Option<Ev> {
        let ev = tokio::time::timeout_at(deadline, self.rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}; rows: {:?}", bodies(&self.rows)))
            .expect("event channel closed");
        match ev {
            Ev::Timeline { diffs, .. } => {
                for diff in diffs {
                    apply(&mut self.rows, diff);
                }
                None
            }
            Ev::Error(e) => {
                eprintln!("backend error while waiting for {what}: {e}");
                Some(Ev::Error(e))
            }
            ev => Some(ev),
        }
    }
}

fn state(dir: PathBuf, hs: &str) -> (State, Seat) {
    std::fs::create_dir_all(&dir).unwrap();
    let (ev, rx) = mpsc::channel(CHANNEL_CAP);
    let st = State {
        dir,
        homeserver: hs.to_owned(),
        beeper: true,
        http: http_client().unwrap(),
        ev,
        seal: crate::vault::Seal::Plain,
        client: None,
        login_request: None,
        open: None,
        merged: None,
        merge_limit: Arc::new(std::sync::atomic::AtomicI64::new(i64::MIN)),
        rooms: Rooms::default(),
        blocked: Arc::default(),
        fetches: Arc::new(tokio::sync::Semaphore::new(ROW_FETCHES)),
        previews: Arc::new(tokio::sync::Semaphore::new(PROBES)),
        notif: None,
        incognito: Arc::new(AtomicBool::new(true)),
        tasks: Vec::new(),
        verify: verify::Verifier::default(),
        info: None,
        peer: None,
        login: None,
        browser: None,
        replaceable: false,
        update: None,
        link_task: None,
        link_made: Arc::default(),
        handoff: Default::default(),
    };
    (st, Seat { rx, rows: Vec::new() })
}

async fn wait_for<T>(seat: &mut Seat, what: &str, mut pick: impl FnMut(Ev) -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(v) = seat.next(what, deadline).await.and_then(&mut pick) {
            return v;
        }
    }
}

/// A landscape test picture, written next to the fixture's other files.
fn root_photo(dir: &Path) -> PathBuf {
    let path = dir.join("lake.jpg");
    image::RgbImage::from_fn(1600, 1000, |x, y| {
        let sky = y < 520;
        image::Rgb(if sky { [90 + (y / 6) as u8, 150 + (y / 10) as u8, 235] } else { [30, 90 + ((x + y) % 60) as u8, 120] })
    })
    .save(&path)
    .unwrap();
    path
}

/// Waits until `done` holds for the rows of the open conversation.
async fn until(seat: &mut Seat, what: &str, done: impl Fn(&[Msg]) -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !done(&seat.rows) {
        seat.next(what, deadline).await;
    }
}

fn bodies(msgs: &[Msg]) -> Vec<String> {
    msgs.iter().filter(|m| m.kind == Kind::Message).map(|m| m.body.clone()).collect()
}

/// An encrypted chat's unread count is the SDK's, worked out after the sync loop has seen the
/// message: the notification waits for it instead of taking the chat as read on another device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn an_encrypted_chat_notifies_while_the_window_is_away() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-test-{tag}"));
    let (mut alice, mut alice_rx) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut alice_rx, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();

    let room = alice.client().unwrap().create_dm(bob.user_id().unwrap()).await.unwrap();
    let room_id = room.room_id().to_owned();
    assert!(room.latest_encryption_state().await.unwrap().is_encrypted());
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(&room_id).await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    // Alice has read Bob's first message, so the SDK's count is the one used for the chat.
    let first = bob.get_room(&room_id).unwrap().send(RoomMessageEventContent::text_plain("hi")).await.unwrap();
    room.send_single_receipt(create_receipt::v3::ReceiptType::Read, ReceiptThread::Unthreaded, first.response.event_id).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while room.read_receipts().latest_active.is_none() {
        assert!(tokio::time::Instant::now() < deadline, "Alice's receipt never reached her SDK");
        while alice_rx.rx.try_recv().is_ok() {}
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    /// Puts the window back in front for the other tests, also when this one fails.
    struct Away;
    impl Drop for Away {
        fn drop(&mut self) {
            crate::FOREGROUND.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _away = Away;
    crate::FOREGROUND.store(false, std::sync::atomic::Ordering::Relaxed);
    bob.get_room(&room_id).unwrap().send(RoomMessageEventContent::text_plain("are you there?")).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !crate::SHOWN.lock().unwrap().iter().any(|chat| chat == room_id.as_str()) {
        assert!(tokio::time::Instant::now() < deadline, "no notification for the encrypted chat");
        // The backend waits on a full channel: what it says is read and dropped.
        while alice_rx.rx.try_recv().is_ok() {}
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn login_sync_decrypt_send_recover() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-test-{tag}"));
    let (alice_name, bob_name) = (format!("alice{tag}"), format!("bob{tag}"));

    // Alice goes through the production login path.
    let (mut alice, mut alice_rx) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &alice_name)).await.unwrap();
    wait_for(&mut alice_rx, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    assert!(root.join("alice/session.json").exists());

    // Bob is a plain matrix-sdk client.
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &bob_name).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();

    let alice_client = alice.client().unwrap().clone();
    let room = alice_client.create_dm(bob.user_id().unwrap()).await.unwrap();
    let room_id = room.room_id().to_owned();
    assert!(room.latest_encryption_state().await.unwrap().is_encrypted());
    wait_for(&mut alice_rx, "room in list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id).then_some(()),
        _ => None,
    })
    .await;

    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(&room_id).await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let bob_room = bob.get_room(&room_id).unwrap();
    let sent = bob_room.send(RoomMessageEventContent::text_plain("hello from bob")).await.unwrap();
    let edit = RoomMessageEventContent::text_plain("hello from bob (edited)")
        .make_replacement(ReplacementMetadata::new(sent.response.event_id.clone(), None));
    bob_room.send(edit).await.unwrap();

    // List path: the decrypted message arrives through the sync loop and becomes the preview, which
    // reads the edit.
    wait_for(&mut alice_rx, "preview of the new message", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id && s.preview.as_deref() == Some("hello from bob (edited)") && s.unread > 0).then_some(()),
        _ => None,
    })
    .await;

    // Conversation: opening it gives the message, decrypted and as its edit left it.
    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    until(&mut alice_rx, "the edited message", |rows| {
        rows.iter().any(|m| m.id == sent.response.event_id.as_str() && m.body == "hello from bob (edited)" && m.edited && !m.own && !m.sender.is_empty())
    })
    .await;
    assert!(!bodies(&alice_rx.rows).iter().any(|b| undecrypted(b)), "{:?}", bodies(&alice_rx.rows));
    assert!(alice_rx.rows.iter().any(|m| m.kind == Kind::Day), "a day row heads the messages");

    // Send path: the message shows at once, becomes an event, and Bob receives it decrypted.
    alice.handle(Cmd::Send { room: room_id.clone(), body: "hi bob".into(), reply_to: None, edit: None, mentions: Vec::new(), preview: None }).await.unwrap();
    until(&mut alice_rx, "the sent message as an event", |rows| {
        rows.iter().any(|m| m.body == "hi bob" && m.own && m.id.starts_with('$') && m.delivery == Delivery::Sent)
    })
    .await;
    let mut got = false;
    for _ in 0..20 {
        let resp = bob.sync_once(SyncSettings::default().timeout(Duration::from_secs(2))).await.unwrap();
        if let Some(update) = resp.rooms.joined.get(&room_id) {
            got |= bodies(&to_msgs(&bob_room, &update.timeline.events).await.0).contains(&"hi bob".to_owned());
        }
        if got {
            break;
        }
    }
    assert!(got, "bob never saw alice's message");

    // Bob reads it: his receipt lands on a row at or under the message.
    let hi_id = alice_rx.rows.iter().rfind(|m| m.body == "hi bob").unwrap().id.clone();
    bob_room.send_single_receipt(create_receipt::v3::ReceiptType::Read, ReceiptThread::Unthreaded, EventId::parse(&hi_id).unwrap()).await.unwrap();
    let bob_id = bob.user_id().unwrap().to_owned();
    until(&mut alice_rx, "bob's read receipt", |rows| rows.iter().skip_while(|m| m.id != hi_id).any(|m| m.seen.iter().any(|(user, _)| *user == bob_id))).await;

    // Bob starts writing: the open conversation says who.
    bob_room.typing_notice(true).await.unwrap();
    let typing = wait_for(&mut alice_rx, "bob typing", |e| match e {
        Ev::Typing { room, names } if room == room_id && !names.is_empty() => Some(names),
        _ => None,
    })
    .await;
    assert_eq!(typing.len(), 1, "{typing:?}");
    bob_room.typing_notice(false).await.unwrap();
    wait_for(&mut alice_rx, "bob stopped typing", |e| matches!(e, Ev::Typing { names, .. } if names.is_empty()).then_some(())).await;

    // Recovery: a second Alice device unlocks history with the recovery key.
    // Beeper accounts already have cross-signing; a fresh test account needs it bootstrapped.
    alice_client.encryption().bootstrap_cross_signing_if_needed(None).await.unwrap();
    let key = alice_client.encryption().recovery().enable().await.unwrap();
    alice_client.encryption().backups().wait_for_steady_state().await.unwrap();
    let (mut alice2, mut alice2_rx) = state(root.join("alice2"), &hs);
    alice2.login_jwt(jwt(&secret, &alice_name)).await.unwrap();
    wait_for(&mut alice2_rx, "NeedRecovery(true)", |e| matches!(e, Ev::NeedRecovery(true)).then_some(())).await;

    wait_for(&mut alice2_rx, "room on device 2", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id).then_some(()),
        _ => None,
    })
    .await;

    // Before recovery the history is locked.
    alice2.handle(Cmd::Open(room_id.clone())).await.unwrap();
    until(&mut alice2_rx, "locked history", |rows| bodies(rows).iter().any(|b| undecrypted(b))).await;

    let other = matrix_sdk_crypto::secret_storage::SecretStorageKey::new().to_base58();
    let wrong = alice2.handle(Cmd::Recover(other)).await.unwrap_err().to_string();
    assert!(wrong.contains("does not match"), "{wrong}");
    let garbage = alice2.handle(Cmd::Recover("not a key".into())).await.unwrap_err().to_string();
    assert!(garbage.contains("not a recovery code"), "{garbage}");

    // Grouped and padded the way recovery codes are displayed.
    let spaced: String = key.chars().collect::<Vec<_>>().chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ");
    alice2.handle(Cmd::Recover(format!("  {spaced}\n"))).await.unwrap();
    wait_for(&mut alice2_rx, "NeedRecovery(false)", |e| matches!(e, Ev::NeedRecovery(false)).then_some(())).await;

    // With the keys' backup unlocked, the open conversation reads itself.
    until(&mut alice2_rx, "history on device 2", |rows| {
        let read = bodies(rows);
        read.contains(&"hello from bob (edited)".to_owned()) && read.contains(&"hi bob".to_owned()) && !read.iter().any(|b| undecrypted(b))
    })
    .await;

    alice2.handle(Cmd::Previews(vec![room_id.clone()])).await.unwrap();
    let preview = wait_for(&mut alice2_rx, "refreshed preview", |e| match e {
        Ev::Rooms(r) => r.into_iter().find(|s| s.id == room_id && s.preview.as_deref().is_some_and(|p| !p.ends_with(utd()))),
        _ => None,
    })
    .await;
    assert_eq!(preview.preview.as_deref(), Some("You: hi bob"));

    // A summary cached by an older build: no `dm`, an unread count that has since changed.
    let stale = alice2.rooms.lock().unwrap().get_mut(&room_id).map(|r| (r.dm, r.unread) = (false, 99));
    assert!(stale.is_some());
    let notif = alice2.notif.clone().unwrap();
    let fixed = refresh_cached(alice2.client().unwrap(), &notif, &alice2.rooms).await;
    let fixed = fixed.iter().find(|s| s.id == room_id).unwrap();
    assert!(fixed.dm && fixed.unread == 0, "dm {} unread {}", fixed.dm, fixed.unread);

    // Chat actions round-trip through the server and come back in the summary.
    for (action, check) in [
        (ChatAction::Pin(true), (|s| s.pinned) as fn(&RoomSummary) -> bool),
        (ChatAction::Pin(false), |s| !s.pinned),
        (ChatAction::LowPriority(true), |s| s.low_priority),
        (ChatAction::LowPriority(false), |s| !s.low_priority),
        // Element's mute (an override rule) and Beeper's (a room rule) both read as muted.
        (ChatAction::Mute(RoomNotificationMode::Mute), |s| s.muted),
        (ChatAction::Mute(RoomNotificationMode::AllMessages), |s| !s.muted),
        (ChatAction::Mute(RoomNotificationMode::MentionsAndKeywordsOnly), |s| s.muted),
        (ChatAction::Mute(RoomNotificationMode::AllMessages), |s| !s.muted),
        (ChatAction::Unread(true), |s| s.marked_unread && s.is_unread()),
        (ChatAction::Unread(false), |s| !s.is_unread()),
        (ChatAction::Archive(true), |s| s.archived),
        (ChatAction::Archive(false), |s| !s.archived),
    ] {
        alice2.handle(Cmd::Chat(room_id.clone(), action)).await.unwrap();
        wait_for(&mut alice2_rx, &format!("{action:?}"), |e| match e {
            Ev::Rooms(r) => r.iter().any(|s| s.id == room_id && check(s)).then_some(()),
            _ => None,
        })
        .await;
    }

    // A message from someone else brings an archived chat back.
    alice2.handle(Cmd::Chat(room_id.clone(), ChatAction::Archive(true))).await.unwrap();
    wait_for(&mut alice2_rx, "archived", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id && s.archived).then_some(()),
        _ => None,
    })
    .await;
    let ping = bob_room.send(RoomMessageEventContent::text_plain("are you there?")).await.unwrap().response.event_id;
    wait_for(&mut alice2_rx, "unarchived by a new message", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id && !s.archived).then_some(()),
        _ => None,
    })
    .await;

    // React, reply, edit, delete: each shows on the rows of the open conversation.
    let room = room_id.clone();
    let reacted = |rows: &[Msg]| rows.iter().find(|m| m.id == ping.as_str()).is_some_and(|m| m.reactions.iter().any(|r| r.key == "👍" && r.own && r.count == 1));
    until(&mut alice2_rx, "the new message", |rows| rows.iter().any(|m| m.id == ping.as_str())).await;
    alice2.handle(Cmd::React { room: room.clone(), target: ping.to_string(), key: "👍".into() }).await.unwrap();
    until(&mut alice2_rx, "the reaction", reacted).await;
    alice2.handle(Cmd::Send { room: room.clone(), body: "yes".into(), reply_to: Some(ping.to_string()), edit: None, mentions: Vec::new(), preview: None }).await.unwrap();
    let replied = |m: &&Msg| m.body == "yes" && m.own && m.id.starts_with('$') && m.reply.as_ref().is_some_and(|q| q.id == ping.as_str() && q.text == "are you there?");
    until(&mut alice2_rx, "the reply with its quote", |rows| rows.iter().any(|m| replied(&m))).await;
    let reply_id = alice2_rx.rows.iter().find(replied).unwrap().id.clone();
    alice2.handle(Cmd::Send { room: room.clone(), body: "yes!".into(), reply_to: None, edit: Some(reply_id.clone()), mentions: Vec::new(), preview: None }).await.unwrap();
    until(&mut alice2_rx, "the edit", |rows| rows.iter().any(|m| m.id == reply_id && m.body == "yes!" && m.edited)).await;
    // The chat list's preview follows an edit and a deletion of the message it shows.
    let rooms = alice2.rooms.clone();
    let preview_is = |want: String| {
        let (rooms, room) = (rooms.clone(), room.clone());
        async move {
            for _ in 0..100 {
                if rooms.lock().unwrap().get(&room).and_then(|r| r.preview.clone()) == Some(want.clone()) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("preview never read {want:?}: {:?}", rooms.lock().unwrap().get(&room).map(|r| r.preview.clone()));
        }
    };
    preview_is("You: yes!".into()).await;
    // The same reaction again takes it back.
    alice2.handle(Cmd::React { room: room.clone(), target: ping.to_string(), key: "👍".into() }).await.unwrap();
    until(&mut alice2_rx, "the reaction gone", |rows| !reacted(rows)).await;
    alice2.handle(Cmd::Delete { room: room.clone(), target: reply_id.clone() }).await.unwrap();
    until(&mut alice2_rx, "the deletion", |rows| rows.iter().any(|m| m.id == reply_id && m.deleted)).await;
    preview_is(format!("You: {}", deleted())).await;
    // A poll: it starts with its answers, then ends.
    let answers = vec!["Pizza".to_owned(), "Soup".to_owned()];
    alice2.handle(Cmd::SendPoll { room: room.clone(), question: "Lunch?".into(), answers, multiple: false }).await.unwrap();
    let open_poll = |m: &&Msg| m.own && m.poll.as_ref().is_some_and(|p| p.question == "Lunch?" && p.answers.len() == 2 && p.ended.is_none());
    until(&mut alice2_rx, "the poll", |rows| rows.iter().any(|m| open_poll(&m))).await;
    let poll_id = alice2_rx.rows.iter().find(open_poll).unwrap().id.clone();
    alice2.handle(Cmd::EndPoll { room: room.clone(), target: poll_id.clone() }).await.unwrap();
    until(&mut alice2_rx, "the poll ended", |rows| rows.iter().any(|m| m.id == poll_id && m.poll.as_ref().is_some_and(|p| p.ended.is_some()))).await;
    // Media: a picture sent to an encrypted room comes back with its shape, a thumbnail and a
    // viewing copy no larger than their limits, and downloads byte for byte.
    let picture = root.join("holiday photo.png");
    image::RgbImage::from_fn(2400, 1200, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])).save(&picture).unwrap();
    alice2.handle(Cmd::Attach { room: room.clone(), path: picture.clone(), reply_to: None }).await.unwrap();
    until(&mut alice2_rx, "the picture", |rows| rows.iter().any(|m| m.media.is_some() && m.id.starts_with('$'))).await;
    let (photo_id, media) = alice2_rx.rows.iter().find_map(|m| m.media.clone().map(|media| (m.id.clone(), media))).unwrap();
    assert_eq!((media.kind, media.dims, media.name.as_str()), (MediaKind::Image, Some((2400, 1200)), "image.png"));
    let longest = |bytes: &[u8]| {
        let image = image::load_from_memory(bytes).unwrap();
        image.width().max(image.height())
    };
    alice2.handle(Cmd::Thumbs(vec![(photo_id.clone(), media.clone())])).await.unwrap();
    let thumb = wait_for(&mut alice2_rx, "thumbnail", |e| match e {
        Ev::Thumb(id, bytes) if id == photo_id => Some(bytes),
        _ => None,
    })
    .await;
    assert_eq!(longest(&thumb), THUMB_PX);
    alice2.handle(Cmd::View(photo_id.clone(), media.clone())).await.unwrap();
    let full = wait_for(&mut alice2_rx, "viewing copy", |e| match e {
        Ev::Viewed(id, bytes) if id == photo_id => Some(bytes),
        _ => None,
    })
    .await;
    assert_eq!(longest(&full), VIEW_PX);
    alice2.handle(Cmd::Fetch(photo_id.clone(), media)).await.unwrap();
    let saved = wait_for(&mut alice2_rx, "downloaded file", |e| match e {
        Ev::Fetched(id, path) if id == photo_id => path,
        _ => None,
    })
    .await;
    assert!(saved.starts_with(root.join("alice2/media")) && saved.ends_with("image.png"), "{saved:?}");
    assert_eq!(std::fs::read(&saved).unwrap(), std::fs::read(&picture).unwrap());
    // The same picture from the preview, without HD and with a caption: at most 2048 px, as JPEG,
    // and the caption is the body while the file name moves to `filename` (MSC2530).
    alice2.handle(Cmd::AttachMedia { room: room.clone(), path: picture.clone(), reply_to: None, caption: "sunset".into(), hd: false }).await.unwrap();
    until(&mut alice2_rx, "the captioned picture", |rows| rows.iter().any(|m| m.body == "sunset" && m.media.is_some())).await;
    let shrunk = alice2_rx.rows.iter().find(|m| m.body == "sunset").and_then(|m| m.media.clone()).unwrap();
    assert_eq!((shrunk.dims, shrunk.name.as_str()), (Some((2048, 1024)), "image.jpg"));

    // A chat with no messages, as a bridge creates them before it brings the history in: it has
    // no time, so it sorts last, and it is marked as looked at. Its first message dates it.
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.name = Some("Just connected".into());
    req.invite = vec![alice_client.user_id().unwrap().to_owned()];
    let quiet = bob.create_room(req).await.unwrap();
    let quiet_id = quiet.room_id().to_owned();
    alice_client.sync_once(SyncSettings::default()).await.unwrap();
    alice_client.join_room_by_id(&quiet_id).await.unwrap();
    wait_for(&mut alice2_rx, "empty chat looked at", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == quiet_id && s.dated && s.ts == 0 && s.preview.is_none()).then_some(()),
        _ => None,
    })
    .await;
    // A cache from an older build gave such a chat the time of a state event; whichever of the
    // startup pass and a row's own refresh gets to it first, it must lose that time.
    alice2.rooms.lock().unwrap().get_mut(&quiet_id).map(|r| (r.ts, r.dated) = (777, false)).unwrap();
    alice2.handle(Cmd::Previews(vec![quiet_id.clone()])).await.unwrap();
    wait_for(&mut alice2_rx, "stale time dropped", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == quiet_id && s.dated && s.ts == 0).then_some(()),
        _ => None,
    })
    .await;
    // A chat with messages whose cached time is a guess gets its last message's time.
    alice2.rooms.lock().unwrap().get_mut(&room_id).map(|r| (r.ts, r.dated) = (1, false)).unwrap();
    alice2.handle(Cmd::Previews(vec![room_id.clone()])).await.unwrap();
    wait_for(&mut alice2_rx, "guessed time replaced", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id && s.dated && s.ts > 1_600_000_000_000).then_some(()),
        _ => None,
    })
    .await;
    // A chat left while the app was closed disappears from the cache at the next start.
    let gone = matrix_sdk::ruma::room_id!("!left-long-ago:localhost").to_owned();
    let ghost = RoomSummary { id: gone.clone(), ..alice2.rooms.lock().unwrap()[&quiet_id].clone() };
    alice2.rooms.lock().unwrap().insert(gone.clone(), ghost);
    drop_left(alice2.client().unwrap(), &alice2.rooms, &alice2.ev).await;
    assert!(!alice2.rooms.lock().unwrap().contains_key(&gone));
    assert!(alice2.rooms.lock().unwrap().contains_key(&quiet_id) && alice2.rooms.lock().unwrap().contains_key(&room_id));
    wait_for(&mut alice2_rx, "RoomGone for the left chat", |e| matches!(e, Ev::RoomGone(id) if id == gone).then_some(())).await;

    quiet.send(RoomMessageEventContent::text_plain("first!")).await.unwrap();
    wait_for(&mut alice2_rx, "first message dates the chat", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == quiet_id && s.ts > 0 && s.preview.as_deref().is_some_and(|p| p.ends_with("first!"))).then_some(()),
        _ => None,
    })
    .await;

    // After a reload the deleted reply is still a deleted message, not "unable to decrypt".
    alice2.handle(Cmd::Close).await.unwrap();
    alice2.handle(Cmd::Open(room.clone())).await.unwrap();
    until(&mut alice2_rx, "the conversation again", |rows| rows.iter().any(|m| m.id == reply_id)).await;
    assert!(alice2_rx.rows.iter().any(|m| m.id == reply_id && m.deleted));
    assert!(!bodies(&alice2_rx.rows).iter().any(|b| undecrypted(b)), "{:?}", bodies(&alice2_rx.rows));

    let _ = std::fs::remove_dir_all(&root);
}

/// Not a check: seeds a homeserver for manual GUI runs that mirror a Beeper account opened on a
/// new device. Writes `session.json` (a fresh, never-used device) and `recovery-key` to
/// GUI_FIXTURE_DIR; reads `avatar.png` from there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "GUI fixture, needs a local homeserver"]
async fn gui_fixture() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let out = PathBuf::from(std::env::var("GUI_FIXTURE_DIR").expect("GUI_FIXTURE_DIR"));
    let tag = tag();
    let store = std::env::temp_dir().join(format!("beeper-gpui-fixture-{tag}"));
    let http = reqwest::Client::new();

    let login = |name: String| {
        let (hs, secret, store) = (hs.clone(), secret.clone(), store.clone());
        async move {
            let client = Client::builder().homeserver_url(&hs).sqlite_store(store.join(&name), None).build().await.unwrap();
            let mut data = JsonObject::new();
            data.insert("token".into(), jwt(&secret, &name).into());
            client.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().initial_device_display_name(&name).await.unwrap();
            client.sync_once(SyncSettings::default()).await.unwrap();
            client
        }
    };
    let alice = login(format!("alice{tag}")).await;
    let bob = login(format!("bob{tag}")).await;
    let carol = login(format!("carol{tag}")).await;
    alice.encryption().bootstrap_cross_signing_if_needed(None).await.unwrap();
    let key = alice.encryption().recovery().enable().await.unwrap();

    let png = std::fs::read(out.join("avatar.png")).unwrap();
    let upload: serde_json::Value = http
        .post(format!("{hs}/_matrix/media/v3/upload"))
        .bearer_auth(alice.access_token().unwrap())
        .header("Content-Type", "image/png")
        .body(png)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .map(|b| serde_json::from_slice(&b).unwrap())
        .unwrap();

    // One person with a picture, for the faces beside a group's messages.
    let picture = matrix_sdk::ruma::OwnedMxcUri::from(upload["content_uri"].as_str().unwrap());
    carol.account().set_avatar_url(Some(&picture)).await.unwrap();

    async fn join(who: &Client, room: &RoomId) -> Room {
        who.sync_once(SyncSettings::default()).await.unwrap();
        who.join_room_by_id(room).await.unwrap();
        who.sync_once(SyncSettings::default()).await.unwrap();
        who.get_room(room).unwrap()
    }
    async fn say(room: &Room, text: &str) -> OwnedEventId {
        room.send(RoomMessageEventContent::text_plain(text)).await.unwrap().response.event_id
    }

    let dm = alice.create_dm(bob.user_id().unwrap()).await.unwrap();
    let bob_dm = join(&bob, dm.room_id()).await;
    say(&bob_dm, "Are we still on for Saturday?").await;
    say(&dm, "Yes, 10 at the station").await;
    say(&bob_dm, "Great, I'll bring the map").await;
    // The user's last word, which the other side has read.
    let last = say(&dm, "See you there").await;
    // Formatted messages, shaped like what bridges send: a markdown-ish `body` next to the HTML.
    let html = |body: &str, formatted: &str| RoomMessageEventContent::text_html(body, formatted);
    bob_dm.send(html("**Bold** and _italic_ and ~~gone~~, see [the map](https://example.com/map)", "<strong>Bold</strong> and <em>italic</em> and <del>gone</del>, see <a href=\"https://example.com/map\">the map</a>")).await.unwrap();
    bob_dm.send(html("- tent\n- stove\n\n1. pack\n2. drive", "<ul><li>tent</li><li>stove</li></ul><ol><li>pack</li><li>drive</li></ol>")).await.unwrap();
    bob_dm.send(html("```\nlet a = 1;\nlet b = a + 1;\n```", "<pre><code>let a = 1;\nlet b = a + 1;\n</code></pre>")).await.unwrap();
    bob_dm.send(html("> Quoted line\n\nAnd my answer", "<blockquote><p>Quoted line</p></blockquote><p>And my answer</p>")).await.unwrap();
    bob_dm.send(html("> Shared your story\n\n[https://www.instagram.com/stories/mapfriend/3000000000000000000/](https://www.instagram.com/stories/mapfriend/3000000000000000000/?reel_id=3000000000000000000)", "<blockquote>\n<p>Shared your story</p>\n</blockquote>\n<p><a href=\"https://www.instagram.com/stories/mapfriend/3000000000000000000/?reel_id=3000000000000000000\">https://www.instagram.com/stories/mapfriend/3000000000000000000/</a></p>")).await.unwrap();
    // Bob syncs only after his last message here: messages he sends after a sync reached Alice's
    // device with the room key at a later index, which left his first two locked (seen, not
    // understood).
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob_dm.send_single_receipt(create_receipt::v3::ReceiptType::Read, ReceiptThread::Unthreaded, last).await.unwrap();

    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.name = Some("Weekend trip".into());
    req.invite = vec![bob.user_id().unwrap().to_owned(), carol.user_id().unwrap().to_owned()];
    let group = alice.create_room(req).await.unwrap();
    group.enable_encryption().await.unwrap();
    group.send_state_event_raw("m.room.avatar", "", serde_json::json!({ "url": upload["content_uri"] })).await.unwrap();
    let (bob_group, carol_group) = (join(&bob, group.room_id()).await, join(&carol, group.room_id()).await);
    say(&carol_group, "Booked the cabin").await;
    let question = say(&bob_group, "Who drives?").await;
    let reply = Reply { event_id: question.clone(), enforce_thread: EnforceThread::MaybeThreaded, add_mentions: AddMentions::Yes };
    let answer = RoomMessageEventContent::text_plain("I can, my car fits four");
    carol_group.send(carol_group.make_reply_event(answer.into(), reply).await.unwrap()).await.unwrap();
    for who in [&carol_group, &group] {
        who.send(ReactionEventContent::new(Annotation::new(question.clone(), "👍".into()))).await.unwrap();
    }
    // Mentions, as Matrix writes them: a link in the HTML form plus `m.mentions`.
    let me = alice.user_id().unwrap();
    let asks = RoomMessageEventContent::text_html(
        format!("@{} can you bring the tent?", me.localpart()),
        format!("<a href=\"https://matrix.to/#/{me}\">{}</a> can you bring the tent?", me.localpart()),
    );
    bob_group.send(asks.add_mentions(Mentions::with_user_ids([me.to_owned()]))).await.unwrap();
    carol_group.send(RoomMessageEventContent::text_plain("@room we leave at 9 sharp").add_mentions(Mentions::with_room_mention())).await.unwrap();
    // A poll with votes from two people, as bridges send them (the `org.matrix.msc3381` names),
    // and a shared place.
    let text = |text: &str| serde_json::json!({ "org.matrix.msc1767.text": text });
    let answer = |id: &str, text: &str| serde_json::json!({ "id": id, "org.matrix.msc1767.text": text });
    let poll = serde_json::json!({
        "org.matrix.msc3381.poll.start": {
            "question": text("Which day do we leave?"),
            "kind": "org.matrix.msc3381.poll.disclosed",
            "max_selections": 1,
            "answers": [answer("fri", "Friday evening"), answer("sat", "Saturday morning"), answer("sun", "Sunday")],
        },
        "org.matrix.msc1767.text": "Which day do we leave?",
    });
    let poll_id = bob_group.send_raw("org.matrix.msc3381.poll.start", poll).await.unwrap().response.event_id;
    for (who, answer) in [(&carol_group, "sat"), (&group, "fri")] {
        let vote = serde_json::json!({
            "org.matrix.msc3381.poll.response": { "answers": [answer] },
            "m.relates_to": { "rel_type": "m.reference", "event_id": poll_id },
        });
        who.send_raw("org.matrix.msc3381.poll.response", vote).await.unwrap();
    }
    let place = serde_json::json!({ "msgtype": "m.location", "body": "Lakeside cabin", "geo_uri": "geo:52.52008,13.40495" });
    carol_group.send_raw("m.room.message", place).await.unwrap();
    // A link with the preview a bridge attaches to it.
    let preview = serde_json::json!({
        "msgtype": "m.text",
        "body": "The cabin: https://example.org/cabins/lakeside, looks good?",
        "com.beeper.linkpreviews": [{
            "matched_url": "https://example.org/cabins/lakeside",
            "og:title": "Lakeside cabin for six",
            "og:description": "Two bedrooms, a wood stove and a jetty. Twenty minutes from the station by bus.",
            "og:site_name": "Example Cabins",
            "og:image": upload["content_uri"],
            "og:image:width": 512,
            "og:image:height": 512,
        }],
    });
    bob_group.send_raw("m.room.message", preview).await.unwrap();
    // Lines about the chat itself: someone comes and goes, the description changes.
    let dave = login(format!("dave{tag}")).await;
    group.invite_user_by_id(dave.user_id().unwrap()).await.unwrap();
    let dave_group = join(&dave, group.room_id()).await;
    dave_group.leave().await.unwrap();
    group.set_room_topic("Cabin by the lake").await.unwrap();
    group.set_room_topic("Cabin by the lake, 14 to 16 June").await.unwrap();

    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.name = Some("Mum".into());
    req.invite = vec![bob.user_id().unwrap().to_owned()];
    let bridged = alice.create_room(req).await.unwrap();
    let bridge = serde_json::json!({ "protocol": { "id": "whatsapp", "displayname": "WhatsApp" } });
    bridged.send_state_event_raw("m.bridge", "fixture", bridge).await.unwrap();
    let bob_bridged = join(&bob, bridged.room_id()).await;
    say(&bob_bridged, "Call me when you land").await;
    say(&bob_bridged, "And take a jacket, it is cold here").await;

    // Media, plain and encrypted: a photo, a document, and a photo with a caption.
    let photo = root_photo(&out);
    for (room, path) in [(&bob_bridged, &photo), (&bob_group, &photo), (&carol_group, &out.join("avatar.png"))] {
        attach(room, path, None, "", true).await.unwrap();
    }
    let notes = out.join("packing list.txt");
    std::fs::write(&notes, "tent, stove, map\n").unwrap();
    attach(&carol_group, &notes, None, "", true).await.unwrap();

    // A bridged one-to-one chat as Beeper has them: no name, the other person and a bridge bot
    // that the room lists as a service member. Also: letters outside the basic fonts, two lines.
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![bob.user_id().unwrap().to_owned(), carol.user_id().unwrap().to_owned()];
    let direct = alice.create_room(req).await.unwrap();
    let bot = serde_json::json!({ "service_members": [carol.user_id().unwrap()] });
    direct.send_state_event_raw("io.element.functional_members", "", bot).await.unwrap();
    let bridge = serde_json::json!({ "protocol": { "id": "signal", "displayname": "Signal" }, "com.beeper.room_type.v2": "dm" });
    direct.send_state_event_raw("m.bridge", "fixture", bridge).await.unwrap();
    let (bob_direct, _) = (join(&bob, direct.room_id()).await, join(&carol, direct.room_id()).await);
    say(&bob_direct, "już ide XDD\nzaraz będę, 𝑺𝒉𝒖 🍮🐰 też").await;

    alice.sync_once(SyncSettings::default()).await.unwrap();
    alice.encryption().backups().wait_for_steady_state().await.unwrap();

    // The app's device: logged in over plain HTTP so no crypto store claims its keys.
    let body = serde_json::json!({ "type": "org.matrix.login.jwt", "token": jwt(&secret, &format!("alice{tag}")) });
    let session: serde_json::Value =
        serde_json::from_slice(&http.post(format!("{hs}/_matrix/client/v3/login")).body(body.to_string()).send().await.unwrap().bytes().await.unwrap()).unwrap();
    let saved = serde_json::json!({ "session": {
        "user_id": session["user_id"], "device_id": session["device_id"], "access_token": session["access_token"],
    }});
    std::fs::write(out.join("session.json"), serde_json::to_vec(&saved).unwrap()).unwrap();
    std::fs::write(out.join("recovery-key"), &key).unwrap();
    let _ = std::fs::remove_dir_all(&store);
}

/// A user with a password, made through Synapse's shared-secret registration
/// (`registration_shared_secret` in homeserver.yaml), the one way this test server lets one in.
async fn register_with_password(hs: &str, secret: &str, name: &str, password: &str) {
    let http = http_client().unwrap();
    let url = format!("{hs}/_synapse/admin/v1/register");
    let nonce: serde_json::Value = serde_json::from_slice(&http.get(&url).send().await.unwrap().bytes().await.unwrap()).unwrap();
    let nonce = nonce["nonce"].as_str().unwrap();
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(format!("{nonce}\0{name}\0{password}\0notadmin").as_bytes());
    let mac: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let body = serde_json::json!({ "nonce": nonce, "username": name, "password": password, "admin": false, "mac": mac });
    let resp = http.post(&url).body(body.to_string()).send().await.unwrap();
    assert!(resp.status().is_success(), "registration: {}", resp.text().await.unwrap());
}

/// A new account through the client registration API, on a local Synapse with
/// `enable_registration` and its one dummy step; the invite code step is a unit test in signin.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local Synapse with enable_registration"]
async fn register_signs_the_new_account_in() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-register-{tag}"));
    let (name, password) = (format!("dave{tag}"), format!("pw-{tag}-not-for-production"));
    let register = |name: &str| Cmd::Register { server: hs.clone(), user: name.to_owned(), password: password.clone(), code: String::new() };
    let (mut st, mut rx) = state(root.clone(), beeper::HOMESERVER_URL);
    st.handle(register(&name)).await.unwrap();
    wait_for(&mut rx, "Ready", |e| matches!(e, Ev::Ready { beeper: false, .. }).then_some(())).await;
    assert!(!std::fs::read_to_string(root.join("session.json")).unwrap().contains(&password));
    // The same name again is taken, as a second state making it would hear.
    let (mut again, _rx) = state(std::env::temp_dir().join(format!("beeper-gpui-register-{tag}-2")), beeper::HOMESERVER_URL);
    assert_eq!(again.handle(register(&name)).await.unwrap_err().to_string(), "That user name is taken.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local Synapse; also MATRIX_TEST_REGISTRATION_SECRET, see register_with_password"]
async fn password_login_restore_sign_out() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_REGISTRATION_SECRET").expect("MATRIX_TEST_REGISTRATION_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-password-{tag}"));
    let (name, password) = (format!("carol{tag}"), format!("pw-{tag}-not-for-production"));
    register_with_password(&hs, &secret, &name, &password).await;
    let login = |password: &str| Cmd::PasswordLogin { server: hs.clone(), user: name.clone(), password: password.to_owned() };

    // The state starts out pointed at Beeper, as the app does.
    let (mut st, mut rx) = state(root.clone(), beeper::HOMESERVER_URL);
    let wrong = st.handle(login("not the password")).await.unwrap_err().to_string();
    assert_eq!(wrong, "Wrong user name or password.");
    let insecure = st.handle(Cmd::PasswordLogin { server: "http://example.org".into(), user: name.clone(), password: password.clone() });
    assert_eq!(insecure.await.unwrap_err().to_string(), "This address is not encrypted. Use https.");
    let nowhere = st.handle(Cmd::PasswordLogin { server: "nowhere.invalid".into(), user: name.clone(), password: password.clone() });
    assert_eq!(nowhere.await.unwrap_err().to_string(), "No Matrix server found at nowhere.invalid.");

    st.handle(login(&password)).await.unwrap();
    let beeper = wait_for(&mut rx, "Ready", |e| match e {
        Ev::Ready { beeper, .. } => Some(beeper),
        _ => None,
    })
    .await;
    assert!(!beeper);
    let saved = std::fs::read_to_string(root.join("session.json")).unwrap();
    assert!(!saved.contains(&password));
    let saved: SavedSession = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved.homeserver.as_deref().map(|h| h.trim_end_matches('/')), Some(hs.trim_end_matches('/')));
    // The token of another homeserver never goes to Beeper's account API.
    assert!(st.api().is_err());
    assert_eq!(st.handle(Cmd::Networks).await.unwrap_err().to_string(), "Networks are a Beeper feature");

    // A restart finds the account on its own server.
    for task in st.tasks.drain(..) {
        task.abort();
    }
    drop((st, rx));
    let (mut st, mut rx) = state(root.clone(), beeper::HOMESERVER_URL);
    assert!(st.restore().await.unwrap());
    let user = wait_for(&mut rx, "Ready after restart", |e| match e {
        Ev::Ready { user, beeper: false, .. } => Some(user),
        _ => None,
    })
    .await;
    assert_eq!(user.localpart(), name);
    assert_eq!(st.homeserver.trim_end_matches('/'), hs.trim_end_matches('/'));
    st.client().unwrap().whoami().await.unwrap();

    st.handle(Cmd::SignOut).await.unwrap();
    wait_for(&mut rx, "NeedLogin", |e| matches!(e, Ev::NeedLogin).then_some(())).await;
    assert!(!root.join("session.json").exists());
    assert!(st.beeper);
    assert_eq!(st.homeserver, beeper_homeserver());
    let _ = std::fs::remove_dir_all(&root);
}

/// The SDK's store opens only with the key it was made with, and keeps the values unreadable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_opens_only_with_its_key() {
    let dir = std::env::temp_dir().join(format!("beeper-gpui-storekey-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut st, _rx) = state(dir.clone(), "http://localhost:1");
    let key = |byte| Seal::Sealed(Arc::new(zeroize::Zeroizing::new([byte; vault::KEY_LEN])));
    use matrix_sdk::store::{StateStoreDataKey, StateStoreDataValue};
    // A filter is stored like the rest of the state; `set_custom_value` would not do, the SDK keeps
    // those values plain (only sliding sync and OAuth use them).
    let secret = "meet at the old mill";
    let probe = StateStoreDataKey::Filter("probe");
    st.seal = key(1);
    let client = st.client_builder().homeserver_url("http://localhost:1").build().await.unwrap();
    client.state_store().set_kv_data(probe, StateStoreDataValue::Filter(secret.into())).await.unwrap();
    drop(client);

    let client = st.client_builder().homeserver_url("http://localhost:1").build().await.unwrap();
    assert_eq!(client.state_store().get_kv_data(probe).await.unwrap().and_then(|v| v.into_filter()).as_deref(), Some(secret));
    drop(client);

    st.seal = key(2);
    let wrong = st.client_builder().homeserver_url("http://localhost:1").build().await.expect_err("another key is refused");
    assert!(key_rejected(&wrong), "{wrong}");

    // Without a key the store opens, but the value does not come out of it.
    st.seal = Seal::Plain;
    let client = st.client_builder().homeserver_url("http://localhost:1").build().await.unwrap();
    let read = client.state_store().get_kv_data(probe).await;
    assert!(!matches!(read, Ok(Some(StateStoreDataValue::Filter(ref f))) if f == secret));
    drop(client);

    for file in std::fs::read_dir(dir.join("store")).unwrap() {
        let file = file.unwrap().path();
        // A closing connection may remove its WAL meanwhile.
        let Ok(raw) = std::fs::read(&file) else { continue };
        assert!(!raw.windows(secret.len()).any(|w| w == secret.as_bytes()), "plain value in {}", file.display());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a sealed account leaves on disk, to check that an error path deleted none of it.
fn sealed_account(dir: &Path) -> Vec<PathBuf> {
    let files: Vec<PathBuf> = ["store.key", "session.enc", "rooms.enc", "drafts.enc"].iter().map(|f| dir.join(f)).collect();
    std::fs::create_dir_all(dir.join("store")).unwrap();
    std::fs::write(dir.join("store").join("matrix-sdk-state.sqlite3"), b"x").unwrap();
    for f in &files {
        std::fs::write(f, [1u8; 40]).unwrap();
    }
    files
}

fn all_there(files: &[PathBuf]) -> bool {
    files.iter().all(|f| f.exists()) && files[0].with_file_name("store").join("matrix-sdk-state.sqlite3").exists()
}

/// Error paths sign out at most; they never delete. A sign-in replaces an account only once it is
/// known not to open here.
#[tokio::test]
async fn errors_on_start_delete_nothing() {
    let key = || Seal::Sealed(Arc::new(zeroize::Zeroizing::new([3; crate::vault::KEY_LEN])));
    // A damaged or newer session file: signed out, kept.
    for (name, bytes) in [("short", vec![1u8, 0, 0]), ("version", vec![9u8; 40])] {
        let dir = std::env::temp_dir().join(format!("beeper-gpui-keep-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut st, _seat) = state(dir.clone(), "http://127.0.0.1:9");
        let files = sealed_account(&dir);
        std::fs::write(dir.join("session.enc"), &bytes).unwrap();
        st.seal = key();
        assert!(!st.restore().await.unwrap(), "{name}");
        assert!(all_there(&files), "{name}: nothing deleted");
        assert!(st.replaceable && !st.seal.sealed());
        // The sign-in that follows starts clean (desktop: a plain store).
        st.fresh_store().unwrap();
        assert!(!dir.join("store").exists() && !dir.join("session.enc").exists() && !dir.join("drafts.enc").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    let dir = std::env::temp_dir().join(format!("beeper-gpui-keep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut st, _seat) = state(dir.clone(), "http://127.0.0.1:9");
    let files = sealed_account(&dir);
    // A session sealed with another key: the key is lost, the files stay.
    std::fs::write(dir.join("session.enc"), crate::vault::seal(&[4; crate::vault::KEY_LEN], "session.json", b"{}").unwrap()).unwrap();
    st.seal = key();
    assert!(!st.restore().await.unwrap());
    assert!(all_there(&files) && st.replaceable);
    // A key that cannot be unwrapped (no key store here): signed out, nothing deleted.
    st.replaceable = false;
    assert!(!st.unlock().await);
    assert!(all_there(&files) && st.replaceable);
    // An I/O error is no verdict: restore fails, to be retried, and nothing is replaceable.
    st.replaceable = false;
    std::fs::remove_file(dir.join("session.enc")).unwrap();
    std::fs::create_dir(dir.join("session.enc")).unwrap();
    st.seal = key();
    assert!(st.restore().await.is_err());
    assert!(!st.replaceable && dir.join("store.key").exists());
    // And a sign-in does not replace a session that may still open.
    assert!(st.fresh_store().is_err());
    assert!(dir.join("store.key").exists() && dir.join("store").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn named_groups_of_two_are_not_one_to_one() {
    let kind = |k: &str| Some(Some(k.to_owned()));
    assert!(!one_to_one(None, true), "a named chat of two people no bridge made");
    assert!(one_to_one(None, false), "an unnamed chat of two");
    assert!(one_to_one(kind("dm"), true), "a bridged one-to-one chat named after the person");
    assert!(!one_to_one(kind("group_dm"), true) && !one_to_one(kind(""), false));
    assert!(one_to_one(Some(None), true), "an older bridge that does not tell the kind");
}

#[test]
fn encrypted_chats_count_unread_on_the_device() {
    assert_eq!(unread(true, false, (9, 0), Some((4, 2, 1))), (2, 1));
    assert_eq!(unread(true, false, (9, 0), None), (9, 0), "no read receipt found yet: the server's count");
    assert_eq!(unread(false, false, (3, 1), Some((7, 5, 0))), (3, 1));
}

#[test]
fn a_muted_chat_counts_every_unread_message() {
    assert_eq!(unread(false, true, (0, 0), Some((4, 0, 0))), (4, 0), "push rules count nothing in a muted chat");
    assert_eq!(unread(true, true, (9, 1), Some((4, 1, 1))), (4, 1));
    assert_eq!(unread(false, true, (0, 0), None), (0, 0), "no read receipt found yet");
}

#[test]
fn emotes_name_their_sender_once_in_the_list() {
    let mut m = Msg::bare("$e".into(), Kind::Message, "@ann:x".try_into().unwrap());
    (m.sender, m.body) = ("Ann".into(), "waves at Bob".into());
    m.mentions.push(9..12);
    act(&mut m);
    assert_eq!((preview(&m, false), &m.body[m.mentions[0].clone()]), ("* Ann waves at Bob".to_owned(), "Bob"));
}

#[test]
fn locked_messages_tell_why() {
    use matrix_sdk_crypto::types::events::UtdCause;
    assert_eq!(utd_because(UtdCause::Unknown), utd());
    assert_ne!(utd_because(UtdCause::SentBeforeWeJoined), utd());
    assert!(undecrypted(utd()) && undecrypted(utd_because(UtdCause::WithheldBySender)));
    assert!(!undecrypted("hello") && !undecrypted(""));
}

#[test]
fn old_downloads_are_swept() {
    let dir = std::env::temp_dir().join(format!("beeper-gpui-media-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Other tests sign out meanwhile, which moves the generation on; one try of several lands.
    let path = (0..10).find_map(|_| save_media(&dir, media_generation(), "$event:x", "photo.jpg", b"jpeg").ok()).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"jpeg");
    sweep_media(&dir, Duration::from_secs(60));
    assert!(path.exists(), "a fresh download stays");
    std::thread::sleep(Duration::from_millis(20));
    sweep_media(&dir, Duration::ZERO);
    assert!(!path.exists() && dir.exists(), "an old one goes, the folder of folders stays");
    // Signed out meanwhile: the download writes nothing.
    assert!(save_media(&dir, media_generation().wrapping_add(1 << 40), "$event:x", "photo.jpg", b"jpeg").is_err());
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn servers_are_read_from_what_was_typed() {
    assert_eq!(server_from_input("matrix.org"), Ok("matrix.org".into()));
    assert_eq!(server_from_input("  matrix.org \n"), Ok("matrix.org".into()));
    assert_eq!(server_from_input("https://x.y"), Ok("https://x.y".into()));
    assert_eq!(server_from_input("HTTPS://X.Y/"), Ok("HTTPS://X.Y/".into()));
    assert_eq!(server_from_input("@a:b.c"), Ok("b.c".into()));
    assert_eq!(server_from_input(" @alice:example.org:8448 "), Ok("example.org:8448".into()));
    assert_eq!(server_from_input("http://127.0.0.1:8008"), Ok("http://127.0.0.1:8008".into()));
    assert_eq!(server_from_input("http://localhost:8008/"), Ok("http://localhost:8008/".into()));
    assert_eq!(server_from_input("http://[::1]:8008"), Ok("http://[::1]:8008".into()));
    assert_eq!(server_from_input("localhost:8008"), Ok("http://localhost:8008".into()));
    assert_eq!(server_from_input("@a:127.0.0.1:8008"), Ok("http://127.0.0.1:8008".into()));
    for refused in ["http://matrix.org", "http://127.0.0.1.evil.org", "http://localhost.evil.org:80", "http://evil.org/localhost"] {
        assert_eq!(server_from_input(refused), Err("This address is not encrypted. Use https."), "{refused}");
    }
    for empty in ["", "   ", "@alice", "@alice:", "https://"] {
        assert!(server_from_input(empty).is_err(), "{empty:?}");
    }
    assert!(server_from_input("matrix .org").is_err());
    assert!(server_from_input("ftp://matrix.org").is_err());
}

#[test]
fn sessions_without_a_homeserver_are_beeper() {
    let old = r#"{"session":{"user_id":"@a:beeper.com","device_id":"D","access_token":"t"}}"#;
    let saved: SavedSession = serde_json::from_str(old).unwrap();
    assert_eq!(saved.homeserver, None);
    let again = serde_json::to_value(&saved).unwrap();
    assert!(again.get("homeserver").is_none());
}

#[test]
fn archive_rule_matches_beeper() {
    let room = |ts, order, unread, pinned| RoomSummary {
        id: matrix_sdk::ruma::room_id!("!r:example.org").to_owned(),
        name: String::new(),
        preview: None,
        preview_id: None,
        ts,
        network: None,
        parent: None,
        forum: None,
        unread,
        mentions: 0,
        dm: false,
        note: false,
        union: None,
        net_blocked: false,
        peer: None,
        pinned,
        low_priority: false,
        muted: false,
        marked_unread: false,
        archived: false,
        archive_mark: false,
        order,
        dated: true,
        pending: None,
        moved_to: None,
        own_last: false,
        read_by: Vec::new(),
    };
    let done = |updated_ts, at_order| Done { updated_ts, at_order };
    let now = 10_000;
    assert!(!is_done(&done(None, None), &room(100, 0, 0, false), now));
    // Server order: archived until a newer message arrives.
    assert!(is_done(&done(Some(500), Some(7)), &room(100, 7, 0, false), now));
    assert!(!is_done(&done(Some(500), Some(7)), &room(900, 8, 0, false), now));
    // Order unknown on our side: trust the mark.
    assert!(is_done(&done(Some(500), Some(7)), &room(100, 0, 3, false), now));
    // No order in the mark: timestamps, and an unread chat is never done.
    assert!(is_done(&done(Some(500), None), &room(100, 0, 0, false), now));
    assert!(!is_done(&done(Some(500), None), &room(600, 0, 0, false), now));
    assert!(!is_done(&done(Some(500), None), &room(100, 0, 1, false), now));
    assert!(!is_done(&done(Some(20_000), None), &room(100, 0, 0, false), now));
    // Pinned chats stay in the inbox.
    assert!(!is_done(&done(Some(500), Some(7)), &room(100, 7, 0, true), now));
    // An archive mark stays until unarchiving writes `{}`.
    assert!(done(Some(500), None).marked() && done(None, Some(7)).marked());
    assert!(!done(None, None).marked() && !done(Some(0), Some(0)).marked());
}

#[test]
fn file_names_stay_in_their_directory() {
    assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
    assert_eq!(safe_name("holiday photo.png"), "holiday photo.png");
    assert_eq!(safe_name(".."), "file");
    assert_eq!(safe_name("$abc:beeper.com"), "_abc_beeper.com");
}

#[test]
fn notifications_follow_the_push_rules() {
    let msg = |sender: &str, own, notify| {
        let from = matrix_sdk::ruma::user_id!("@a:example.org").to_owned();
        Msg { sender: sender.into(), body: "hello".into(), own, ts: 1, notify, ..Msg::bare("$e".into(), Kind::Message, from) }
    };
    let now = 60_000;
    let said = |items: &[Msg]| notes(items, now).into_iter().map(|n| format!("{}: {}", n.sender, n.text)).collect::<Vec<_>>();
    assert_eq!(said(&[msg("Ann", false, true)]), ["Ann: hello"]);
    // Muted or mentions-only chats, and one's own messages from another device.
    assert!(said(&[msg("Ann", false, false)]).is_empty());
    assert!(said(&[msg("Me", true, true)]).is_empty());
    // Those that qualify, oldest first, past the ones that do not.
    assert_eq!(said(&[msg("Ann", false, true), msg("Me", true, true), msg("Bob", false, true)]), ["Ann: hello", "Bob: hello"]);
    // A burst keeps its last few.
    let burst: Vec<Msg> = (0..10).map(|_| msg("Ann", false, true)).collect();
    assert_eq!(said(&burst).len(), MAX_NOTES);
    // History a bridge brings in later is not news.
    assert!(notes(&[msg("Ann", false, true)], now + 3_600_000).is_empty());
}

#[test]
fn a_notification_holds_only_what_was_not_read() {
    use matrix_sdk::ruma::{event_id, room_id};
    let from = matrix_sdk::ruma::user_id!("@a:example.org").to_owned();
    let msgs: Vec<Msg> = ["$1", "$2", "$3"].map(|id| Msg::bare(id.into(), Kind::Message, from.clone())).into();
    let ids = |part: &[Msg]| part.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    // Read on the phone up to the second, and the third came in the same sync.
    assert_eq!(ids(after_read(&msgs, Some(event_id!("$2")))), ["$3"]);
    assert_eq!(ids(after_read(&msgs, Some(event_id!("$0")))), ["$1", "$2", "$3"], "read further back: all are new");
    assert_eq!(ids(after_read(&msgs, None)).len(), 3);
    let (room, mut marks) = (room_id!("!r:example.org"), ReadMarks::new());
    let (one, two, three) = (Some(event_id!("$1")), Some(event_id!("$2")), Some(event_id!("$3")));
    assert!(!read_moved(&mut marks.clone(), room, one, None), "nothing to compare with: the notification stays");
    assert!(!read_moved(&mut marks.clone(), room, one, one), "a full sync at start repeats the kept receipt");
    assert!(read_moved(&mut marks, room, two, one), "read elsewhere while the app was away");
    assert!(!read_moved(&mut marks, room, two, one), "the same receipt again");
    assert!(read_moved(&mut marks, room, three, one), "read since: the old lines go");
    assert!(!read_moved(&mut marks, room, None, three), "no receipt in this sync");
}

#[test]
fn mentions_are_found_in_the_body() {
    let html = r#"Liquid chc\u{119} <a href="https://matrix.to/#/@facebookgo_1:beeper.local">Adam Nowak</a> i <a href="https://matrix.to/#/%40me%3Abeeper.com?via=beeper.com"><b>Ala &amp; Ola</b></a>, <a href="https://example.org">link</a>"#;
    let linked = linked_users(html);
    assert_eq!(linked, [("@facebookgo_1:beeper.local".to_owned(), "Adam Nowak".to_owned()), ("@me:beeper.com".to_owned(), "Ala & Ola".to_owned())]);

    let body = "Liquid chc\u{119} @Adam Nowak, Adam Nowakowski nie";
    let marked: Vec<&str> = mention_ranges(body, &["Adam Nowak"], false).into_iter().map(|r| &body[r]).collect();
    assert_eq!(marked, ["@Adam Nowak"], "the @ belongs to the mention; a longer word is not one");

    let body = "@wszyscy mail a@b.pl @ @Ann";
    let marked: Vec<&str> = mention_ranges(body, &["Ann"], true).into_iter().map(|r| &body[r]).collect();
    assert_eq!(marked, ["@wszyscy", "@Ann"]);
    assert!(mention_ranges(body, &[], false).is_empty());
}

#[test]
fn unread_mentions_are_counted_among_the_unread() {
    let msg = |own, mentioned| {
        let from = matrix_sdk::ruma::user_id!("@a:example.org").to_owned();
        Msg { sender: "Ann".into(), own, ts: 1, notify: true, mentioned, ..Msg::bare("$e".into(), Kind::Message, from) }
    };
    // Two unread: the mention before them was read already.
    assert_eq!(unread_mentions(0, 2, &[msg(false, true), msg(false, false), msg(false, true)]), 1);
    // More unread than this batch holds: the earlier count stands.
    assert_eq!(unread_mentions(1, 5, &[msg(false, true), msg(true, false)]), 2);
    // Read: nothing left.
    assert_eq!(unread_mentions(3, 0, &[msg(false, true)]), 0);
}

#[test]
fn avatars_become_upright_squares() {
    let encode = |w, h| {
        let mut out = Vec::new();
        image::DynamicImage::new_rgb8(w, h).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    };
    let size = |bytes: &[u8]| {
        let picture = image::load_from_memory(bytes).unwrap();
        (picture.width(), picture.height())
    };
    assert_eq!(size(&square(encode(300, 120))), (96, 96));
    assert_eq!(size(&square(encode(40, 90))), (40, 40));
    let small = encode(64, 64);
    assert_eq!(square(small.clone()), small, "already square: untouched");
    assert_eq!(square(b"not a picture".to_vec()), b"not a picture");
}

#[test]
fn errors_lose_their_urls_and_retries_slow_down() {
    let error = "Message not sent: error sending request for url (https://example.org/_matrix/client/v3/sync?filter=%7B%22a%22%7D&since=s1_2): connection reset";
    assert_eq!(plain(&error), "Message not sent: error sending request: connection reset");
    assert_eq!(plain(&"no address here"), "no address here");
    assert_eq!(plain(&"cut off for url (https://example.org"), "cut off");
    assert_eq!(told(error), "Message not sent: No connection to the server");
    assert_eq!(told("error sending request: client error (Connect): tcp connect error: Connection refused (os error 111)"), "No connection to the server");
    assert_eq!(told("Could not load messages: M_FORBIDDEN"), "Could not load messages: M_FORBIDDEN");
    let waits: Vec<u64> = (1..=7).map(|failed| retry_wait(failed).as_secs()).collect();
    assert_eq!(waits, [5, 10, 20, 40, 60, 60, 60]);
}

#[test]
fn a_quote_says_what_its_message_holds() {
    let from = OwnedUserId::try_from("@bob:localhost").unwrap();
    let mut m = Msg::bare("$a".to_owned(), Kind::Message, from);
    (m.sender, m.body, m.own) = ("Bob".to_owned(), "Who drives?".to_owned(), true);
    let q = m.quote();
    assert_eq!((q.id.as_str(), q.state, q.sender.as_str(), q.own, q.text.as_str()), ("$a", QuoteState::Ready, "Bob", true, "Who drives?"));
    assert!(!q.deleted && !q.poll && !q.place && q.media.is_none());
    m.place = Place::parse("geo:52.52008,13.40495", "Cabin");
    assert!(m.place.is_some());
    let q = m.quote();
    assert!(q.place);
    assert_eq!(q.text, "Cabin");
    (m.body, m.deleted, m.place) = (deleted().to_owned(), true, None);
    assert!(m.quote().deleted);
    let unknown = Quote::unknown("$b".to_owned(), QuoteState::Loading);
    assert_eq!((unknown.state, unknown.sender.as_str()), (QuoteState::Loading, ""));
}

#[test]
fn link_previews_are_read_from_the_message() {
    let content = serde_json::json!({
        "body": "look https://www.example.org/a?b=1",
        "com.beeper.linkpreviews": [
            { "matched_url": "javascript:alert(1)", "og:title": "Not a web address" },
            {
                "matched_url": "https://www.example.org/a?b=1",
                "og:title": "  A title  ",
                "og:description": "About it",
                "og:image": "mxc://example.org/abc",
                "og:image:width": "1200",
                "og:image:height": 630,
            },
        ],
    });
    let link = link_preview(&content).expect("the second preview is usable");
    assert_eq!((link.url.as_str(), link.title.as_str(), link.description.as_str()), ("https://www.example.org/a?b=1", "A title", "About it"));
    assert_eq!(link.site, "example.org", "the host stands in for a missing site name");
    assert_eq!((link.color, link.video), (None, false));
    let image = link.image.expect("a picture");
    assert_eq!((image.dims, image.looped), (Some((1200, 630)), false));
    let moving = serde_json::json!({ "com.beeper.linkpreviews": [{
        "matched_url": "https://v.example", "og:title": "Clip", "og:type": "video.other", "unisend:theme_color": "#FF0000",
        "og:image": "mxc://example.org/gif", "og:image:type": "image/gif",
    }] });
    let link = link_preview(&moving).unwrap();
    assert_eq!((link.color, link.video, link.image.unwrap().looped), (Some(0xff0000), true, true));
    let odd = serde_json::json!({ "com.beeper.linkpreviews": [{ "matched_url": "https://x.example", "og:title": "X", "unisend:theme_color": "red; x" }] });
    assert_eq!(link_preview(&odd).unwrap().color, None);

    assert!(link_preview(&serde_json::json!({ "body": "no previews" })).is_none());
    let bare = serde_json::json!({ "com.beeper.linkpreviews": [{ "matched_url": "https://example.org" }] });
    assert!(link_preview(&bare).is_none(), "nothing to show");
    let long = serde_json::json!({ "com.beeper.linkpreviews": [{ "matched_url": "https://example.org", "og:title": "x".repeat(5000) }] });
    assert_eq!(link_preview(&long).unwrap().title.len(), LINK_TEXT_MAX);
}

#[test]
fn timeline_changes_keep_the_rows_and_tell_the_list() {
    let row = |id: &str| Msg::bare(id.into(), Kind::Message, matrix_sdk::ruma::user_id!("@a:example.org").to_owned());
    let ids = |rows: &[Msg]| rows.iter().map(|m| m.id.clone()).collect::<Vec<_>>().join("");
    let mut rows = Vec::new();
    assert_eq!(apply(&mut rows, Diff::Reset { values: [row("b"), row("c")].into_iter().collect() }), None);
    assert_eq!(apply(&mut rows, Diff::PushFront { value: row("a") }), Some((0..0, 1)));
    assert_eq!(apply(&mut rows, Diff::PushBack { value: row("e") }), Some((3..3, 1)));
    assert_eq!(apply(&mut rows, Diff::Insert { index: 3, value: row("d") }), Some((3..3, 1)));
    assert_eq!(apply(&mut rows, Diff::Set { index: 1, value: row("B") }), Some((1..2, 1)));
    assert_eq!(apply(&mut rows, Diff::Append { values: [row("f"), row("g")].into_iter().collect() }), Some((5..5, 2)));
    assert_eq!(ids(&rows), "aBcdefg");
    assert_eq!(apply(&mut rows, Diff::Remove { index: 2 }), Some((2..3, 0)));
    assert_eq!(apply(&mut rows, Diff::PopFront), Some((0..1, 0)));
    assert_eq!(apply(&mut rows, Diff::PopBack), Some((4..5, 0)));
    assert_eq!(apply(&mut rows, Diff::Truncate { length: 3 }), Some((3..4, 0)));
    assert_eq!(ids(&rows), "Bde");
    // A change that does not fit the rows asks for a redraw instead of panicking.
    assert_eq!(apply(&mut rows, Diff::Set { index: 9, value: row("x") }), None);
    assert_eq!(apply(&mut rows, Diff::Remove { index: 3 }), None);
    assert_eq!(ids(&rows), "Bde");
    assert_eq!(apply(&mut rows, Diff::Clear), None);
    assert!(rows.is_empty() && apply(&mut rows, Diff::PopBack).is_none());
}

/// A hop to a local homeserver that holds every chunk a client sends for `delay`, so that each
/// request costs about one round trip of a phone's connection.
fn slow_hop(homeserver: &str, delay: Duration) -> String {
    use std::io::{Read as _, Write as _};
    use std::net::{Shutdown, TcpListener, TcpStream};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = homeserver.trim_start_matches("http://").to_owned();
    std::thread::spawn(move || {
        for inbound in listener.incoming().flatten() {
            let Ok(outbound) = TcpStream::connect(&upstream) else { continue };
            let (mut from_client, mut to_server) = (inbound.try_clone().unwrap(), outbound.try_clone().unwrap());
            std::thread::spawn(move || {
                let mut buf = vec![0; 64 * 1024];
                while let Ok(n @ 1..) = from_client.read(&mut buf) {
                    std::thread::sleep(delay);
                    if to_server.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = to_server.shutdown(Shutdown::Write);
            });
            let (mut from_server, mut to_client) = (outbound, inbound);
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from_server, &mut to_client);
                let _ = to_client.shutdown(Shutdown::Write);
            });
        }
    });
    format!("http://{addr}")
}

/// On a phone's connection every request takes a while: what the open conversation looks up for
/// the rows it has (the messages that replies quote, room keys) must not hold back the next rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn rows_arrive_while_quoted_messages_are_looked_up() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-slow-{tag}"));
    const REPLIES: usize = 30;
    let rtt = Duration::from_millis(200);

    let (mut alice, mut seat) = state(root.join("alice"), &slow_hop(&hs, rtt));
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();

    // Old messages, then replies to each of them: a chat opened at its end quotes messages it has
    // not loaded.
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![alice.client().unwrap().user_id().unwrap().to_owned()];
    let room = bob.create_room(req).await.unwrap();
    let room_id = room.room_id().to_owned();
    let mut old = Vec::new();
    for i in 0..REPLIES {
        old.push(room.send(RoomMessageEventContent::text_plain(format!("old {i}"))).await.unwrap().response.event_id);
    }
    for i in 0..40 {
        room.send(RoomMessageEventContent::text_plain(format!("between {i}"))).await.unwrap();
    }
    for (i, quoted) in old.into_iter().enumerate() {
        let mut reply = RoomMessageEventContent::text_plain(format!("reply {i}"));
        reply.relates_to = Some(matrix_sdk::ruma::events::room::message::Relation::Reply(matrix_sdk::ruma::events::relation::Reply::new(
            matrix_sdk::ruma::events::relation::InReplyTo::new(quoted),
        )));
        room.send(reply).await.unwrap();
    }
    alice.client().unwrap().join_room_by_id(&room_id).await.unwrap();
    wait_for(&mut seat, "the chat in the list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id).then_some(()),
        _ => None,
    })
    .await;

    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    until(&mut seat, "the first rows", |rows| bodies(rows).iter().any(|b| b.starts_with("reply"))).await;
    let sent = tokio::time::Instant::now();
    room.send(RoomMessageEventContent::text_plain("fresh")).await.unwrap();
    until(&mut seat, "the new message", |rows| bodies(rows).iter().any(|b| b == "fresh")).await;
    let late = sent.elapsed();
    let replies = bodies(&seat.rows).iter().filter(|b| b.starts_with("reply")).count();
    eprintln!("new message on screen after {late:?}, with {replies} replies on screen");
    // A sync answer is a round trip or two; one lookup per quoted message is thirty. The margin is
    // for a homeserver busy with the other tests running alongside.
    assert!(late < rtt * 8, "the new message took {late:?}");
}

/// The SDK empties its store of events when it upgrades it, and builds before the timeline kept
/// none: a chat with nothing new since then must not wait for a sync that never mentions it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_chat_opens_at_once_after_the_store_lost_its_events() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-emptied-{tag}"));

    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![alice.client().unwrap().user_id().unwrap().to_owned()];
    let room = bob.create_room(req).await.unwrap();
    let room_id = room.room_id().to_owned();
    for i in 0..5 {
        room.send(RoomMessageEventContent::text_plain(format!("hello {i}"))).await.unwrap();
    }
    alice.client().unwrap().join_room_by_id(&room_id).await.unwrap();
    wait_for(&mut seat, "the chat in the list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id && s.preview.is_some()).then_some(()),
        _ => None,
    })
    .await;

    // The app stops, and comes back to a store without events.
    for task in alice.tasks.drain(..) {
        task.abort();
    }
    drop((alice, seat));
    for file in std::fs::read_dir(root.join("alice/store")).unwrap().flatten() {
        if file.file_name().to_string_lossy().starts_with("matrix-sdk-event-cache") {
            std::fs::remove_file(file.path()).unwrap();
        }
    }
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    assert!(alice.restore().await.unwrap());
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;

    let opened = tokio::time::Instant::now();
    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    until(&mut seat, "the messages", |rows| bodies(rows).iter().any(|b| b == "hello 4")).await;
    let took = opened.elapsed();
    eprintln!("messages on screen after {took:?}");
    // The SDK waits up to 3 s for a sync to tell it where the chat's history starts.
    assert!(took < Duration::from_secs(2), "the messages took {took:?}");
}

/// Mostly a measurement: times a long encrypted group read on a new device whose keys are only in
/// the backup, and checks that no quote stays locked. SLOW_N messages (with replies and pictures)
/// from two people, read through a hop of SLOW_RTT_MS; SLOW_PREVIEWS chat-list previews asked for
/// just before the thumbnails. The seed is kept in the temporary directory for the next run.
/// Run: SLOW_N=2000 ... cargo test --lib long_history_timings -- --include-ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measurement, needs a local homeserver with JWT login"]
async fn long_history_timings() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let n: usize = std::env::var("SLOW_N").ok().and_then(|v| v.parse().ok()).unwrap_or(2000);
    let rtt = Duration::from_millis(std::env::var("SLOW_RTT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(150));
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-slowload-{tag}"));
    // The seed takes minutes: kept for the next run, with the account and its recovery key.
    let saved = std::env::temp_dir().join(format!("slowload-seed-{n}.json"));
    let (alice_name, room_id, key): (String, OwnedRoomId, String) = match std::fs::read(&saved) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap(),
        Err(_) => {
            let seeded = slowload_seed(&hs, &secret, n, &root, &tag).await;
            std::fs::write(&saved, serde_json::to_vec(&seeded).unwrap()).unwrap();
            seeded
        }
    };
    measure_slowload(&hs, &secret, rtt, &root, &alice_name, &room_id, key).await;
    let _ = std::fs::remove_dir_all(&root);
}

async fn slowload_seed(hs: &str, secret: &str, n: usize, root: &Path, tag: &str) -> (String, OwnedRoomId, String) {
    let alice_name = format!("alice{tag}");
    let seeding = std::time::Instant::now();
    let login = |name: String| async move {
        let c = Client::builder().homeserver_url(hs).sqlite_store(root.join(&name), None).build().await.unwrap();
        let mut data = JsonObject::new();
        data.insert("token".into(), jwt(secret, &name).into());
        c.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
        c.sync_once(SyncSettings::default()).await.unwrap();
        c
    };
    // Alice's first device stays in sync, so that every room key reaches it and its backup.
    let alice_client = login(alice_name.clone()).await;
    let syncing = tokio::spawn({
        let c = alice_client.clone();
        async move { c.sync(SyncSettings::default()).await }
    });
    alice_client.encryption().bootstrap_cross_signing_if_needed(None).await.unwrap();
    let key = alice_client.encryption().recovery().enable().await.unwrap();
    let mut people = Vec::new();
    for name in ["bob", "carol"] {
        people.push(login(format!("{name}{tag}")).await);
    }
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.name = Some("Long history".into());
    req.invite = people.iter().map(|c| c.user_id().unwrap().to_owned()).collect();
    let group = alice_client.create_room(req).await.unwrap();
    group.enable_encryption().await.unwrap();
    let room_id = group.room_id().to_owned();
    let photo = root_photo(root);
    let senders = people.iter().enumerate().map(|(who, c)| {
        let (c, room_id, photo) = (c.clone(), room_id.clone(), photo.clone());
        async move {
            c.sync_once(SyncSettings::default()).await.unwrap();
            c.join_room_by_id(&room_id).await.unwrap();
            c.sync_once(SyncSettings::default()).await.unwrap();
            let room = c.get_room(&room_id).unwrap();
            let mut sent: Vec<OwnedEventId> = Vec::new();
            for i in 0..n / 2 {
                if i % 50 == 25 {
                    attach(&room, &photo, None, "", false).await.unwrap();
                    continue;
                }
                let mut msg = RoomMessageEventContent::text_plain(format!("m{who}-{i}"));
                if i % 10 == 5 && sent.len() > 30 {
                    let quoted = sent[sent.len() - 30].clone();
                    msg.relates_to = Some(matrix_sdk::ruma::events::room::message::Relation::Reply(matrix_sdk::ruma::events::relation::Reply::new(
                        matrix_sdk::ruma::events::relation::InReplyTo::new(quoted),
                    )));
                }
                sent.push(room.send(msg).await.unwrap().response.event_id);
            }
            sent.pop().unwrap()
        }
    });
    let lasts = futures_util::future::join_all(senders).await;
    // Alice's first device reads the last message: by then every room key has reached it.
    let alice_room = alice_client.get_room(&room_id).unwrap();
    for last in lasts {
        let mut tries = 0;
        while alice_room.event(&last, None).await.unwrap().kind.is_utd() {
            tries += 1;
            assert!(tries < 300, "device 1 never read {last}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    eprintln!("timing: device 1 read the last messages after {:?}", seeding.elapsed());
    tokio::time::timeout(Duration::from_secs(300), alice_client.encryption().backups().wait_for_steady_state()).await.unwrap().unwrap();
    syncing.abort();
    eprintln!("timing: seeded {n} messages in {:?}", seeding.elapsed());
    (alice_name, room_id, key)
}

async fn measure_slowload(hs: &str, secret: &str, rtt: Duration, root: &Path, alice_name: &str, room_id: &OwnedRoomId, key: String) {
    let room_id = room_id.clone();
    // A new device, as after a reinstall, through a phone-like connection.
    let start = std::time::Instant::now();
    let at = |what: &str| eprintln!("timing: {:>8.2}s {what}", start.elapsed().as_secs_f64());
    let (mut alice2, mut seat) = state(root.join("alice2"), &slow_hop(hs, rtt));
    alice2.login_jwt(jwt(secret, alice_name)).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    at("ready");
    wait_for(&mut seat, "room in list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id).then_some(()),
        _ => None,
    })
    .await;
    at("room in list");
    alice2.handle(Cmd::Recover(key)).await.unwrap();
    wait_for(&mut seat, "NeedRecovery(false)", |e| matches!(e, Ev::NeedRecovery(false)).then_some(())).await;
    at("recovered");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    let opened = std::time::Instant::now();
    let since = |t: std::time::Instant| format!("{:.2}s", t.elapsed().as_secs_f64());
    alice2.handle(Cmd::Open(room_id.clone())).await.unwrap();
    let (mut first, mut readable, mut most_locked) = (None, None, 0);
    let messages = |rows: &[Msg]| rows.iter().filter(|m| m.kind == Kind::Message).count();
    let locked = |rows: &[Msg]| bodies(rows).iter().filter(|b| undecrypted(b)).count();
    while readable.is_none() {
        let ev = seat.next("the first page readable", deadline).await;
        let (m, l) = (messages(&seat.rows), locked(&seat.rows));
        most_locked = most_locked.max(l);
        if first.is_none() && m > 0 {
            first = Some(since(opened));
            eprintln!("timing: open: first rows after {} ({m} messages, {l} locked)", first.as_ref().unwrap());
        }
        if m >= MIN_ITEMS && l == 0 && matches!(ev, None | Some(Ev::Paged { .. })) {
            readable = Some(since(opened));
        }
    }
    eprintln!("timing: open: {} messages readable after {} (at most {most_locked} locked)", messages(&seat.rows), readable.unwrap());

    let scrolled = std::time::Instant::now();
    let target = messages(&seat.rows) + 200;
    let (mut loaded, mut most_locked) = (None, 0);
    alice2.handle(Cmd::LoadOlder).await.unwrap();
    loop {
        let ev = seat.next("200 older messages readable", deadline).await;
        let (m, l) = (messages(&seat.rows), locked(&seat.rows));
        most_locked = most_locked.max(l);
        if let Some(Ev::Paged { more, .. }) = ev {
            if m < target && more {
                alice2.handle(Cmd::LoadOlder).await.unwrap();
            } else if loaded.is_none() {
                loaded = Some(since(scrolled));
            }
        }
        if loaded.is_some() && l == 0 {
            break;
        }
    }
    eprintln!("timing: scroll: {} messages loaded after {}, readable after {} (at most {most_locked} locked)", messages(&seat.rows), loaded.unwrap(), since(scrolled));

    // Replies whose quoted message was looked up before its key came.
    let quoted = std::time::Instant::now();
    let locked_quotes = |rows: &[Msg]| rows.iter().filter(|m| m.reply.as_ref().is_some_and(|q| undecrypted(&q.text))).count();
    eprintln!("timing: quotes: {} locked of {}", locked_quotes(&seat.rows), seat.rows.iter().filter(|m| m.reply.is_some()).count());
    let quotes_by = tokio::time::Instant::now() + Duration::from_secs(60);
    while locked_quotes(&seat.rows) > 0 && tokio::time::timeout_at(quotes_by, seat.next("quotes", quotes_by + Duration::from_secs(1))).await.is_ok() {}
    eprintln!("timing: quotes: {} still locked after {}", locked_quotes(&seat.rows), since(quoted));
    assert_eq!(locked_quotes(&seat.rows), 0, "quotes stayed locked though their keys are in the backup");

    let pictures: Vec<_> = seat.rows.iter().filter_map(|m| m.media.clone().map(|media| (m.id.clone(), media))).collect();
    let thumbs = std::time::Instant::now();
    let mut left: std::collections::HashSet<String> = pictures.iter().map(|(id, _)| id.clone()).collect();
    let count = left.len();
    // The chat list asked for previews just before, as it does for every row it shows locked.
    let previews: usize = std::env::var("SLOW_PREVIEWS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    alice2.handle(Cmd::Previews(vec![room_id.clone(); previews])).await.unwrap();
    alice2.handle(Cmd::Thumbs(pictures)).await.unwrap();
    while !left.is_empty() {
        if let Some(Ev::Thumb(id, _)) = seat.next("thumbnails", deadline).await {
            left.remove(&id);
        }
    }
    eprintln!("timing: thumbs: {count} after {}", since(thumbs));
    at("done");
}

/// Keys that reach the backup only after the chat was opened: the sender did not know the new
/// device yet, and the user's other device backs the keys up a while later. The open chat reads
/// them without being opened again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn keys_backed_up_late_unlock_the_open_chat() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-latekey-{tag}"));
    let login = |name: String| {
        let (hs, secret, root) = (hs.clone(), secret.clone(), root.clone());
        async move {
            let c = Client::builder().homeserver_url(&hs).sqlite_store(root.join(&name), None).build().await.unwrap();
            let mut data = JsonObject::new();
            data.insert("token".into(), jwt(&secret, &name).into());
            c.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
            c.sync_once(SyncSettings::default()).await.unwrap();
            c
        }
    };
    let alice_name = format!("alice{tag}");
    let alice1 = login(alice_name.clone()).await;
    alice1.encryption().bootstrap_cross_signing_if_needed(None).await.unwrap();
    let key = alice1.encryption().recovery().enable().await.unwrap();
    let bob = login(format!("bob{tag}")).await;
    let room = alice1.create_dm(bob.user_id().unwrap()).await.unwrap();
    let room_id = room.room_id().to_owned();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(&room_id).await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let bob_room = bob.get_room(&room_id).unwrap();
    bob_room.send(RoomMessageEventContent::text_plain("before")).await.unwrap();

    // The new device signs in and unlocks the backup; Bob has not synced since, so he does not know it.
    let (mut alice2, mut seat) = state(root.join("alice2"), &hs);
    alice2.login_jwt(jwt(&secret, &alice_name)).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    alice2.handle(Cmd::Recover(key)).await.unwrap();
    wait_for(&mut seat, "NeedRecovery(false)", |e| matches!(e, Ev::NeedRecovery(false)).then_some(())).await;
    bob_room.discard_room_key().await.unwrap();
    for i in 0..5 {
        bob_room.send(RoomMessageEventContent::text_plain(format!("late {i}"))).await.unwrap();
    }
    alice2.handle(Cmd::Open(room_id.clone())).await.unwrap();
    let late = |rows: &[Msg]| bodies(rows).iter().filter(|b| b.starts_with("late")).count();
    until(&mut seat, "the locked messages", |rows| bodies(rows).iter().filter(|b| undecrypted(b)).count() >= 5).await;
    // The first backup lookups find nothing.
    let settle = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::timeout_at(settle, seat.next("settle", settle + Duration::from_secs(1))).await.is_ok() {}
    assert_eq!(late(&seat.rows), 0, "{:?}", bodies(&seat.rows));

    // The other device syncs, gets the keys and backs them up.
    alice1.sync_once(SyncSettings::default()).await.unwrap();
    alice1.encryption().backups().wait_for_steady_state().await.unwrap();
    let uploaded = std::time::Instant::now();
    let deadline = tokio::time::Instant::now() + timeline::KEY_RETRY_FIRST * 2;
    while late(&seat.rows) < 5 && tokio::time::timeout_at(deadline, seat.next("late keys", deadline + Duration::from_secs(1))).await.is_ok() {}
    eprintln!("late keys read {:?} after the upload", uploaded.elapsed());
    assert_eq!(late(&seat.rows), 5, "{:?}", bodies(&seat.rows));
    let _ = std::fs::remove_dir_all(&root);
}

/// A note to self made from the New chat screen opens as a note at once: no "You created the
/// group" line, which a chat opened before its marker synced would show.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_new_note_to_self_opens_as_a_note() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-note-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    alice.handle(Cmd::People(rooms::Ask::Note)).await.unwrap();
    let rooms::Answer::Ready(note) = people_answer(&mut seat, "the note", 30).await else { panic!("no note") };
    assert!(is_note(&alice.client().unwrap().get_room(&note).unwrap()).await, "the marker is known when the note opens");
    alice.handle(Cmd::Open(note)).await.unwrap();
    let far = tokio::time::Instant::now() + Duration::from_secs(60);
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            seat.next("rows", far).await;
        }
    })
    .await;
    let lines: Vec<_> = seat.rows.iter().map(|m| m.body.clone()).collect();
    assert!(!lines.iter().any(|b| b.contains("created")), "{lines:?}");
}

/// Answers of the New chat screen and of leaving, as the UI sees them.
async fn people_answer(seat: &mut Seat, what: &str, secs: u64) -> rooms::Answer {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(Ev::People(answer)) = seat.next(what, deadline).await {
            return answer;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn chats_are_started_reused_grouped_left_and_deleted() {
    use rooms::{Answer, Ask, Target};
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-rooms-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    let bob_id = bob.user_id().unwrap().to_string();
    let in_list = |id: OwnedRoomId| move |e: Ev| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == id).then_some(()),
        _ => None,
    };

    // A direct chat by MXID, then the same one again.
    alice.handle(Cmd::People(Ask::Start { target: Target::Matrix, who: bob_id.clone() })).await.unwrap();
    let Answer::Ready(dm) = people_answer(&mut seat, "the DM", 30).await else { panic!("no DM") };
    wait_for(&mut seat, "the DM in the list", in_list(dm.clone())).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while alice.client().unwrap().get_dm_room(bob.user_id().unwrap()).is_none() {
        assert!(tokio::time::Instant::now() < deadline, "m.direct never synced");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    // Synapse's directory lists only people who share a room with the searcher, once they joined.
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(&dm).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        alice.handle(Cmd::People(Ask::Find { target: Target::Matrix, query: format!("bob{tag}") })).await.unwrap();
        let Answer::People { people, .. } = people_answer(&mut seat, "directory", 30).await else { panic!("no search answer") };
        if people.iter().any(|p| p.id == bob_id) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "bob not found: {people:?}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    alice.handle(Cmd::People(Ask::Start { target: Target::Matrix, who: bob_id.clone() })).await.unwrap();
    let Answer::Ready(again) = people_answer(&mut seat, "the DM again", 30).await else { panic!("no DM") };
    assert_eq!(again, dm, "the existing DM is reused");

    // A group with a name and Bob invited.
    alice.handle(Cmd::People(Ask::Group { target: Target::Matrix, kind: String::new(), name: "Rooms test".into(), people: vec![bob_id.clone()] })).await.unwrap();
    let Answer::Ready(group) = people_answer(&mut seat, "the group", 30).await else { panic!("no group") };
    wait_for(&mut seat, "the group in the list", in_list(group.clone())).await;
    let room = alice.client().unwrap().get_room(&group).unwrap();
    assert_eq!(room.name().as_deref(), Some("Rooms test"));
    let invited = room.members(RoomMemberships::INVITE).await.unwrap();
    assert!(invited.iter().any(|m| m.user_id() == bob.user_id().unwrap()));

    // Leaving: gone from the list at once, left and forgotten on the server.
    alice.handle(Cmd::People(Ask::LeaveOptions(group.clone()))).await.unwrap();
    assert!(matches!(people_answer(&mut seat, "leave options", 10).await, Answer::LeaveOptions { delete: false, .. }));
    alice.handle(Cmd::People(Ask::Leave { room: group.clone(), delete: false })).await.unwrap();
    wait_for(&mut seat, "the group gone", |e| matches!(e, Ev::RoomGone(id) if id == group).then_some(())).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while rooms::leaving(&group) {
        assert!(tokio::time::Instant::now() < deadline, "the leave never finished");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let joined = alice.client().unwrap().send(joined_rooms::v3::Request::new()).await.unwrap().joined_rooms;
    assert!(!joined.contains(&group) && joined.contains(&dm));
    assert!(!alice.rooms.lock().unwrap().contains_key(&group));

    // A chat whose bridge says it deletes chats: the event goes out, the user leaves when no
    // bridge deletes the room. Here the user sets the bridge's state event themselves.
    let dm_room = alice.client().unwrap().get_room(&dm).unwrap();
    dm_room.send_state_event_raw("com.beeper.room_features", "test", serde_json::json!({ "delete_chat": true })).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        alice.handle(Cmd::People(Ask::LeaveOptions(dm.clone()))).await.unwrap();
        if matches!(people_answer(&mut seat, "leave options", 10).await, Answer::LeaveOptions { delete: true, .. }) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "room features never synced");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    alice.handle(Cmd::People(Ask::Leave { room: dm.clone(), delete: true })).await.unwrap();
    wait_for(&mut seat, "the DM gone", |e| matches!(e, Ev::RoomGone(id) if id == dm).then_some(())).await;
    assert!(rooms::leaving(&dm), "kept out of the list while the bridge has its time");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    while rooms::leaving(&dm) {
        assert!(tokio::time::Instant::now() < deadline, "never left after the delete");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let joined = alice.client().unwrap().send(joined_rooms::v3::Request::new()).await.unwrap().joined_rooms;
    assert!(!joined.contains(&dm));
    // The delete event reached the room, where a bridge reads it; Bob sees it, decrypted when his
    // device got the key.
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let messages = bob.get_room(&dm).unwrap().messages(MessagesOptions::backward()).await.unwrap();
    let types: Vec<String> = messages.chunk.iter().filter_map(|e| e.raw().get_field::<String>("type").ok().flatten()).collect();
    eprintln!("event types Bob sees: {types:?}");
    assert!(types.iter().any(|t| t == "com.beeper.delete_chat" || t == "m.room.encrypted"), "{types:?}");

    // Bob leaves too, so the server keeps nothing of this test in anyone's list.
    for id in [&dm, &group] {
        if let Some(r) = bob.get_room(id) {
            let _ = r.leave().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, and static.klipy.com"]
async fn a_gif_arrives_as_a_marked_mp4_in_an_encrypted_chat() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-gif-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let room = alice.client().unwrap().create_dm(bob.user_id().unwrap()).await.unwrap();
    assert!(room.latest_encryption_state().await.unwrap().is_encrypted());
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(room.room_id()).await.unwrap();

    let gif = gifs::parse(include_bytes!("klipy-trending.json")).unwrap().gifs.remove(0);
    gifs::send(&alice.http, &room, &gif, "", None, None).await.unwrap();

    let mut content = None;
    for _ in 0..20 {
        bob.sync_once(SyncSettings::default().timeout(Duration::from_secs(1))).await.unwrap();
        let messages = bob.get_room(room.room_id()).unwrap().messages(MessagesOptions::backward()).await.unwrap();
        content = messages.chunk.iter().find_map(|e| {
            let c: serde_json::Value = e.raw().get_field("content").ok()??;
            (c["msgtype"] == "m.video").then_some(c)
        });
        if content.is_some() {
            break;
        }
    }
    let content = content.expect("the GIF reached bob decrypted");
    let info = &content["info"];
    assert_eq!((info["mimetype"].as_str(), info["fi.mau.gif"].as_bool(), info["fi.mau.loop"].as_bool()), (Some("video/mp4"), Some(true), Some(true)));
    assert!(content["file"]["url"].as_str().is_some_and(|u| u.starts_with("mxc://")), "encrypted upload: {content}");
    assert!(info["thumbnail_file"]["url"].as_str().is_some(), "encrypted thumbnail: {content}");
    let file: EncryptedFile = serde_json::from_value(content["file"].clone()).unwrap();
    let request = MediaRequestParameters { source: MediaSource::Encrypted(Box::new(file)), format: MediaFormat::File };
    let mp4 = bob.media().get_media_content(&request, false).await.unwrap();
    assert_eq!(&mp4[4..8], b"ftyp", "the file is an MP4");
    assert_eq!(info["size"].as_u64(), Some(mp4.len() as u64));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn members_are_listed_and_a_picked_one_is_mentioned() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-test-mention-{tag}"));
    let (alice_name, bob_name) = (format!("alice{tag}"), format!("bob{tag}"));
    let (mut alice, mut alice_rx) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &alice_name)).await.unwrap();
    wait_for(&mut alice_rx, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;

    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &bob_name).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let bob_id = bob.user_id().unwrap().to_owned();
    bob.account().set_display_name(Some("Bob Builder")).await.unwrap();

    let room = alice.client().unwrap().create_dm(&bob_id).await.unwrap();
    let room_id = room.room_id().to_owned();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(&room_id).await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();

    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    let mut list = Vec::new();
    for _ in 0..30 {
        alice.handle(Cmd::Members(room_id.clone())).await.unwrap();
        list = wait_for(&mut alice_rx, "members", |e| match e {
            Ev::Members { room, list } if room == room_id => Some(list),
            _ => None,
        })
        .await;
        if list.iter().any(|(user, name)| user == &bob_id && name == "Bob Builder") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(list, [(bob_id.clone(), "Bob Builder".to_owned())], "the list is everyone but the user");

    let body = "**hey** @Bob Builder, see `@Bob Builder`".to_owned();
    let mentions = vec![("Bob Builder".to_owned(), bob_id.clone())];
    alice.handle(Cmd::Send { room: room_id.clone(), body, reply_to: None, edit: None, mentions, preview: None }).await.unwrap();
    until(&mut alice_rx, "the sent message as an event", |rows| {
        rows.iter().any(|m| m.own && m.id.starts_with('$') && m.rich.is_some() && !m.mentioned && !m.mentions.is_empty())
    })
    .await;

    let bob_room = bob.get_room(&room_id).unwrap();
    let mut seen = None;
    for _ in 0..20 {
        let resp = bob.sync_once(SyncSettings::default().timeout(Duration::from_secs(2))).await.unwrap();
        if let Some(update) = resp.rooms.joined.get(&room_id) {
            seen = to_msgs(&bob_room, &update.timeline.events).await.0.into_iter().find(|m| m.kind == Kind::Message && m.rich.is_some());
        }
        if seen.is_some() {
            break;
        }
    }
    let seen = seen.expect("bob never saw the message");
    assert_eq!(seen.body, "hey Bob Builder, see @Bob Builder", "the pill's text is the bare name; code keeps the @");
    assert!(seen.mentioned, "m.mentions names bob");
    let named: Vec<&str> = seen.to_me.iter().map(|r| &seen.body[r.clone()]).collect();
    assert_eq!(named[0], "Bob Builder");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_forward_reuses_the_file_and_drops_the_reply() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-forward-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let client = alice.client().unwrap().clone();
    let new_room = |encrypted: bool| {
        let client = client.clone();
        async move {
            let room = client.create_room(matrix_sdk::ruma::api::client::room::create_room::v3::Request::new()).await.unwrap();
            if encrypted {
                room.enable_encryption().await.unwrap();
            }
            room.room_id().to_owned()
        }
    };
    let (source, plain, secret_room) = (new_room(true).await, new_room(false).await, new_room(true).await);

    // In an encrypted chat: a picture, a reply to it, and an edit of the reply.
    alice.handle(Cmd::Open(source.clone())).await.unwrap();
    let picture = root.join("cat.png");
    image::RgbImage::from_fn(640, 480, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 40])).save(&picture).unwrap();
    alice.handle(Cmd::Attach { room: source.clone(), path: picture, reply_to: None }).await.unwrap();
    until(&mut seat, "the picture", |rows| rows.iter().any(|m| m.media.is_some() && m.id.starts_with('$'))).await;
    let (photo_id, photo) = seat.rows.iter().find_map(|m| m.media.clone().map(|media| (m.id.clone(), media))).unwrap();
    assert!(matches!(photo.source, MediaSource::Encrypted(_)));
    alice.handle(Cmd::Send { room: source.clone(), body: "look".into(), reply_to: Some(photo_id.clone()), edit: None, mentions: Vec::new(), preview: None }).await.unwrap();
    until(&mut seat, "the reply", |rows| rows.iter().any(|m| m.body == "look" && m.id.starts_with('$'))).await;
    let reply_id = seat.rows.iter().find(|m| m.body == "look").unwrap().id.clone();
    alice.handle(Cmd::Send { room: source.clone(), body: "look at this".into(), reply_to: None, edit: Some(reply_id.clone()), mentions: Vec::new(), preview: None }).await.unwrap();
    until(&mut seat, "the edit", |rows| rows.iter().any(|m| m.id == reply_id && m.body == "look at this")).await;

    alice.handle(Cmd::Forward { room: source.clone(), targets: vec![photo_id.clone(), reply_id.clone()], to: vec![plain.clone(), secret_room.clone()] }).await.unwrap();
    wait_for(&mut seat, "the forward", |e| matches!(e, Ev::Forwarded(2)).then_some(())).await;

    for target in [plain, secret_room] {
        alice.handle(Cmd::Open(target.clone())).await.unwrap();
        seat.rows.clear();
        let landed = |rows: &[Msg]| rows.iter().any(|m| m.media.is_some() && m.id.starts_with('$')) && rows.iter().any(|m| m.body == "look at this" && m.id.starts_with('$'));
        until(&mut seat, "the forwarded messages", landed).await;
        let copy = seat.rows.iter().find(|m| m.media.is_some()).unwrap();
        // The same file, key included: nothing was uploaded again.
        assert_eq!(serde_json::to_value(&copy.media.as_ref().unwrap().source).unwrap(), serde_json::to_value(&photo.source).unwrap());
        let text = seat.rows.iter().find(|m| m.body == "look at this").unwrap();
        assert!(text.reply.is_none() && !text.edited, "{target}: the reply and the edit stay behind");
        let (copy_id, media) = (copy.id.clone(), copy.media.clone().unwrap());
        alice.handle(Cmd::Thumbs(vec![(copy_id.clone(), media)])).await.unwrap();
        let thumb = wait_for(&mut seat, "thumbnail of the copy", |e| match e {
            Ev::Thumb(id, bytes) if id == copy_id => Some(bytes),
            _ => None,
        })
        .await;
        assert!(image::load_from_memory(&thumb).is_ok(), "{target}: the copy decrypts");
    }
}

/// A thread: a reply that arrives while the chat is open is counted on its first message and not
/// shown in the chat; text and a picture sent with the thread open go into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_thread_holds_its_replies_and_the_chat_counts_them() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-thread-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![bob.user_id().unwrap().to_owned()];
    let room = alice.client().unwrap().create_room(req).await.unwrap().room_id().to_owned();
    let bob_room = bob.join_room_by_id(&room).await.unwrap();
    let send = |body: &str| Cmd::Send { room: room.clone(), body: body.into(), reply_to: None, edit: None, mentions: Vec::new(), preview: None };

    alice.handle(Cmd::Open(room.clone())).await.unwrap();
    alice.handle(send("question")).await.unwrap();
    until(&mut seat, "the first message", |rows| rows.iter().any(|m| m.body == "question" && m.id.starts_with('$'))).await;
    let first = seat.rows.iter().find(|m| m.body == "question").unwrap().id.clone();
    let first_id = OwnedEventId::try_from(first.as_str()).unwrap();
    let mut answer = RoomMessageEventContent::text_plain("from bob");
    answer.relates_to = Some(matrix_sdk::ruma::events::room::message::Relation::Thread(matrix_sdk::ruma::events::relation::Thread::plain(first_id.clone(), first_id)));
    bob_room.send(answer).await.unwrap();
    until(&mut seat, "bob's reply counted", |rows| rows.iter().any(|m| m.id == first && m.replies == 1)).await;
    assert!(!seat.rows.iter().any(|m| m.body == "from bob"), "a reply in a thread stays out of the chat");

    alice.handle(Cmd::OpenThread(room.clone(), first.clone())).await.unwrap();
    seat.rows.clear();
    alice.handle(send("answer")).await.unwrap();
    let picture = root.join("cat.png");
    image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8, y as u8, 40])).save(&picture).unwrap();
    alice.handle(Cmd::Attach { room: room.clone(), path: picture, reply_to: None }).await.unwrap();
    let all = |rows: &[Msg]| {
        let sent = |m: &&Msg| m.id.starts_with('$');
        rows.iter().filter(sent).any(|m| m.body == "from bob") && rows.iter().filter(sent).any(|m| m.body == "answer") && rows.iter().filter(sent).any(|m| m.media.is_some())
    };
    until(&mut seat, "the thread's three replies", all).await;
    assert_eq!(seat.rows.iter().find(|m| m.kind == Kind::Message).map(|m| m.id.as_str()), Some(first.as_str()), "the thread opens with its first message");

    alice.handle(Cmd::Open(room.clone())).await.unwrap();
    seat.rows.clear();
    until(&mut seat, "all three counted", |rows| rows.iter().any(|m| m.id == first && m.replies == 3)).await;
    let lines = bodies(&seat.rows);
    assert!(!seat.rows.iter().any(|m| m.body == "answer" || m.media.is_some()), "replies stay out of the chat: {lines:?}");
}

mod sessions;

/// A bridge's timer: read with what the bridge takes, set from here, told as a line, and marked on
/// the messages it applies to.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_disappearing_timer_is_read_set_and_told() {
    const DAY: u64 = 86_400_000;
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-disappear-{tag}"));

    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![alice.client().unwrap().user_id().unwrap().to_owned()];
    let room = bob.create_room(req).await.unwrap();
    let room_id = room.room_id().to_owned();
    // What WhatsApp's bridge says it takes, and a timer anyone in the chat may set, as bridges allow
    // in a one-to-one chat.
    let features = serde_json::json!({ "disappearing_timer": { "types": ["after_send"], "timers": [DAY, 7 * DAY] } });
    room.send_state_event_raw("com.beeper.room_features", "fi.mau.whatsapp", features).await.unwrap();
    // The room's creator outranks everyone without being listed (room version 12).
    let levels = serde_json::json!({ "events": { "com.beeper.disappearing_timer": 0 }, "state_default": 50, "users_default": 0 });
    room.send_state_event_raw("m.room.power_levels", "", levels).await.unwrap();
    alice.client().unwrap().join_room_by_id(&room_id).await.unwrap();
    wait_for(&mut seat, "the chat in the list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id).then_some(()),
        _ => None,
    })
    .await;

    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    let read = wait_for(&mut seat, "the timer", |e| match e {
        Ev::Disappear { setting, .. } => Some(setting),
        _ => None,
    })
    .await;
    assert_eq!(read.ms, 0);
    assert!(read.settable(), "{read:?}");
    assert_eq!(read.choices.as_ref().unwrap().timers, [DAY, 7 * DAY]);

    alice.handle(Cmd::SetDisappear { room: room_id.clone(), ms: DAY }).await.unwrap();
    until(&mut seat, "the line of the change", |rows| rows.iter().any(|m| m.kind == Kind::Notice && m.body == "You set disappearing messages to 1 day")).await;
    // The newest word on the timer, once the change has come back by sync, is the new one.
    let mut last = None;
    let settle = tokio::time::Instant::now() + Duration::from_secs(3);
    while let Ok(Some(ev)) = tokio::time::timeout_at(settle, seat.rx.recv()).await {
        match ev {
            Ev::Timeline { diffs, .. } => {
                for diff in diffs {
                    apply(&mut seat.rows, diff);
                }
            }
            Ev::Disappear { setting, .. } => last = Some(setting.ms),
            _ => {}
        }
    }
    assert_eq!(last.unwrap_or(DAY), DAY);
    assert_eq!(disappear::read(&alice.room(&room_id).unwrap()).await.ms, DAY);
    assert!(alice.handle(Cmd::SetDisappear { room: room_id.clone(), ms: 3_600_000 }).await.is_err(), "a timer the bridge does not take");

    // As the bridge sends a message from the other network, and its own notice of a change.
    room.send_raw("m.room.message", serde_json::json!({ "msgtype": "m.text", "body": "gone tomorrow", "com.beeper.disappearing_timer": { "type": "after_send", "timer": DAY } })).await.unwrap();
    room.send_raw(
        "m.room.message",
        serde_json::json!({ "msgtype": "m.notice", "body": "Set the disappearing message timer to 1d", "com.beeper.action_message": { "type": "disappearing_timer", "timer": DAY, "implicit": false } }),
    )
    .await
    .unwrap();
    room.send(RoomMessageEventContent::text_plain("after")).await.unwrap();
    until(&mut seat, "the messages", |rows| bodies(rows).iter().any(|b| b == "after")).await;
    let gone = seat.rows.iter().find(|m| m.body == "gone tomorrow").unwrap();
    assert_eq!(gone.disappear, DAY);
    assert!(!seat.rows.iter().any(|m| m.kind != Kind::Hidden && m.body.starts_with("Set the disappearing")), "the bridge's notice repeats the line");
}

/// A chat's features: none in a plain room, read when it opens, and read again when the bridge
/// publishes new ones while it is open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn room_features_are_read_on_open_and_followed() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-features-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![alice.client().unwrap().user_id().unwrap().to_owned()];
    let room = bob.create_room(req).await.unwrap();
    let room_id = room.room_id().to_owned();
    alice.client().unwrap().join_room_by_id(&room_id).await.unwrap();
    wait_for(&mut seat, "the chat in the list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id).then_some(()),
        _ => None,
    })
    .await;
    let features = |e: Ev| match e {
        Ev::Features { features, .. } => Some(features),
        _ => None,
    };

    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    assert_eq!(wait_for(&mut seat, "no features", features).await, None);

    // As a bridge on a network without polls or locations publishes it.
    let meta = serde_json::json!({ "reply": 2, "reaction": 2, "file": { "m.file": { "mime_types": { "*/*": 2 } } } });
    room.send_state_event_raw("com.beeper.room_features", "fi.mau.meta", meta).await.unwrap();
    let read = wait_for(&mut seat, "the bridge's features", features).await.expect("features");
    assert_eq!((read.poll, read.location, read.reply), (0, 0, 2));
    assert!(read.file && !read.voice);

    room.send_state_event_raw("com.beeper.room_features", "fi.mau.meta", serde_json::json!({ "poll": 1 })).await.unwrap();
    let again = wait_for(&mut seat, "the new features", |e| features(e).flatten().filter(|f| f.poll == 1)).await;
    assert_eq!(again.reply, 0);
}

/// The info screen's backend: details with members and roles, then the history's media, files
/// and links, ending with `done`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn info_lists_members_and_what_the_history_holds() {
    use matrix_sdk::ruma::{
        OwnedMxcUri,
        events::room::message::{FileMessageEventContent, ImageMessageEventContent},
    };
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-info-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();

    // A third person makes it a group, which lists its members.
    let carol = Client::builder().homeserver_url(&hs).sqlite_store(root.join("carol"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("carol{tag}")).into());
    carol.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![alice.client().unwrap().user_id().unwrap().to_owned(), carol.user_id().unwrap().to_owned()];
    req.name = Some("Info test".into());
    req.topic = Some("What this chat is about".into());
    let room = bob.create_room(req).await.unwrap();
    let room_id = room.room_id().to_owned();
    carol.join_room_by_id(&room_id).await.unwrap();
    let mxc = OwnedMxcUri::from("mxc://localhost/notreal");
    room.send(RoomMessageEventContent::text_plain("read https://example.org/a please")).await.unwrap();
    room.send(RoomMessageEventContent::new(MessageType::File(FileMessageEventContent::plain("notes.pdf".into(), mxc.clone())))).await.unwrap();
    room.send(RoomMessageEventContent::new(MessageType::Image(ImageMessageEventContent::plain("cat.jpg".into(), mxc)))).await.unwrap();
    for i in 0..30 {
        room.send(RoomMessageEventContent::text_plain(format!("filler {i}"))).await.unwrap();
    }
    alice.client().unwrap().join_room_by_id(&room_id).await.unwrap();
    wait_for(&mut seat, "the chat in the list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id).then_some(()),
        _ => None,
    })
    .await;

    alice.handle(Cmd::Info(room_id.clone())).await.unwrap();
    let details = wait_for(&mut seat, "details with members", |e| match e {
        Ev::Info(id, d) if id == room_id && d.members_loaded => Some(d),
        _ => None,
    })
    .await;
    assert_eq!(details.topic.as_deref(), Some("What this chat is about"));
    assert_eq!(details.encrypted, Some(false));
    assert!(details.peer.is_none());
    let bob_id = bob.user_id().unwrap().to_owned();
    let bob_row = details.members.iter().find(|m| m.id == bob_id).expect("bob listed");
    assert!(matches!(bob_row.role, Role::Creator | Role::Admin), "bob created the room");
    assert_eq!(details.members.len(), 3);
    assert_eq!(details.members[0].id, bob_id, "the room's admin is listed first");

    let mut found = Vec::new();
    loop {
        let (items, done) = wait_for(&mut seat, "history items", |e| match e {
            Ev::InfoItems { room, items, done, .. } if room == room_id => Some((items, done)),
            _ => None,
        })
        .await;
        found.extend(items);
        if done {
            break;
        }
    }
    let kinds: Vec<(Option<MediaKind>, String)> = found.iter().map(|m| (m.media.as_ref().map(|m| m.kind), m.body.clone())).collect();
    assert_eq!(found.len(), 3, "{kinds:?}");
    // Newest first, as the history is read.
    assert_eq!(found[0].media.as_ref().map(|m| m.kind), Some(MediaKind::Image));
    assert_eq!(found[1].media.as_ref().map(|m| m.name.as_str()), Some("notes.pdf"));
    assert!(found[2].body.contains("https://example.org/a"));
}

/// Asks until the answer passes `done`: the index takes what a sync brought a moment later.
async fn search_until(st: &mut State, seat: &mut Seat, room: Option<&OwnedRoomId>, query: &str, done: impl Fn(&[Hit]) -> bool) -> Vec<Hit> {
    for _ in 0..30 {
        st.handle(Cmd::Search { room: room.cloned(), query: query.into(), filter: Default::default() }).await.unwrap();
        let hits = wait_for(seat, "search answer", |e| match e {
            Ev::Found { query: q, hits, .. } if q == query => Some(hits),
            _ => None,
        })
        .await;
        if done(&hits) {
            return hits;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("search for {query:?} never gave the expected answer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn encrypted_messages_are_found_with_edits_and_deletions() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-test-{tag}"));
    let (mut alice, mut alice_rx) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut alice_rx, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;

    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let room = alice.client().unwrap().create_dm(bob.user_id().unwrap()).await.unwrap();
    let room_id = room.room_id().to_owned();
    assert!(room.latest_encryption_state().await.unwrap().is_encrypted());
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(&room_id).await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let bob_room = bob.get_room(&room_id).unwrap();
    let pizza = bob_room.send(RoomMessageEventContent::text_plain("pineapple on pizza tonight?")).await.unwrap().response.event_id;
    let walrus = bob_room.send(RoomMessageEventContent::text_plain("the walrus is late")).await.unwrap().response.event_id;

    let hits = search_until(&mut alice, &mut alice_rx, None, "pinea", |h| h.iter().any(|h| h.id == pizza.as_str())).await;
    let hit = hits.iter().find(|h| h.id == pizza.as_str()).unwrap();
    assert_eq!((hit.room.clone(), hit.own), (room_id.clone(), false));
    assert!(!hit.sender.is_empty() && hit.ts > 0, "{hit:?}");
    assert_eq!(hit.marks.iter().map(|r| &hit.snippet[r.clone()]).collect::<Vec<_>>(), ["pineapple"]);
    search_until(&mut alice, &mut alice_rx, Some(&room_id), "walrus", |h| h.len() == 1).await;

    let edit = RoomMessageEventContent::text_plain("pineapple on toast tonight?").make_replacement(ReplacementMetadata::new(pizza.clone(), None));
    bob_room.send(edit).await.unwrap();
    bob_room.redact(&walrus, None, None).await.unwrap();
    search_until(&mut alice, &mut alice_rx, Some(&room_id), "toast", |h| h.iter().any(|h| h.id == pizza.as_str())).await;
    search_until(&mut alice, &mut alice_rx, None, "pizza", |h| h.is_empty()).await;
    search_until(&mut alice, &mut alice_rx, None, "walrus", |h| h.is_empty()).await;

    // Owner-only at rest, and gone with the account.
    let index = root.join("alice").join("search.sqlite3");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&index).unwrap().permissions().mode() & 0o777, 0o600);
    }
    alice.handle(Cmd::SignOut).await.unwrap();
    assert!(!index.exists());
}

#[test]
fn previews_are_relabeled_in_the_current_language() {
    let pl = |p: &str| relabel(p, true);
    let en = |p: &str| relabel(p, false);
    assert_eq!(pl("You: 📷 Photo: at the lake"), "Ty: 📷 Zdjęcie: at the lake");
    assert_eq!(en("Ty: 📷 Zdjęcie: at the lake"), "You: 📷 Photo: at the lake");
    assert_eq!(pl("Ania: 🎤 Voice Note"), "Ania: 🎤 Wiadomość głosowa");
    assert_eq!(pl("Re: work: 🎬 Video"), "Re: work: 🎬 Film", "a name may hold \": \"");
    assert_eq!(pl("📍 Location: Kraków"), "📍 Lokalizacja: Kraków");
    assert_eq!(en("📊 Ankieta: Pizza?"), "📊 Poll: Pizza?");
    assert_eq!(en("Ola: Nie można jeszcze odszyfrować tej wiadomości"), "Ola: Unable to decrypt this message yet");
    assert_eq!(pl("You: Message deleted"), "Ty: Wiadomość usunięta");
    assert_eq!(pl("📷 Photo"), "📷 Zdjęcie", "already relabeled ones stay");
    assert_eq!(pl("📷 Zdjęcie"), "📷 Zdjęcie");
    // What people wrote stays as written.
    assert_eq!(pl("Message deleted by mistake"), "Message deleted by mistake");
    assert_eq!(pl("📷 Photographer wanted"), "📷 Photographer wanted");
    assert_eq!(pl("Your turn: 📎 notes.pdf"), "Your turn: 📎 notes.pdf");
    assert_eq!(en("Zażółć gęślą jaźń"), "Zażółć gęślą jaźń");
}

#[test]
fn cached_previews_in_another_language_are_relabeled_on_load() {
    let dir = std::env::temp_dir().join(format!("unisend-rooms-lang-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rooms = serde_json::json!({
        "!a:x": { "id": "!a:x", "name": "A", "preview": "Ty: 📷 Zdjęcie", "ts": 5, "dated": true },
        "!b:x": { "id": "!b:x", "name": "B", "preview": null, "ts": 0, "dated": true },
    });
    // The vault writes the chat list only for a signed-in account.
    std::fs::write(dir.join(crate::vault::SESSION), b"{}").unwrap();
    Seal::Plain.write(&dir, ROOMS, &serde_json::to_vec(&rooms).unwrap()).unwrap();
    std::fs::write(rooms_lang_path(&dir), "pl").unwrap();
    // Tests run in English.
    let loaded = load_rooms(&dir, &Seal::Plain).unwrap();
    let a = &loaded[<&RoomId>::try_from("!a:x").unwrap()];
    assert_eq!(a.preview.as_deref(), Some("You: 📷 Photo"));
    assert!(a.dated, "relabeled locally, not looked up again");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The SDK's read marker follows `m.fully_read`: reading a chat here has to move it, or the "New
/// messages" divider comes back on every opening, where another client last left the marker.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_read_chat_opens_again_without_the_new_messages_divider() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-marker-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![alice.client().unwrap().user_id().unwrap().to_owned()];
    let room = bob.create_room(req).await.unwrap();
    let room_id = room.room_id().to_owned();
    alice.client().unwrap().join_room_by_id(&room_id).await.unwrap();
    let one = room.send(RoomMessageEventContent::text_plain("one")).await.unwrap().response.event_id;
    // As another client of Alice's leaves it: read up to "one".
    let mine = alice.client().unwrap().get_room(&room_id).unwrap();
    mine.send_multiple_receipts(matrix_sdk::room::Receipts::new().fully_read_marker(one)).await.unwrap();
    room.send(RoomMessageEventContent::text_plain("two")).await.unwrap();
    mine.send(RoomMessageEventContent::text_plain("mine")).await.unwrap();
    wait_for(&mut seat, "the chat in the list", |e| match e {
        Ev::Rooms(r) => r.iter().any(|s| s.id == room_id && s.preview.as_deref().is_some_and(|p| p.ends_with("mine"))).then_some(()),
        _ => None,
    })
    .await;
    let paged = |e: Ev| matches!(e, Ev::Paged { .. }).then_some(());

    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    until(&mut seat, "the divider above the unread message", |rows| {
        rows.iter().position(|m| m.kind == Kind::Unread).is_some_and(|ix| rows[ix + 1..].iter().find(|m| m.kind == Kind::Message).is_some_and(|m| m.body == "two"))
    })
    .await;
    wait_for(&mut seat, "the first page", paged).await;
    // Opening reads the chat; the marker the SDK follows moves to its end, which takes the divider away.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while seat.rows.iter().any(|m| m.kind == Kind::Unread) {
        seat.next("the read marker to move", deadline).await;
    }

    alice.handle(Cmd::Close).await.unwrap();
    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    until(&mut seat, "the conversation again", |rows| bodies(rows).iter().any(|b| b == "mine")).await;
    wait_for(&mut seat, "the first page", paged).await;
    assert!(!seat.rows.iter().any(|m| m.kind == Kind::Unread), "divider in a read chat: {:?}", seat.rows.iter().map(|m| (&m.kind, &m.body)).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_group_is_changed_by_its_admin_only_and_the_profile_by_its_owner() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-group-{tag}"));
    let login = |name: &'static str| {
        let (hs, root, secret, tag) = (hs.clone(), root.clone(), secret.clone(), tag.clone());
        async move {
            let c = Client::builder().homeserver_url(&hs).sqlite_store(root.join(name), None).build().await.unwrap();
            let mut data = JsonObject::new();
            data.insert("token".into(), jwt(&secret, &format!("{name}{tag}")).into());
            c.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
            c
        }
    };
    let (alice, bob, carol, dave) = (login("alice").await, login("bob").await, login("carol").await, login("dave").await);
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.name = Some("Before".into());
    req.invite = vec![bob.user_id().unwrap().to_owned()];
    let group = alice.create_room(req).await.unwrap();
    let id = group.room_id().to_owned();
    bob.join_room_by_id(&id).await.unwrap();
    // Carol shares a one-to-one chat with Alice, so she is offered when adding people.
    let dm = carol.create_dm(alice.user_id().unwrap()).await.unwrap();
    alice.sync_once(SyncSettings::default()).await.unwrap();
    alice.join_room_by_id(dm.room_id()).await.unwrap();
    alice.sync_once(SyncSettings::default()).await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();

    let (can, _) = group::can(&alice.get_room(&id).unwrap()).await;
    assert_eq!(can, group::Can { name: true, photo: true, topic: true, invite: true, remove: true, link: true });
    let (can, _) = group::can(&bob.get_room(&id).unwrap()).await;
    assert!(!can.edit() && !can.remove && !can.link, "a member who is not an admin changes nothing: {can:?}");
    assert!(group::change(&bob.get_room(&id).unwrap(), &group::Change::Name("Bob's".into())).await.is_err());

    let found = group::candidates(&alice, &alice.get_room(&id).unwrap()).await;
    assert_eq!(found.iter().map(|(u, _)| u.clone()).collect::<Vec<_>>(), [carol.user_id().unwrap().to_owned()]);

    let photo = root.join("photo.jpg");
    image::RgbImage::from_pixel(64, 48, image::Rgb([200, 40, 40])).save(&photo).unwrap();
    let room = alice.get_room(&id).unwrap();
    for change in [
        group::Change::Name("  After  ".into()),
        group::Change::Topic("About".into()),
        group::Change::Photo(photo.clone()),
        group::Change::Invite(carol.user_id().unwrap().to_owned()),
        group::Change::Remove(bob.user_id().unwrap().to_owned()),
    ] {
        group::change(&room, &change).await.unwrap_or_else(|e| panic!("{change:?}: {e:#}"));
    }
    alice.sync_once(SyncSettings::default()).await.unwrap();
    let room = alice.get_room(&id).unwrap();
    assert_eq!(room.name().as_deref(), Some("After"));
    assert_eq!(room.topic().as_deref(), Some("About"));
    assert!(room.avatar_url().is_some());
    let invited = room.members_no_sync(RoomMemberships::INVITE).await.unwrap();
    assert!(invited.iter().any(|m| Some(m.user_id()) == carol.user_id()));
    let joined = room.members_no_sync(RoomMemberships::JOIN).await.unwrap();
    assert!(!joined.iter().any(|m| Some(m.user_id()) == bob.user_id()));

    // The group link: Dave asks to join with it and Alice lets him in.
    assert_eq!(group::join(&room), group::Join::Invite);
    let plain = format!("https://matrix.to/#/{id}?via=localhost");
    assert!(super::rooms::join_link(&dave, &plain).await.is_err(), "no link, no asking");
    group::change(&room, &group::Change::Link(true)).await.unwrap();
    alice.sync_once(SyncSettings::default()).await.unwrap();
    let room = alice.get_room(&id).unwrap();
    assert_eq!(group::join(&room), group::Join::Knock);
    let link = room.matrix_to_permalink().await.unwrap();
    assert_eq!(super::rooms::join_link(&dave, &link.to_string()).await.unwrap(), None, "asked, not joined");
    alice.sync_once(SyncSettings::default()).await.unwrap();
    let knocking = room.members_no_sync(RoomMemberships::KNOCK).await.unwrap();
    assert_eq!(knocking.iter().map(|m| m.user_id().to_owned()).collect::<Vec<_>>(), [dave.user_id().unwrap().to_owned()]);
    group::change(&room, &group::Change::Invite(dave.user_id().unwrap().to_owned())).await.unwrap();
    dave.sync_once(SyncSettings::default()).await.unwrap();
    assert_eq!(dave.get_room(&id).map(|r| r.state()), Some(matrix_sdk::RoomState::Invited));
    group::change(&room, &group::Change::Link(false)).await.unwrap();
    alice.sync_once(SyncSettings::default()).await.unwrap();
    assert_eq!(group::join(&alice.get_room(&id).unwrap()), group::Join::Invite);

    group::set_profile(&alice, group::Mine::Name("Alicja".into())).await.unwrap();
    group::set_profile(&alice, group::Mine::Photo(photo)).await.unwrap();
    let me = group::profile(&alice).await.unwrap();
    assert_eq!(me.name, "Alicja");
    assert!(me.picture.is_some_and(|p| !p.is_empty()));
}

#[test]
fn an_unnamed_group_is_titled_by_its_people_not_its_bot() {
    let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(group_title(&[], 3), None, "no hero known: the SDK's title stands");
    assert_eq!(group_title(&n(&["Ann"]), 1).as_deref(), Some("Ann"));
    assert_eq!(group_title(&n(&["Ann", "Bob"]), 2).as_deref(), Some("Ann, Bob"));
    assert_eq!(group_title(&n(&["Ann", "Bob", "Cy", "Di"]), 4).as_deref(), Some("Ann, Bob, Cy and 1 other"));
    assert_eq!(group_title(&n(&["Ann", "Bob"]), 9).as_deref(), Some("Ann, Bob and 7 others"));
}

/// What a browser does with a sign-in page that answers at once: follows it to the redirect,
/// which is the app's loopback listener, and returns the address it was sent to.
async fn browse(url: &str, back: &str) -> String {
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let sent = http.get(url).send().await.unwrap();
    assert_eq!(sent.status(), 302, "{url}");
    let to = sent.headers()["location"].to_str().unwrap().to_owned();
    assert!(to.starts_with(back), "{to}");
    // The listener answers the browser; in tests nobody reads the command it would send.
    let page = http.get(&to).send().await.unwrap();
    assert_eq!(page.status(), 200);
    to
}

fn saved(root: &Path) -> SavedSession {
    serde_json::from_slice(&std::fs::read(root.join("session.json")).unwrap()).unwrap()
}

/// OAuth 2.0 sign-in through `tests/fake-browser-signin.py PORT oauth USER 5`, a fake
/// authorization service in front of the local homeserver: registration, PKCE, the session kept
/// and refreshed tokens written back, a restart, and signing out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs tests/fake-browser-signin.py in oauth mode, see the doc comment"]
async fn oauth_browser_signin_refresh_restore() {
    let hs = std::env::var("MATRIX_TEST_OAUTH_HS").expect("MATRIX_TEST_OAUTH_HS");
    let root = std::env::temp_dir().join(format!("beeper-gpui-oauth-{}", tag()));
    let (mut st, mut rx) = state(root.clone(), beeper::HOMESERVER_URL);
    st.handle(Cmd::LoginMethods(hs.clone())).await.unwrap();
    let methods = wait_for(&mut rx, "methods", |e| match e {
        Ev::LoginMethods(m) => Some(m),
        _ => None,
    })
    .await;
    assert_eq!(methods, Methods { typed: hs.clone(), oauth: true, create: true, sso: None, password: false });
    // A new account asks the same service for its sign-up page; this one is left unfinished.
    st.handle(Cmd::BrowserLogin { server: hs.clone(), way: Way::Create }).await.unwrap();
    let url = wait_for(&mut rx, "sign-up page", |e| match e {
        Ev::SignInPage { url, .. } => Some(url),
        _ => None,
    })
    .await;
    assert!(url.contains("prompt=create"), "{url}");
    st.handle(Cmd::BrowserLogin { server: hs.clone(), way: Way::OAuth }).await.unwrap();
    let (url, back) = wait_for(&mut rx, "sign-in page", |e| match e {
        Ev::SignInPage { url, back } => Some((url, back)),
        _ => None,
    })
    .await;
    assert!(back.starts_with("http://127.0.0.1:") && url.contains("code_challenge_method=S256"), "{url}");
    let to = browse(&url, &back).await;
    // An answer for another sign-in is ignored.
    st.handle(Cmd::BrowserDone { back: "http://127.0.0.1:1/".into(), url: Some(to.clone()) }).await.unwrap();
    st.handle(Cmd::BrowserDone { back: back.clone(), url: Some(to) }).await.unwrap();
    wait_for(&mut rx, "Ready", |e| matches!(e, Ev::Ready { beeper: false, .. }).then_some(())).await;
    let first = saved(&root);
    assert!(first.oauth.is_some() && first.session.tokens.refresh_token.is_some());

    // The fake's access tokens last 5 s: the next request refreshes, and the file follows.
    tokio::time::sleep(Duration::from_secs(6)).await;
    st.client().unwrap().whoami().await.unwrap();
    let second = saved(&root);
    assert_ne!(second.session.tokens.access_token, first.session.tokens.access_token);
    assert_ne!(second.session.tokens.refresh_token, first.session.tokens.refresh_token);

    // A restart signs in with what the file holds, refreshing once more when it has to.
    for task in st.tasks.drain(..) {
        task.abort();
    }
    drop((st, rx));
    tokio::time::sleep(Duration::from_secs(6)).await;
    let (mut st, mut rx) = state(root.clone(), beeper::HOMESERVER_URL);
    assert!(st.restore().await.unwrap());
    wait_for(&mut rx, "Ready after restart", |e| matches!(e, Ev::Ready { beeper: false, .. }).then_some(())).await;
    st.client().unwrap().whoami().await.unwrap();
    assert_ne!(saved(&root).session.tokens.refresh_token, second.session.tokens.refresh_token);

    st.handle(Cmd::SignOut).await.unwrap();
    assert!(!root.join("session.json").exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// Single sign-on through `tests/fake-browser-signin.py PORT sso USER`: the identity provider
/// listed, the login token from the redirect, and a session with no OAuth client.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs tests/fake-browser-signin.py in sso mode, see the doc comment"]
async fn sso_browser_signin() {
    let hs = std::env::var("MATRIX_TEST_SSO_HS").expect("MATRIX_TEST_SSO_HS");
    let root = std::env::temp_dir().join(format!("beeper-gpui-sso-{}", tag()));
    let (mut st, mut rx) = state(root.clone(), beeper::HOMESERVER_URL);
    st.handle(Cmd::LoginMethods(hs.clone())).await.unwrap();
    let methods = wait_for(&mut rx, "methods", |e| match e {
        Ev::LoginMethods(m) => Some(m),
        _ => None,
    })
    .await;
    assert_eq!(methods.sso, Some(vec![("fake".to_owned(), "Fake IdP".to_owned())]));
    assert!(!methods.oauth && !methods.password);
    // Closing the page lets the sign-in go; its late answer is ignored.
    st.handle(Cmd::BrowserLogin { server: hs.clone(), way: Way::Sso(Some("fake".into())) }).await.unwrap();
    let (_, gone) = wait_for(&mut rx, "sign-in page", |e| match e {
        Ev::SignInPage { url, back } => Some((url, back)),
        _ => None,
    })
    .await;
    st.handle(Cmd::BrowserCancel).await.unwrap();
    st.handle(Cmd::BrowserDone { back: gone.clone(), url: Some(format!("{gone}?loginToken=x")) }).await.unwrap();
    assert!(st.client.is_none());

    st.handle(Cmd::BrowserLogin { server: hs.clone(), way: Way::Sso(Some("fake".into())) }).await.unwrap();
    let (url, back) = wait_for(&mut rx, "sign-in page", |e| match e {
        Ev::SignInPage { url, back } => Some((url, back)),
        _ => None,
    })
    .await;
    assert!(url.contains("/login/sso/redirect/fake"), "{url}");
    let to = browse(&url, &back).await;
    st.handle(Cmd::BrowserDone { back, url: Some(to) }).await.unwrap();
    wait_for(&mut rx, "Ready", |e| matches!(e, Ev::Ready { beeper: false, .. }).then_some(())).await;
    assert!(saved(&root).oauth.is_none());
    st.handle(Cmd::SignOut).await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// Waits until `bob` sees `body` in `room`, and says who sent it.
async fn sender_of(bob: &Client, room: &RoomId, body: &str) -> String {
    for _ in 0..30 {
        let resp = bob.sync_once(SyncSettings::default().timeout(Duration::from_secs(2))).await.unwrap();
        for ev in resp.rooms.joined.get(room).map(|u| u.timeline.events.as_slice()).unwrap_or_default() {
            let content = ev.raw().get_field::<serde_json::Value>("content").ok().flatten();
            if content.as_ref().and_then(|c| c.get("body")).and_then(|b| b.as_str()) == Some(body) {
                return ev.raw().get_field::<String>("sender").unwrap().unwrap();
            }
        }
    }
    panic!("{body:?} never reached {room}");
}

/// Two accounts side by side, as the app runs them: each with its own backend from `start` and its
/// own folder under `accounts`, both syncing. A notification's reply goes to the account its key
/// names, and one account signing out leaves the other signed in and sending.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn two_accounts_run_side_by_side_and_sign_out_alone() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-accounts-{tag}"));
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();

    // Slots 1 and 2: the first slot's backend would serve the desktop's notifications, which a test must not.
    let names = [(1, format!("dana{tag}")), (2, format!("erin{tag}"))];
    let mut rooms = Vec::new();
    for (slot, name) in &names {
        let dir = crate::accounts::dir(&root, *slot);
        let (mut st, mut seat) = state(dir.clone(), &hs);
        st.login_jwt(jwt(&secret, name)).await.unwrap();
        wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
        let mut request = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
        request.invite = vec![bob.user_id().unwrap().to_owned()];
        rooms.push(st.client().unwrap().create_room(request).await.unwrap().room_id().to_owned());
        for task in st.tasks.drain(..) {
            task.abort();
        }
        drop((st, seat));
        // JWT sessions are Beeper's; this one is on the local server.
        let mut session = saved(&dir);
        session.homeserver = Some(hs.clone());
        std::fs::write(dir.join("session.json"), serde_json::to_vec(&session).unwrap()).unwrap();
    }
    assert_eq!(crate::accounts::added(&root), vec![1, 2]);
    bob.sync_once(SyncSettings::default()).await.unwrap();
    for room in &rooms {
        bob.join_room_by_id(room).await.unwrap();
    }
    bob.sync_once(SyncSettings::default()).await.unwrap();

    let backends: Vec<Backend> = names.iter().map(|(slot, _)| start(crate::accounts::dir(&root, *slot))).collect();
    let mut seats = Vec::new();
    let mut cmds = Vec::new();
    let mut threads = Vec::new();
    for backend in backends {
        cmds.push(backend.cmd);
        threads.push(backend.thread);
        seats.push(Seat { rx: backend.events, rows: Vec::new() });
    }
    for (seat, (_, name)) in seats.iter_mut().zip(&names) {
        let user = wait_for(seat, "Ready from the saved session", |e| match e {
            Ev::Ready { user, .. } => Some(user),
            _ => None,
        })
        .await;
        assert_eq!(user.localpart(), name);
    }

    // A reply from a notification goes out from the account the key names, into its chat.
    let dana = format!("@{}:", names[0].1);
    let erin = format!("@{}:", names[1].1);
    // One at a time: a sync that brings both would be read for the first alone.
    assert!(reply(&crate::accounts::key(1, rooms[0].as_str()), "from dana"));
    assert!(sender_of(&bob, &rooms[0], "from dana").await.starts_with(&dana));
    assert!(reply(&crate::accounts::key(2, rooms[1].as_str()), "from erin"));
    assert!(sender_of(&bob, &rooms[1], "from erin").await.starts_with(&erin));

    // Erin signs out; Dana stays signed in and still sends.
    cmds[1].send(Cmd::SignOut).await.unwrap();
    wait_for(&mut seats[1], "NeedLogin", |e| matches!(e, Ev::NeedLogin).then_some(())).await;
    assert!(!crate::vault::signed_in(&crate::accounts::dir(&root, 2)));
    assert!(crate::vault::signed_in(&crate::accounts::dir(&root, 1)));
    assert!(reply(&crate::accounts::key(1, rooms[0].as_str()), "dana again"));
    assert!(sender_of(&bob, &rooms[0], "dana again").await.starts_with(&dana));

    // Letting go of an account's channel ends its backend: the thread returns.
    for slot in [1, 2] {
        forget(slot);
    }
    drop(cmds);
    let joined = tokio::task::spawn_blocking(move || threads.into_iter().all(|t| t.join().is_ok()));
    assert!(tokio::time::timeout(Duration::from_secs(30), joined).await.expect("backends ended").unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_person_is_blocked_unblocked_and_a_change_elsewhere_is_told() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-block-{tag}"));
    let (alice_name, bob_name, cara_name) = (format!("alice{tag}"), format!("bob{tag}"), format!("cara{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &alice_name)).await.unwrap();
    // The list is told as soon as the watcher starts, before or after Ready.
    let (mut ready, mut first) = (false, None);
    while !ready || first.is_none() {
        wait_for(&mut seat, "Ready and the first list", |e| {
            match e {
                Ev::Ready { .. } => ready = true,
                Ev::Blocked(list) => first = Some(list),
                _ => {}
            }
            Some(())
        })
        .await;
    }
    assert!(first.unwrap().is_empty());

    let login = |name: String, dir: &str| {
        let (hs, token, path) = (hs.clone(), jwt(&secret, &name), root.join(dir));
        async move {
            let client = Client::builder().homeserver_url(&hs).sqlite_store(path, None).build().await.unwrap();
            let mut data = JsonObject::new();
            data.insert("token".into(), token.into());
            client.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
            client.sync_once(SyncSettings::default()).await.unwrap();
            client
        }
    };
    let bob = login(bob_name, "bob").await;
    bob.account().set_display_name(Some("Bob Builder")).await.unwrap();
    let cara = login(cara_name, "cara").await;
    let (bob_id, cara_id) = (bob.user_id().unwrap().to_owned(), cara.user_id().unwrap().to_owned());

    alice.handle(Cmd::SetBlocked(bob_id.clone(), true)).await.unwrap();
    let list = wait_for(&mut seat, "Bob blocked", |e| match e {
        Ev::Blocked(list) if list.iter().any(|b| b.id == bob_id && b.name == "Bob Builder") => Some(list),
        _ => None,
    })
    .await;
    assert_eq!(list.len(), 1);

    alice.handle(Cmd::SetBlocked(bob_id.clone(), false)).await.unwrap();
    wait_for(&mut seat, "Bob unblocked", |e| matches!(e, Ev::Blocked(list) if list.is_empty()).then_some(())).await;

    // Another device of the same account blocks Cara: this one is told by the sync.
    let other = login(alice_name, "alice-other").await;
    other.account().ignore_user(&cara_id).await.unwrap();
    wait_for(&mut seat, "Cara blocked elsewhere", |e| matches!(e, Ev::Blocked(list) if list.iter().any(|b| b.id == cara_id)).then_some(())).await;

    // The user cannot block themselves; the refusal reaches the error path.
    let own = alice.client().unwrap().user_id().unwrap().to_owned();
    alice.handle(Cmd::SetBlocked(own, true)).await.unwrap();
    wait_for(&mut seat, "the refusal", |e| matches!(e, Ev::Error(_)).then_some(())).await;
    let _ = std::fs::remove_dir_all(&root);
}

/// Pin and unpin from the commands, and a pin made by someone else, each seen as `Ev::Pins` with the
/// message resolved by its event id.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn a_message_is_pinned_and_unpinned_and_others_pins_arrive() {
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-pins-{tag}"));
    let (mut alice, mut seat) = state(root.join("alice"), &hs);
    alice.login_jwt(jwt(&secret, &format!("alice{tag}"))).await.unwrap();
    wait_for(&mut seat, "Ready", |e| matches!(e, Ev::Ready { .. }).then_some(())).await;
    let bob = Client::builder().homeserver_url(&hs).sqlite_store(root.join("bob"), None).build().await.unwrap();
    let mut data = JsonObject::new();
    data.insert("token".into(), jwt(&secret, &format!("bob{tag}")).into());
    bob.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    let room = alice.client().unwrap().create_dm(bob.user_id().unwrap()).await.unwrap();
    let room_id = room.room_id().to_owned();
    bob.sync_once(SyncSettings::default()).await.unwrap();
    bob.join_room_by_id(&room_id).await.unwrap();
    bob.sync_once(SyncSettings::default()).await.unwrap();

    alice.handle(Cmd::Open(room_id.clone())).await.unwrap();
    alice.handle(Cmd::Send { room: room_id.clone(), body: "pin me".into(), reply_to: None, edit: None, mentions: Vec::new(), preview: None }).await.unwrap();
    until(&mut seat, "the message", |rows| rows.iter().any(|m| m.body == "pin me" && m.id.starts_with('$'))).await;
    let id = seat.rows.iter().find(|m| m.body == "pin me").unwrap().id.clone();

    let pins_with = |want: Vec<String>| {
        move |e: Ev| match e {
            Ev::Pins { pins, .. } if pins.list.iter().map(|q| q.id.clone()).collect::<Vec<_>>() == want => Some(pins),
            _ => None,
        }
    };
    alice.handle(Cmd::Pin { room: room_id.clone(), target: id.clone(), pin: true }).await.unwrap();
    let pins = wait_for(&mut seat, "the pin", pins_with(vec![id.clone()])).await;
    assert!(pins.can);
    assert_eq!((pins.list[0].text.as_str(), pins.list[0].own), ("pin me", true));
    alice.handle(Cmd::Pin { room: room_id.clone(), target: id.clone(), pin: false }).await.unwrap();
    wait_for(&mut seat, "the unpin", pins_with(Vec::new())).await;

    // A pin from another device, of a message that was never loaded here.
    let from_bob = bob.get_room(&room_id).unwrap().send(RoomMessageEventContent::text_plain("from bob")).await.unwrap().response.event_id;
    assert!(bob.get_room(&room_id).unwrap().pin_event(&from_bob).await.unwrap());
    let pins = wait_for(&mut seat, "bob's pin", pins_with(vec![from_bob.to_string()])).await;
    assert_eq!((pins.list[0].text.as_str(), pins.list[0].own), ("from bob", false));
}

/// A picture a bridge moved to a new file by an edit: `refind` reads the edit from the server and
/// gives the new file; an edit by someone other than the sender does not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a local homeserver with JWT login, see module docs"]
async fn refind_follows_the_senders_edit_to_a_new_file() {
    use matrix_sdk::ruma::{OwnedMxcUri, events::room::message::ImageMessageEventContent};
    let hs = std::env::var("MATRIX_TEST_HS").expect("MATRIX_TEST_HS");
    let secret = std::env::var("MATRIX_TEST_JWT_SECRET").expect("MATRIX_TEST_JWT_SECRET");
    let tag = tag();
    let root = std::env::temp_dir().join(format!("beeper-gpui-moved-{tag}"));
    let mut people = Vec::new();
    for who in ["alice", "bob"] {
        let client = Client::builder().homeserver_url(&hs).sqlite_store(root.join(who), None).build().await.unwrap();
        let mut data = JsonObject::new();
        data.insert("token".into(), jwt(&secret, &format!("{who}{tag}")).into());
        client.matrix_auth().login_custom("org.matrix.login.jwt", data).unwrap().await.unwrap();
        people.push(client);
    }
    let (alice, bob) = (&people[0], &people[1]);
    let mut req = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
    req.invite = vec![bob.user_id().unwrap().to_owned()];
    let room = alice.create_room(req).await.unwrap();
    let room_id = room.room_id().to_owned();
    bob.join_room_by_id(&room_id).await.unwrap();
    let bob_room = bob.get_room(&room_id).unwrap();

    let picture = |mxc: &str| MessageType::Image(ImageMessageEventContent::plain("cat.jpg".into(), OwnedMxcUri::from(mxc)));
    let sent = room.send(RoomMessageEventContent::new(picture("mxc://localhost/old"))).await.unwrap().response.event_id;
    let id = sent.to_string();
    let was = content(&picture("mxc://localhost/old")).0.expect("a picture");
    let rooms = [room_id.clone()];

    let theirs = RoomMessageEventContent::new(picture("mxc://localhost/theirs")).make_replacement(ReplacementMetadata::new(sent.clone(), None));
    bob_room.send(theirs).await.unwrap();
    assert!(refind(alice, &rooms, &id, &was).await.is_none(), "an edit by someone else moved the file");

    let own = RoomMessageEventContent::new(picture("mxc://localhost/new")).make_replacement(ReplacementMetadata::new(sent.clone(), None));
    room.send(own).await.unwrap();
    let now = refind(alice, &rooms, &id, &was).await.expect("the sender's edit");
    assert!(now.same_files(&content(&picture("mxc://localhost/new")).0.unwrap()));
    assert!(moved(&id, was.clone()).same_files(&now), "a later fetch of the old file goes to the new one");
    assert!(moved(&id, now.clone()).same_files(&now), "once the timeline has the edit, its media stands");
}
