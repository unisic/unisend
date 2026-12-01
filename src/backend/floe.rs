//! Files that Beeper's bridges seal with FLOE (`com.beeper.floe.v1`, MSC4571) instead of the
//! spec's AES-CTR: the event's `file` carries a key and a header in place of `key`, `iv` and
//! `hashes`. The SDK cannot read such an event, so it is read here as a plain `url` with the keys
//! kept beside it, and the downloaded file is opened here. Only Beeper's parameters are taken:
//! AES-256-GCM, HKDF-SHA-384, a 32-byte IV, 4 KiB segments and no associated data.
//!
//! Cost: one HKDF per file and one per 2^20 segments, one AES-GCM pass over the file and its
//! copy in memory while it is opened.

use anyhow::{Context as _, Result, bail, ensure};
use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    constant_time::verify_slices_are_equal,
    digest,
    hkdf::{HKDF_SHA384, KeyType, Prk},
};
use matrix_sdk::ruma::{
    events::AnySyncTimelineEvent,
    serde::{Base64, Raw, base64::Standard},
};
use serde_json::Value;

const VERSION: &str = "com.beeper.floe.v1";
const SEGMENT: usize = 4096;
const IV: usize = 32;
const TAG: usize = 16;
/// The length word, the segment's own nonce and its tag.
const OVERHEAD: usize = 4 + NONCE_LEN + TAG;
/// A segment's key changes once per this many segments (2^20).
const ROTATION: u32 = 20;

/// The keys of one sealed file.
#[derive(Clone)]
pub struct Floe {
    key: Vec<u8>,
    header: Vec<u8>,
    /// SHA-256 of the sealed file, when the sender gave one.
    sha256: Option<Vec<u8>>,
}

/// The event as the SDK would read it had the file been unsealed: each FLOE `file` (of the
/// message and of an edit's new content) becomes a plain `url`. `None` when there is no such
/// file or the event still does not read.
pub fn readable(raw: &Raw<AnySyncTimelineEvent>) -> Option<(AnySyncTimelineEvent, Floe)> {
    let mut event: Value = raw.deserialize_as().ok()?;
    let content = event.get_mut("content")?;
    let edited = content.get_mut("m.new_content").and_then(unseal);
    let sent = unseal(content);
    // An edit reads as its new content: that file is the one shown.
    let floe = edited.or(sent)?;
    Some((serde_json::from_value(event).ok()?, floe))
}

fn unseal(content: &mut Value) -> Option<Floe> {
    let file = content.get("file")?;
    if file.get("v")?.as_str()? != VERSION {
        return None;
    }
    let text = |key: &str| file.get(key).and_then(Value::as_str);
    let bytes = |text: &str| Base64::<Standard>::parse(text).ok().map(Base64::into_inner);
    let floe = Floe {
        key: bytes(text("floe_key")?)?,
        header: bytes(text("floe_header")?)?,
        sha256: match file.get("hashes").and_then(|h| h.get("sha256")).and_then(Value::as_str) {
            Some(hash) => Some(bytes(hash)?),
            None => None,
        },
    };
    let url = file.get("url")?.clone();
    let object = content.as_object_mut()?;
    object.remove("file");
    object.insert("url".into(), url);
    // A thumbnail sealed the same way has keys of its own, not read here: the file is shown instead.
    if let Some(info) = object.get_mut("info").and_then(Value::as_object_mut) {
        info.remove("thumbnail_file");
    }
    Some(floe)
}

struct Len(usize);

impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

impl Floe {
    /// The file as it was sent.
    pub fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        if let Some(want) = &self.sha256 {
            verify_slices_are_equal(digest::digest(&digest::SHA256, sealed).as_ref(), want).ok().context("FLOE file does not match its hash")?;
        }
        open(&self.key, &self.header, &[], SEGMENT, sealed)
    }
}

/// `FLOE_KDF`: HKDF-Expand over the parameters, the IV, the purpose and the associated data.
fn kdf(key: &[u8], params: &[u8], iv: &[u8], purpose: &[&[u8]], aad: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut info: Vec<&[u8]> = vec![params, iv];
    info.extend_from_slice(purpose);
    info.push(aad);
    let mut out = vec![0; len];
    Prk::new_less_safe(HKDF_SHA384, key).expand(&info, Len(len)).and_then(|okm| okm.fill(&mut out)).ok().context("FLOE key derivation")?;
    Ok(out)
}

fn open(key: &[u8], header: &[u8], aad: &[u8], segment: usize, sealed: &[u8]) -> Result<Vec<u8>> {
    ensure!(key.len() == 32, "FLOE key is {} bytes", key.len());
    // AES-GCM, SHA-384, the segment length and the IV length.
    let mut params = vec![0u8, 0];
    params.extend_from_slice(&u32::try_from(segment)?.to_be_bytes());
    params.extend_from_slice(&(IV as u32).to_be_bytes());
    ensure!(header.len() == params.len() + IV + 32, "FLOE header is {} bytes", header.len());
    let (given, rest) = header.split_at(params.len());
    let (iv, tag) = rest.split_at(IV);
    ensure!(given == params, "FLOE parameters are not Beeper's");
    verify_slices_are_equal(&kdf(key, &params, iv, &[b"HEADER_TAG:"], aad, 32)?, tag).ok().context("FLOE header does not match its key")?;
    let message = kdf(key, &params, iv, &[b"MESSAGE_KEY:"], aad, 48)?;
    ensure!(!sealed.is_empty(), "FLOE file is empty");

    let mut out = Vec::with_capacity(sealed.len());
    let mut aead: Option<(u64, LessSafeKey)> = None;
    for (counter, chunk) in sealed.chunks(segment).enumerate() {
        let counter = counter as u64;
        let last = (counter as usize + 1) * segment >= sealed.len();
        ensure!(chunk.len() >= OVERHEAD, "FLOE segment {counter} is too short");
        let word = u32::from_be_bytes(chunk[..4].try_into()?);
        match last {
            true if word as usize != chunk.len() => bail!("FLOE file is cut short"),
            false if word != u32::MAX => bail!("FLOE file ends early"),
            _ => {}
        }
        let masked = counter & !((1 << ROTATION) - 1);
        if aead.as_ref().is_none_or(|(at, _)| *at != masked) {
            let dek = kdf(&message, &params, iv, &[b"DEK:", &masked.to_be_bytes()], aad, 32)?;
            aead = Some((masked, LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &dek).ok().context("FLOE segment key")?)));
        }
        let (_, key) = aead.as_ref().context("FLOE segment key")?;
        let nonce = Nonce::try_assume_unique_for_key(&chunk[4..4 + NONCE_LEN]).ok().context("FLOE nonce")?;
        let tagged = [counter.to_be_bytes().as_slice(), &[u8::from(last)]].concat();
        let mut body = chunk[4 + NONCE_LEN..].to_vec();
        out.extend_from_slice(key.open_in_place(nonce, Aad::from(tagged.as_slice()), &mut body).ok().with_context(|| format!("FLOE segment {counter} does not open"))?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    /// The specification's known answers (`kats/` of Snowflake-Labs/floe-specification): a zero
    /// key, "This is AAD", the header ahead of the segments.
    fn known(segment: usize, plain: &str, sealed: &str) {
        let sealed = hex(sealed);
        let (header, body) = sealed.split_at(10 + IV + 32);
        assert_eq!(open(&[0; 32], header, b"This is AAD", segment, body).unwrap(), hex(plain));
        let mut broken = body.to_vec();
        broken[20] ^= 1;
        assert!(open(&[0; 32], header, b"This is AAD", segment, &broken).is_err());
        assert!(open(&[1; 32], header, b"This is AAD", segment, body).is_err());
        assert!(open(&[0; 32], header, b"This is AAD", segment, &body[..body.len() - 1]).is_err());
    }

    #[test]
    fn opens_the_specifications_known_answers() {
        known(
            64,
            "b7f54726b914b689881ab315b032a633b452c1c59a43f430c1cc00a39d1a5eb4773dbc6b5f26255e0d3714694c9c9ffbfa8adb998aecbb0601a4cade83764b8b13ccaa",
            "00000000004000000020b57c157a4855bdb2500cf55af49648e0fea0bfbac93407bc6b4fca9c471b018f869339a3eccec33fe43c2e124caadbf083e53390f9b2f1cd5d612cd50f2592affffffffff10bc888c8e6f0c6308feb9143a161347a94ac632e2381acb5f2fca4b554bc0a2eb47bfea26edda9ec26298b797ebda8571cb28e1d9ccb59687c2e78ffffffff829f847d58257efdd08766aebb6ada17795c39605acbc683928f2e7e822916147be7af0aa19f1d7e32b3d9038ee437dc566cf8980df2b85e9037a19d000000236ddde6266ddd8519ccb76228f4929eca37ca5c2df92a1b2004d615f191ad7d",
        );
        // The last segment empty, and the last segment full.
        known(
            40,
            "b83fb512012054a0195ff30074ebd4a8",
            "00000000002800000020e4fd1738289ec2a831a32ff254bc176033f565de7f15928355b3a8bb4694a67b3e5dbb9e3bb6608743b2451f6fd129a31d83b455a67eaf11be3b882dd8d3b10fffffffff1fdfeebb9f3d2c4af5f556e481d8c73c8ad1286a4a2cf73580f5eef7cd20922b5c430ddbffffffff777bc2da2eb1d497f77657cc4eb211fa9c5280b1f0cab8d6c9c34a81c37140079c3d5cb1000000201832f5ffdd0e8529483ee8032c2fcd25779ddf459dcdd57fb3ba8d80",
        );
        known(
            40,
            "935e679e8deaeecc300777f90606d92c",
            "00000000002800000020ea1abfaa4f4aeb96c152ae87eace05f91ad5e1a7f4bec7dc92b79e6ea9d925cd29315fb4c1c3034c71162de9eede6095147a37171b78d0316f25d0124a04d8deffffffffa3b026ca128af0b79bafb550f9d298864fc5a413355c17d822e0acf6a78b6ae25b5df56600000028a34316dedf6ccc1a96d6de3e1d612b36b43a025b429dc539b96ca79bca0eb4ab0d3b0412",
        );
    }

    #[test]
    fn a_sealed_picture_reads_as_a_picture_with_its_keys() {
        let raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
            "type": "m.room.message", "event_id": "$a", "sender": "@b:x", "origin_server_ts": 1,
            "content": {
                "msgtype": "m.image", "body": "image.jpeg",
                "info": { "mimetype": "image/jpeg", "w": 747, "h": 1600, "size": 204958 },
                "file": { "v": VERSION, "url": "mxc://x/y", "floe_key": "AAAA", "floe_header": "AAAA" },
            },
        }))
        .unwrap();
        assert!(raw.deserialize().is_err(), "the SDK cannot read it by itself");
        let (event, floe) = readable(&raw).unwrap();
        assert_eq!(floe.key, vec![0; 3]);
        let AnySyncTimelineEvent::MessageLike(matrix_sdk::ruma::events::AnySyncMessageLikeEvent::RoomMessage(matrix_sdk::ruma::events::SyncMessageLikeEvent::Original(e))) = event else { panic!() };
        assert!(matches!(e.content.msgtype, matrix_sdk::ruma::events::room::message::MessageType::Image(_)));
    }
}
