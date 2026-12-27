//! The original file of an attachment, downloaded for the viewer's Save and Share buttons and the
//! message menu's Save and Copy image.

use std::path::PathBuf;

use matrix_sdk::Client;
use matrix_sdk::ruma::OwnedRoomId;
use tokio::sync::mpsc;

use crate::i18n::t;

use super::{Ev, Media, gone, moved, refind, save_media};

/// What the user wants done with the file once it is here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Save,
    Share,
    /// A picture onto the clipboard.
    Copy,
    /// The file itself onto the clipboard, for a file manager or another app to paste.
    CopyFile,
}

/// Downloads into the media cache, one directory per event as `Cmd::Fetch` does, and says where.
/// A file the server no longer has is looked for in the message's newest edit, as the viewer does.
pub(super) async fn run(client: Client, ev: mpsc::Sender<Ev>, dir: PathBuf, generation: u64, id: String, media: Media, what: Export, rooms: Vec<OwnedRoomId>) {
    let saved = async {
        let bytes = or_moved!(&client, &rooms, &id, media.clone(), |media| super::file(&client, &media, false).await)?;
        save_media(&dir, generation, &id, &media.name, &bytes)
    };
    let path = match saved.await {
        Ok(path) => Some(path),
        Err(e) => {
            let _ = ev.send(Ev::Error(t!("Could not download {name}: {error}", name = media.name, error = format!("{e:#}")))).await;
            None
        }
    };
    let _ = ev.send(Ev::Exported(id, path, what)).await;
}
