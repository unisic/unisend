//! The desktop release feed: the GitHub releases of Unisend, read as unisic reads its own. A
//! release counts for this platform only when it carries this platform's file and a signed
//! `SHA256SUMS` beside it; the version comes from the file's name, never from the tag. The same
//! minisign key signs the Android manifest (`update.json.minisig`).

use std::collections::HashMap;

use serde_json::Value;

/// Every release file starts with this (`.github/workflows/build.yml`).
const PREFIX: &str = "Unisend-";
/// The checksums of a release's files, as `sha256sum` writes them, and its signature.
pub(crate) const SUMS: &str = "SHA256SUMS";
pub(crate) const SUMS_SIGNATURE: &str = "SHA256SUMS.minisig";

/// The public half of the release key; `scripts/sign-release.sh` and `scripts/release.sh` sign
/// with the secret half, kept outside the repository. Another key here cuts every installed copy
/// off from its updates. A build may name its own (`UNISEND_UPDATE_KEY`), for a fork or a test feed.
pub(crate) const KEY: &str = match option_env!("UNISEND_UPDATE_KEY") {
    Some(key) => key,
    None => "RWQPKgjufetKpvq9jUrK9SqPQtm9KCDOkniECoL/gsSG6IKaDQlmsNKL",
};

pub(crate) const UNSIGNED: &str = "the update is not signed by Unisend";

/// True to the letter, or an error: `signature` is the .minisig file of `body`, by `key`.
pub(crate) fn verify(key: &str, body: &[u8], signature: &[u8]) -> Result<(), &'static str> {
    let key = minisign_verify::PublicKey::from_base64(key).map_err(|_| UNSIGNED)?;
    let signature = std::str::from_utf8(signature).ok().and_then(|s| minisign_verify::Signature::decode(s).ok()).ok_or(UNSIGNED)?;
    key.verify(body, &signature, false).map_err(|_| UNSIGNED)
}

/// The end of this platform's file name, for `os` as `std::env::consts::OS` names it.
fn tail(os: &str) -> Option<&'static str> {
    match os {
        "linux" if cfg!(target_arch = "x86_64") => Some("-x86_64.AppImage"),
        "windows" if cfg!(target_arch = "x86_64") => Some("-windows-x64.zip"),
        "macos" => Some("-macos-universal.zip"),
        _ => None,
    }
}

/// The version in this platform's file name: "Unisend-0.2.0-x86_64.AppImage" is "0.2.0" on Linux.
/// None for any other name, and for one that could not be a plain file name.
pub(crate) fn version_of<'a>(name: &'a str, os: &str) -> Option<&'a str> {
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'));
    let version = name.strip_prefix(PREFIX).filter(|_| plain)?.strip_suffix(tail(os)?)?;
    version.starts_with(|c: char| c.is_ascii_digit()).then_some(version)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// The SHA-256 GitHub computed at upload, bare lowercase hex; "" where it published none.
    pub digest: String,
}

/// A release with all a desktop update needs, before its checksums were read.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub version: String,
    pub notes: String,
    pub file: Asset,
    pub sums: Asset,
    pub signature: Asset,
}

pub(crate) const MALFORMED: &str = "malformed release feed";

fn asset(a: &Value) -> Asset {
    let text = |key: &str| a[key].as_str().unwrap_or_default().to_owned();
    let digest = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default().to_ascii_lowercase();
    Asset { name: text("name"), url: text("browser_download_url"), size: a["size"].as_u64().unwrap_or(0), digest }
}

fn candidate(release: &Value, os: &str) -> Result<Option<Candidate>, &'static str> {
    if release["tag_name"].as_str().is_none_or(str::is_empty) {
        return Err(MALFORMED);
    }
    let assets: Vec<Asset> = release["assets"].as_array().map(|list| list.iter().map(asset).collect()).unwrap_or_default();
    let named = |name: &str| assets.iter().find(|a| a.name == name).cloned();
    let file = assets.iter().find(|a| version_of(&a.name, os).is_some());
    // A release whose jobs are still uploading, or one never signed, is not offered yet.
    let (Some(file), Some(sums), Some(signature)) = (file, named(SUMS), named(SUMS_SIGNATURE)) else { return Ok(None) };
    let version = version_of(&file.name, os).unwrap_or_default().to_owned();
    let notes = release["body"].as_str().unwrap_or_default().to_owned();
    Ok(Some(Candidate { version, notes, file: file.clone(), sums, signature }))
}

/// The newest release that counts in GitHub's list: drafts never, prereleases only with `beta`.
/// A later fix of an older version is higher in the list and hides nothing. Ok(None): nothing
/// for this platform is published, which is "up to date".
pub(crate) fn parse(body: &[u8], beta: bool, os: &str) -> Result<Option<Candidate>, &'static str> {
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(body) else { return Err(MALFORMED) };
    let mut newest: Option<Candidate> = None;
    for release in list.iter().filter(|r| r["draft"] != true && (beta || r["prerelease"] != true)) {
        if let Some(found) = candidate(release, os)?
            && newest.as_ref().is_none_or(|best| is_newer(&found.version, &best.version))
        {
            newest = Some(found);
        }
    }
    Ok(newest)
}

/// `sha256sum` output: lowercase hex by file name. Lines that are not "<64 hex>  <name>" are skipped.
pub(crate) fn sums(body: &[u8]) -> HashMap<String, String> {
    let text = String::from_utf8_lossy(body);
    text.lines()
        .filter_map(|line| {
            let (sum, name) = line.split_once(char::is_whitespace)?;
            let name = name.trim_start().trim_start_matches('*');
            (sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty()).then(|| (name.to_owned(), sum.to_ascii_lowercase()))
        })
        .collect()
}

/// The numbers of a version and what follows them: "v0.2.0-rc1" is ([0, 2, 0], "-rc1").
fn numeric_part(s: &str) -> Option<(Vec<u64>, &str)> {
    let t = s.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    let mut numbers = Vec::new();
    let mut rest = t;
    loop {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let Ok(n) = rest[..digits].parse() else { break };
        numbers.push(n);
        rest = &rest[digits..];
        match rest.strip_prefix('.') {
            Some(after) if after.starts_with(|c: char| c.is_ascii_digit()) => rest = after,
            _ => break,
        }
    }
    (!numbers.is_empty()).then_some((numbers, rest))
}

/// A prerelease suffix as (rank, number): alpha < beta and anything else < rc.
fn suffix_parts(suffix: &str) -> Option<(u8, u64)> {
    let lower = suffix.to_ascii_lowercase();
    let separator = |c: char| matches!(c, '-' | '.' | '_');
    let rest = lower.trim_start_matches(separator);
    let word = &rest[..rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_alphabetic()).len()];
    let number = rest[word.len()..].trim_start_matches(separator);
    let n = if number.is_empty() { 0 } else { number.parse().ok()? };
    let rank = match word {
        "a" | "alpha" => 1,
        "rc" => 3,
        _ => 2,
    };
    Some((rank, n))
}

/// Whether `remote` is a later version than `local`: by number first, then a release over its own
/// prerelease, then alpha, beta, rc. Something that is no version is never newer.
pub(crate) fn is_newer(remote: &str, local: &str) -> bool {
    let Some((r, r_suffix)) = numeric_part(remote) else { return false };
    let (l, l_suffix) = numeric_part(local).unwrap_or_default();
    if r != l {
        return r > l;
    }
    if l_suffix.is_empty() {
        return false;
    }
    r_suffix.is_empty() || matches!((suffix_parts(r_suffix), suffix_parts(l_suffix)), (Some(r), Some(l)) if r > l)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A key made for these tests only; its secret half was thrown away after signing the files
    /// in testdata/.
    pub(crate) const TEST_KEY: &str = include_str!("testdata/test.pub");
    pub(crate) const SIGNED: &[u8] = include_bytes!("testdata/SHA256SUMS");
    pub(crate) const SIGNATURE: &[u8] = include_bytes!("testdata/SHA256SUMS.minisig");

    fn release(version: &str, flag: &str, files: &[&str]) -> String {
        let assets: Vec<String> = files
            .iter()
            .map(|name| format!(r#"{{"name":"{name}","size":7,"digest":"sha256:ABCDEF","browser_download_url":"https://github.com/unisic/unisend/releases/download/v{version}/{name}"}}"#))
            .collect();
        format!(r#"{{"tag_name":"v{version}","{flag}":true,"body":"Notes of {version}","assets":[{}]}}"#, assets.join(","))
    }

    fn full(version: &str, flag: &str) -> String {
        release(version, flag, &[&format!("Unisend-{version}-x86_64.AppImage"), &format!("Unisend-{version}-windows-x64.zip"), &format!("Unisend-{version}-macos-universal.zip"), SUMS, SUMS_SIGNATURE, "update.json"])
    }

    #[test]
    fn only_this_platforms_plain_file_name_has_a_version() {
        assert_eq!(version_of("Unisend-0.2.0-x86_64.AppImage", "linux"), Some("0.2.0"));
        assert_eq!(version_of("Unisend-0.2.0-rc1-windows-x64.zip", "windows"), Some("0.2.0-rc1"));
        assert_eq!(version_of("Unisend-0.2.0-macos-universal.zip", "macos"), Some("0.2.0"));
        for (name, os) in [
            ("Unisend-0.2.0-x86_64.AppImage", "windows"),
            ("Unisend-0.2.0-x86_64.AppImage.zsync", "linux"),
            ("Unisend-0.2.0.apk", "linux"),
            ("unisend-0.2.0-x86_64.AppImage", "linux"),
            ("Unisend-latest-x86_64.AppImage", "linux"),
            ("Unisend-0.2.0/../../x-x86_64.AppImage", "linux"),
            ("Unisend-0.2.0 -x86_64.AppImage", "linux"),
            ("Unisend-0.2.0-x86_64.AppImage", "android"),
        ] {
            assert_eq!(version_of(name, os), None, "{name} on {os}");
        }
    }

    #[test]
    fn a_list_offers_the_newest_signed_release_with_this_platforms_file() {
        let list = format!("[{},{},{},{}]", full("1.4.0", "draft"), full("1.3.0-rc1", "prerelease"), full("1.2.0", "immutable"), full("1.1.0", "immutable"));
        let found = parse(list.as_bytes(), false, "linux").unwrap().unwrap();
        assert_eq!((found.version.as_str(), found.notes.as_str()), ("1.2.0", "Notes of 1.2.0"));
        assert_eq!((found.file.name.as_str(), found.file.digest.as_str(), found.file.size), ("Unisend-1.2.0-x86_64.AppImage", "abcdef", 7));
        assert!(found.sums.url.ends_with("/v1.2.0/SHA256SUMS") && found.signature.url.ends_with("/v1.2.0/SHA256SUMS.minisig"));
        assert_eq!(parse(list.as_bytes(), true, "windows").unwrap().unwrap().version, "1.3.0-rc1");
        assert_eq!(parse(b"[]", true, "linux"), Ok(None));
        // 0.2.1 came out after the prerelease of 0.3.0, so GitHub names it first.
        let list = format!("[{},{},{}]", full("0.2.1", "immutable"), full("0.3.0-beta", "prerelease"), full("0.2.0", "immutable"));
        assert_eq!(parse(list.as_bytes(), true, "macos").unwrap().unwrap().version, "0.3.0-beta");
        assert_eq!(parse(list.as_bytes(), false, "macos").unwrap().unwrap().version, "0.2.1");
    }

    #[test]
    fn a_release_still_uploading_or_unsigned_is_not_offered_yet() {
        let unsigned = release("0.3.0", "immutable", &["Unisend-0.3.0-x86_64.AppImage", "Unisend-0.3.0-windows-x64.zip", SUMS]);
        let no_mac = release("0.3.0", "immutable", &["Unisend-0.3.0-x86_64.AppImage", SUMS, SUMS_SIGNATURE]);
        let list = format!("[{unsigned},{}]", full("0.2.0", "immutable"));
        assert_eq!(parse(list.as_bytes(), false, "linux").unwrap().unwrap().version, "0.2.0");
        let list = format!("[{no_mac},{}]", full("0.2.0", "immutable"));
        assert_eq!(parse(list.as_bytes(), false, "linux").unwrap().unwrap().version, "0.3.0");
        assert_eq!(parse(list.as_bytes(), false, "macos").unwrap().unwrap().version, "0.2.0");
    }

    #[test]
    fn what_is_not_a_list_of_releases_is_malformed() {
        assert_eq!(parse(b"<html>", false, "linux"), Err(MALFORMED));
        assert_eq!(parse(br#"{"message":"Not Found"}"#, false, "linux"), Err(MALFORMED));
        assert_eq!(parse(br#"[{"assets":[]}]"#, true, "linux"), Err(MALFORMED));
    }

    #[test]
    fn checksums_are_read_as_sha256sum_writes_them() {
        let sum = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        let body = format!("{}  Unisend-0.2.0-x86_64.AppImage\n{sum} *Unisend-0.2.0-windows-x64.zip\nnot a line\n{}  short\n", sum.to_uppercase(), &sum[1..]);
        let read = sums(body.as_bytes());
        assert_eq!(read.len(), 2);
        assert_eq!(read["Unisend-0.2.0-x86_64.AppImage"], sum);
        assert_eq!(read["Unisend-0.2.0-windows-x64.zip"], sum);
    }

    #[test]
    fn only_the_keys_own_signature_of_the_very_bytes_counts() {
        assert_eq!(verify(TEST_KEY.trim(), SIGNED, SIGNATURE), Ok(()));
        assert_eq!(verify(KEY, SIGNED, SIGNATURE), Err(UNSIGNED), "the release key did not sign the test file");
        let tampered = String::from_utf8(SIGNED.to_vec()).unwrap().replacen('0', "1", 1);
        let text = std::str::from_utf8(SIGNATURE).unwrap();
        // The comment beside the signature is signed too.
        let swapped: Vec<&str> = text.lines().enumerate().map(|(i, line)| if i == 2 { "trusted comment: other" } else { line }).collect();
        let swapped = swapped.join("\n");
        for (body, signature) in [(tampered.as_bytes(), SIGNATURE), (SIGNED, swapped.as_bytes()), (SIGNED, b""), (SIGNED, b"<html>404</html>"), (SIGNED, &[0xff, 0xfe]), (b"", SIGNATURE)] {
            assert_eq!(verify(TEST_KEY.trim(), body, signature), Err(UNSIGNED));
        }
    }

    #[test]
    fn a_higher_number_is_newer_and_a_release_beats_its_prerelease() {
        assert!(is_newer("0.5.2", "0.5.1") && !is_newer("v0.5.1", "0.5.1") && !is_newer("0.5.0", "0.5.1"));
        assert!(is_newer("v0.10.0", "0.9.9") && is_newer("1.2.0", "1.2") && !is_newer("1.2", "1.2.0"));
        assert!(!is_newer("", "0.1.0") && !is_newer("latest", "0.1.0") && is_newer("0.1.0", "junk"));
        assert!(is_newer("0.3.0", "0.3.0-beta") && !is_newer("0.3.0-beta", "0.3.0"));
        assert!(is_newer("0.3.0-rc1", "0.3.0-beta2") && is_newer("0.3.0-beta2", "0.3.0-beta1") && is_newer("0.3.0-beta", "0.3.0-alpha"));
        assert!(!is_newer("0.3.0-beta", "0.3.0-beta"));
    }
}
