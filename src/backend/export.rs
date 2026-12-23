//! The original file of an attachment, downloaded for the viewer's Save and Share buttons and the
//! message menu's Save and Copy image.

use std::path::PathBuf;

use matrix_sdk::Client;
use tokio::sync::mpsc;

use crate::i18n::t;

use super::{Ev, Media, save_media};

/// What the user wants done with the file once it is here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    Save,
    Share,
    /// A picture onto the clipboard.
    Copy,
}

/// Downloads into the media cache, one directory per event as `Cmd::Fetch` does, and says where.
pub(super) async fn run(client: Client, ev: mpsc::Sender<Ev>, dir: PathBuf, generation: u64, id: String, media: Media, what: Export) {
    let saved = async {
        let bytes = super::file(&client, &media, false).await?;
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
