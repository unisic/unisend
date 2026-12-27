//! Updates outside any app store, signed with Unisend's minisign key (`feed::KEY`) and refused
//! unsigned. Every request is a plain GET without cookies or identifiers.
//!
//! Android: a manifest at a URL fixed at build time (`UNISEND_UPDATE_URL`, https only) names the
//! newest release, and `<URL>.minisig` signs it; without a URL nothing here runs and Settings shows
//! no updates. The APK is streamed to the app's files, checked against the manifest's SHA-256,
//! then handed to Android's PackageInstaller, which also refuses one signed with another key.
//! The manifest, e.g. a release asset at
//! `https://github.com/<owner>/<repo>/releases/latest/download/update.json`, or on any static host:
//! `{ "versionCode": 42, "versionName": "0.2.0", "url": "https://…/unisend-0.2.0.apk",
//! "sha256": "<64 hex>", "notes": "What changed" }`. `scripts/release.sh` writes and signs it.
//!
//! Desktop: the GitHub releases of Unisend (`feed`, `UNISEND_UPDATE_FEED` for another list), read
//! with the user agent "Unisend", which GitHub's API requires. A release's file is checked against
//! its signed SHA256SUMS, then installed in place (`desktop`) and used from the next start.
//!
//! The same checked download fetches the emoji fonts Settings offers (`emoji::SETS`).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use matrix_sdk::reqwest;
use serde::{Deserialize, Serialize};

pub(crate) mod feed;
#[cfg(not(target_os = "android"))]
mod desktop;
#[cfg(not(target_os = "android"))]
pub(crate) use desktop::{RESTARTED, init, restart, sweep};

const URL: Option<&str> = option_env!("UNISEND_UPDATE_URL");
const FEED: &str = match option_env!("UNISEND_UPDATE_FEED") {
    Some(url) => url,
    None => "https://api.github.com/repos/unisic/unisend/releases?per_page=30",
};
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Longest wait for the next piece of the APK; the whole download may take longer.
const STALL: Duration = Duration::from_secs(60);
/// Longest whole download: a server that trickles keeps no update busy past this.
const DOWNLOAD_TIME: Duration = Duration::from_secs(3600);
/// Largest manifest read; a real one is a few hundred bytes.
const MAX_MANIFEST: usize = 16 * 1024;
/// Largest release list read; GitHub's 30 releases with their notes are some 200 KB.
const MAX_FEED: usize = 4 << 20;
/// Largest SHA256SUMS and .minisig read: a few lines each.
const MAX_SUMS: usize = 64 * 1024;
const MAX_SIGNATURE: usize = 4 * 1024;
/// Largest APK accepted; a debug build is about 170 MB.
const MAX_APK: u64 = 400 << 20;
const MAX_NOTES: usize = 2000;
/// At most one automatic check in this many seconds.
const EVERY: u64 = 24 * 60 * 60;

/// The developer build (UNISEND_DEV=1 at compile time): a separate app that must never be offered the stable release.
pub(crate) const DEV: bool = option_env!("UNISEND_DEV").is_some();

/// Whether this build looks for updates: not the developer build, and on Android only with a manifest URL.
pub(crate) fn enabled() -> bool {
    !DEV && source().is_some()
}

/// What a check reads: the manifest on Android, the release list elsewhere.
fn source() -> Option<&'static str> {
    if cfg!(target_os = "android") { URL.filter(|u| https(u)) } else { Some(FEED).filter(|u| fetchable(u)) }
}

/// Where the check goes, for the user to read: its host.
pub(crate) fn host() -> String {
    source().and_then(|u| reqwest::Url::parse(u).ok()).and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
}

fn https(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| !h.is_empty()))
}

/// https, or plain http to this machine for a test feed.
fn fetchable(url: &str) -> bool {
    https(url) || reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "http" && u.host_str().is_some_and(super::is_local))
}

/// A release as the manifest names it, checked by `parse`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Release {
    pub version_code: u64,
    pub version_name: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
    /// Bytes of the file, as the release list gives it; 0 when unknown (the Android manifest).
    #[serde(default)]
    pub size: u64,
}

pub(crate) fn parse(raw: &[u8]) -> Result<Release> {
    let release: Release = serde_json::from_slice(raw)?;
    ensure!(release.version_code > 0, "the update has no version code");
    ensure!(https(&release.url), "the update is not offered over https");
    tidy(release)
}

fn tidy(mut release: Release) -> Result<Release> {
    let name = release.version_name.trim();
    ensure!(!name.is_empty() && name.len() <= 32 && !name.contains(char::is_control), "the update has no usable version name");
    release.version_name = name.to_owned();
    ensure!(release.sha256.len() == 64 && release.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "the update has no valid SHA-256");
    release.sha256.make_ascii_lowercase();
    release.notes = release.notes.trim().chars().take(MAX_NOTES).collect();
    Ok(release)
}

/// The user's choice and when the app last looked, kept beside the settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Prefs {
    /// Off until the user turns it on: nothing leaves the device for updates without a tap.
    #[serde(default)]
    pub auto: bool,
    /// Unix seconds of the last check, automatic or not.
    #[serde(default)]
    pub last_check: u64,
    /// Desktop: test releases (GitHub prereleases) count too.
    #[serde(default)]
    pub beta: bool,
}

impl Prefs {
    fn path(dir: &Path) -> PathBuf {
        dir.join("update.json")
    }

    pub fn load(dir: &Path) -> Self {
        std::fs::read(Self::path(dir)).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        let written = serde_json::to_vec(self).map_err(std::io::Error::other).and_then(|raw| std::fs::write(Self::path(dir), raw));
        if let Err(e) = written {
            log::warn!("update settings: {e}");
        }
    }

    /// An automatic check is due: on, and never checked or a day since. A clock set back counts as due.
    pub fn due(&self, now: u64) -> bool {
        self.auto && (self.last_check == 0 || now < self.last_check || now - self.last_check >= EVERY)
    }
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What the update did, for the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The installed version is the newest.
    Latest,
    Found(Release),
    CheckFailed(String),
    /// Percent of the APK downloaded.
    Progress(u8),
    /// The system has the APK; it may ask the user to confirm.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    Installing,
    /// Desktop: the new version is in place and starts with the next launch.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Installed,
    Failed(String),
}

/// Where downloads go; emptied whenever the backend starts.
pub(super) fn folder(dir: &Path) -> PathBuf {
    dir.join("update")
}

fn without_url(e: reqwest::Error) -> reqwest::Error {
    e.without_url()
}

/// The response, refused when redirects ended anywhere but https (or this machine, for tests).
async fn get(http: &reqwest::Client, url: &str) -> Result<reqwest::Response> {
    let response = http.get(url).send().await.map_err(without_url)?.error_for_status().map_err(without_url)?;
    let end = response.url();
    ensure!(end.scheme() == "https" || end.host_str().is_some_and(super::is_local), "the download was redirected off https");
    Ok(response)
}

/// A small file whole, at most `max` bytes. GitHub's API refuses a request without a user agent:
/// `named` sends "Unisend", the same for every copy.
async fn small(http: &reqwest::Client, url: &str, max: usize, named: bool) -> Result<Vec<u8>> {
    let request = http.get(url);
    let request = if named { request.header(reqwest::header::USER_AGENT, "Unisend") } else { request };
    let mut response = tokio::time::timeout(MANIFEST_TIMEOUT, async {
        let response = request.send().await.map_err(without_url)?.error_for_status().map_err(without_url)?;
        let end = response.url();
        ensure!(end.scheme() == "https" || end.host_str().is_some_and(super::is_local), "the download was redirected off https");
        Ok::<_, anyhow::Error>(response)
    })
    .await??;
    let mut body = Vec::new();
    while let Some(chunk) = tokio::time::timeout(MANIFEST_TIMEOUT, response.chunk()).await?.map_err(without_url)? {
        ensure!(body.len() + chunk.len() <= max, "the update list is too large");
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The release the manifest names when it is newer than `installed`, else `None`. The manifest
/// counts only with its signature by `key` at `<url>.minisig`.
pub(super) async fn check(http: &reqwest::Client, url: &str, key: &str, installed: u64) -> Result<Option<Release>> {
    let body = small(http, url, MAX_MANIFEST, false).await?;
    let signature = small(http, &format!("{url}.minisig"), MAX_SIGNATURE, false).await.context(feed::UNSIGNED)?;
    feed::verify(key, &body, &signature).map_err(anyhow::Error::msg)?;
    let release = parse(&body)?;
    Ok((release.version_code > installed).then_some(release))
}

/// The newest release in the list at `url` for `os` when it is newer than `installed`, with the
/// file's SHA-256 out of its SHA256SUMS signed by `key`, else `None`.
pub(super) async fn check_feed(http: &reqwest::Client, url: &str, key: &str, beta: bool, os: &str, installed: &str) -> Result<Option<Release>> {
    let body = small(http, url, MAX_FEED, true).await?;
    let Some(found) = feed::parse(&body, beta, os).map_err(anyhow::Error::msg)? else { return Ok(None) };
    if !feed::is_newer(&found.version, installed) {
        return Ok(None);
    }
    for asset in [&found.file, &found.sums, &found.signature] {
        ensure!(fetchable(&asset.url), "the update is not offered over https");
    }
    let sums = small(http, &found.sums.url, MAX_SUMS, false).await?;
    let signature = small(http, &found.signature.url, MAX_SIGNATURE, false).await?;
    feed::verify(key, &sums, &signature).map_err(anyhow::Error::msg)?;
    let sha256 = feed::sums(&sums).remove(&found.file.name).context("the signed checksums do not list the update")?;
    // GitHub's own record of the upload, where it keeps one, must agree with the signed list.
    ensure!(found.file.digest.is_empty() || found.file.digest == sha256, "the update does not match its signed checksum");
    let release = Release { version_code: 0, version_name: found.version, url: found.file.url, sha256, notes: found.notes, size: found.file.size };
    tidy(release).map(Some)
}

/// Streams the APK to `to` and checks its SHA-256; `to` is removed when anything fails.
#[cfg(any(target_os = "android", test))]
pub(super) async fn download(http: &reqwest::Client, release: &Release, to: &Path, progress: impl FnMut(u8)) -> Result<()> {
    file(http, &release.url, &release.sha256, MAX_APK, to, progress).await
}

/// Streams `url`, at most `max` bytes, to `to` and checks it against `sha256` (lowercase hex);
/// `to` is removed when anything fails.
pub(super) async fn file(http: &reqwest::Client, url: &str, sha256: &str, max: u64, to: &Path, progress: impl FnMut(u8)) -> Result<()> {
    let done = match tokio::time::timeout(DOWNLOAD_TIME, fetch(http, url, sha256, max, to, progress)).await {
        Ok(done) => done,
        Err(_) => Err(anyhow::anyhow!("the download took too long")),
    };
    if done.is_err() {
        let _ = std::fs::remove_file(to);
    }
    done
}

async fn fetch(http: &reqwest::Client, url: &str, sha256: &str, max: u64, to: &Path, mut progress: impl FnMut(u8)) -> Result<()> {
    let mut response = tokio::time::timeout(STALL, get(http, url)).await??;
    let total = response.content_length();
    if total.is_some_and(|n| n > max) {
        bail!("the file is too large");
    }
    // Small blocking writes on the runtime: each is one network chunk into the page cache.
    let mut file = std::fs::File::create(to)?;
    let mut hash = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let (mut got, mut shown) = (0u64, None);
    while let Some(chunk) = tokio::time::timeout(STALL, response.chunk()).await?.map_err(without_url)? {
        got += chunk.len() as u64;
        ensure!(got <= max, "the file is too large");
        hash.update(&chunk);
        file.write_all(&chunk)?;
        if let Some(total) = total.filter(|&n| n > 0) {
            let percent = (got * 100 / total).min(100) as u8;
            if shown != Some(percent) {
                shown = Some(percent);
                progress(percent);
            }
        }
    }
    file.sync_all()?;
    let sum: String = hash.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(sum == sha256, "the download does not match its SHA-256");
    Ok(())
}

/// Checks for a newer release than the one installed, as `Ev::Update`.
pub(super) async fn run_check(http: reqwest::Client, ev: tokio::sync::mpsc::Sender<super::Ev>, beta: bool) {
    let found = match source() {
        Some(url) if cfg!(target_os = "android") => match installed() {
            Some(installed) => check(&http, url, feed::KEY, installed).await,
            None => Err(anyhow::anyhow!("the installed version is unknown")),
        },
        Some(url) => check_feed(&http, url, feed::KEY, beta, std::env::consts::OS, env!("CARGO_PKG_VERSION")).await,
        None => Err(anyhow::anyhow!("updates are not available in this build")),
    };
    let step = match found {
        Ok(Some(release)) => Step::Found(release),
        Ok(None) => Step::Latest,
        Err(e) => Step::CheckFailed(format!("{e:#}")),
    };
    let _ = ev.send(super::Ev::Update(step)).await;
}

/// Downloads `release`, checks it and puts it in place of this copy, for the next start.
#[cfg(not(target_os = "android"))]
pub(super) async fn run_install(http: reqwest::Client, ev: tokio::sync::mpsc::Sender<super::Ev>, dir: PathBuf, release: Release) {
    let progress = |p| {
        let _ = ev.try_send(super::Ev::Update(Step::Progress(p)));
    };
    let step = match install_here(&http, &folder(&dir), &release, progress).await {
        Ok(()) => Step::Installed,
        Err(e) => Step::Failed(format!("{e:#}")),
    };
    let _ = ev.send(super::Ev::Update(step)).await;
}

#[cfg(not(target_os = "android"))]
async fn install_here(http: &reqwest::Client, folder: &Path, release: &Release, progress: impl FnMut(u8)) -> Result<()> {
    let place = desktop::place().context("this copy cannot update itself; update it the way you installed it")?;
    std::fs::create_dir_all(folder)?;
    let to = desktop::download_to(place, folder);
    let max = if release.size > 0 { release.size } else { MAX_APK };
    file(http, &release.url, &release.sha256, max, &to, progress).await?;
    let (place, from, unpack_in) = (place.clone(), to.clone(), folder.to_owned());
    let done = tokio::task::spawn_blocking(move || desktop::install(&place, &from, &unpack_in)).await.map_err(anyhow::Error::msg).and_then(|r| r);
    let _ = std::fs::remove_file(&to);
    let _ = std::fs::remove_dir_all(folder.join("unpacked"));
    done
}

/// Downloads `release`, checks it and gives it to the system to install; the file goes either way.
#[cfg(target_os = "android")]
pub(super) async fn run_install(http: reqwest::Client, ev: tokio::sync::mpsc::Sender<super::Ev>, dir: PathBuf, release: Release) {
    // A name per download: an aborted one may still write a chunk before it stops.
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let folder = folder(&dir);
    let apk = folder.join(format!("unisend-{}.apk", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    // Progress may be dropped when the UI lags; the outcome below never is.
    let progress = |p| {
        let _ = ev.try_send(super::Ev::Update(Step::Progress(p)));
    };
    let step = match std::fs::create_dir_all(&folder) {
        Err(e) => Step::Failed(e.to_string()),
        Ok(()) => match download(&http, &release, &apk, progress).await {
            Err(e) => Step::Failed(format!("{e:#}")),
            Ok(()) => {
                // The session keeps its own copy, so the download is not needed after this.
                let given = java::install(&apk);
                let _ = std::fs::remove_file(&apk);
                match given {
                    Ok(()) => Step::Installing,
                    Err(e) => Step::Failed(e),
                }
            }
        },
    };
    let _ = ev.send(super::Ev::Update(step)).await;
}

/// What a PackageInstaller status code means, for the user.
#[cfg(target_os = "android")]
fn status_text(status: i32, message: &str) -> String {
    use crate::i18n::t;
    match status {
        3 => t!("canceled").to_owned(),
        // STATUS_FAILURE_CONFLICT: most often an APK signed with another key.
        5 => t!("signed with a different key than the installed app").to_owned(),
        4 | 7 => t!("Android cannot install this file on this phone").to_owned(),
        6 => t!("not enough storage").to_owned(),
        _ if message.is_empty() => t!("Android did not install it").to_owned(),
        _ => message.to_owned(),
    }
}

/// The installed version code; `None` off Android or when it cannot be read.
fn installed() -> Option<u64> {
    java::version_code()
}

pub(crate) use java::{allow_install, can_install};

#[cfg(target_os = "android")]
mod java {
    use std::ffi::c_void;
    use std::path::Path;

    use gpui_platform_android::android::jni as helpers;
    use jni::objects::{JObject, JValue};

    const CLASS: &str = "dev.gpui.beeper.Update";

    pub(super) fn version_code() -> Option<u64> {
        let code = helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            env.call_static_method(&class, jni::jni_str!("versionCode"), jni::jni_sig!("(Landroid/app/Activity;)J"), &[JValue::Object(&activity)])
                .and_then(|v| v.j())
                .map_err(|e| crate::java_error(env, e))
        });
        code.map_err(|e| log::warn!("version code: {e}")).ok().and_then(|c| u64::try_from(c).ok()).filter(|&c| c > 0)
    }

    pub(crate) fn can_install() -> bool {
        let can = helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            env.call_static_method(&class, jni::jni_str!("canInstall"), jni::jni_sig!("(Landroid/app/Activity;)Z"), &[JValue::Object(&activity)])
                .and_then(|v| v.z())
                .map_err(|e| crate::java_error(env, e))
        });
        can.map_err(|e| log::warn!("can install: {e}")).unwrap_or(false)
    }

    pub(crate) fn allow_install() {
        let opened = helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            env.call_static_method(&class, jni::jni_str!("allowInstall"), jni::jni_sig!("(Landroid/app/Activity;)V"), &[JValue::Object(&activity)])
                .map(|_| ())
                .map_err(|e| crate::java_error(env, e))
        });
        if let Err(e) = opened {
            log::warn!("allow install: {e}");
        }
    }

    pub(super) fn install(apk: &Path) -> Result<(), String> {
        helpers::with_env(|env| {
            let activity = helpers::activity(env)?;
            let class = helpers::find_app_class(env, CLASS)?;
            let path = env.new_string(apk.to_string_lossy()).map_err(|e| e.to_string())?;
            let why = env
                .call_static_method(
                    &class,
                    jni::jni_str!("install"),
                    jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&activity), JValue::Object(&path)],
                )
                .and_then(|v| v.l())
                .map_err(|e| crate::java_error(env, e))?;
            if why.is_null() { Ok(()) } else { Err(helpers::get_string(env, &why)) }
        })
    }

    /// # Safety
    /// Called by the JVM with a valid string reference.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn Java_dev_gpui_beeper_Update_nativeFailed(_env: *mut c_void, _class: *mut c_void, status: i32, message: *mut c_void) {
        let Ok(message) = helpers::with_env(|env| {
            let obj = unsafe { JObject::from_raw(env, message as jni::sys::jobject) };
            Ok(helpers::get_string(env, &obj))
        }) else {
            return;
        };
        super::super::update_failed(super::status_text(status, &message));
    }
}

#[cfg(not(target_os = "android"))]
mod java {
    pub(super) fn version_code() -> Option<u64> {
        None
    }

    /// This copy's files are the user's to replace.
    pub(crate) fn can_install() -> bool {
        super::desktop::place().is_some()
    }

    pub(crate) fn allow_install() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUM: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn manifest(url: &str, sum: &str) -> String {
        format!(r#"{{"versionCode": 7, "versionName": " 0.2.0 ", "url": "{url}", "sha256": "{sum}", "notes": " Faster. "}}"#)
    }

    #[test]
    fn a_manifest_is_checked_before_it_is_believed() {
        let ok = parse(manifest("https://example.org/m.apk", &SUM.to_uppercase()).as_bytes()).unwrap();
        assert_eq!(ok, Release { version_code: 7, version_name: "0.2.0".into(), url: "https://example.org/m.apk".into(), sha256: SUM.into(), notes: "Faster.".into(), size: 0 });
        assert!(parse(manifest("http://example.org/m.apk", SUM).as_bytes()).is_err(), "plain http");
        assert!(parse(manifest("file:///sdcard/m.apk", SUM).as_bytes()).is_err());
        assert!(parse(manifest("https://", SUM).as_bytes()).is_err(), "no host");
        assert!(parse(manifest("https://example.org/m.apk", &SUM[1..]).as_bytes()).is_err(), "short sum");
        assert!(parse(manifest("https://example.org/m.apk", &SUM.replace('9', "g")).as_bytes()).is_err(), "not hex");
        assert!(parse(br#"{"versionCode": 0, "versionName": "1", "url": "https://a.b/c", "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}"#).is_err());
        assert!(parse(br#"{"versionCode": -1, "versionName": "1", "url": "https://a.b/c", "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}"#).is_err());
        assert!(parse(br#"{"versionCode": 3, "versionName": "", "url": "https://a.b/c", "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}"#).is_err());
        let long = format!(r#"{{"versionCode": 3, "versionName": "1", "url": "https://a.b/c", "sha256": "{SUM}", "notes": "{}"}}"#, "x".repeat(5000));
        assert_eq!(parse(long.as_bytes()).unwrap().notes.len(), MAX_NOTES);
        assert!(https("https://github.com/o/r/releases/latest/download/update.json") && !https("HTTP://a.b/c") && !https("not a url"));
    }

    #[test]
    fn checks_at_most_once_a_day_and_only_when_on() {
        assert!(!Prefs::default().due(1_000), "off until turned on");
        let mut prefs = Prefs { auto: true, ..Prefs::default() };
        assert!(prefs.due(1_000), "never checked");
        prefs.last_check = 1_000;
        assert!(!prefs.due(1_000 + EVERY - 1));
        assert!(prefs.due(1_000 + EVERY));
        assert!(prefs.due(999), "clock set back");
        prefs.auto = false;
        assert!(!prefs.due(1_000 + 10 * EVERY));
        assert_eq!(serde_json::from_str::<Prefs>("{}").unwrap(), Prefs::default(), "missing fields default to off");
    }

    /// Answers each GET of a path in `files` with its body, others with 404, over plain http on
    /// this machine; the base URL.
    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        serve_with(|_| files)
    }

    /// As `serve`, with files that may name the server's own base URL.
    fn serve_with(files: impl FnOnce(&str) -> Vec<(&'static str, Vec<u8>)>) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let files = files(&base);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = [0; 4096];
                let n = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]);
                let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                let head = |status: &str, len: usize| format!("HTTP/1.1 {status}\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n");
                let _ = match files.iter().find(|(p, _)| *p == path) {
                    Some((_, body)) => stream.write_all(head("200 OK", body.len()).as_bytes()).and_then(|()| stream.write_all(body)),
                    None => stream.write_all(head("404 Not Found", 0).as_bytes()),
                };
            }
        });
        base
    }

    #[tokio::test]
    async fn a_download_is_kept_only_when_its_hash_matches() {
        let body = b"test".repeat(50_000);
        let sum: String = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &body).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let url = serve(vec![("/unisend.apk", body.clone())]) + "/unisend.apk";
        let dir = std::env::temp_dir().join(format!("unisend-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let to = dir.join("unisend.apk");
        let http = reqwest::Client::new();
        let mut release = Release { version_code: 2, version_name: "2".into(), url, sha256: sum, notes: String::new(), size: 0 };
        let mut seen = Vec::new();
        download(&http, &release, &to, |p| seen.push(p)).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), body);
        assert!(seen.windows(2).all(|w| w[0] < w[1]) && seen.last() == Some(&100), "{seen:?}");

        release.sha256 = SUM.into();
        let e = download(&http, &release, &to, |_| {}).await.unwrap_err();
        assert!(format!("{e:#}").contains("SHA-256"), "{e:#}");
        assert!(!to.exists(), "a file that does not match is removed");

        let _ = std::fs::remove_dir_all(&dir);
    }

    const MANIFEST: &[u8] = include_bytes!("update/testdata/update.json");
    const MANIFEST_SIGNATURE: &[u8] = include_bytes!("update/testdata/update.json.minisig");

    #[tokio::test]
    async fn a_manifest_counts_only_with_its_signature() {
        let key = feed::tests::TEST_KEY.trim();
        let http = reqwest::Client::new();
        let signed = serve(vec![("/update.json", MANIFEST.to_vec()), ("/update.json.minisig", MANIFEST_SIGNATURE.to_vec())]) + "/update.json";
        assert_eq!(check(&http, &signed, key, 6).await.unwrap().map(|r| r.version_code), Some(7));
        assert_eq!(check(&http, &signed, key, 7).await.unwrap(), None, "same version is not an update");
        let e = check(&http, &signed, feed::KEY, 6).await.unwrap_err();
        assert!(format!("{e:#}").contains(feed::UNSIGNED), "another key: {e:#}");

        let unsigned = serve(vec![("/update.json", MANIFEST.to_vec())]) + "/update.json";
        assert!(format!("{:#}", check(&http, &unsigned, key, 6).await.unwrap_err()).contains(feed::UNSIGNED));
        let mut changed = MANIFEST.to_vec();
        changed[16] = b'9';
        let tampered = serve(vec![("/update.json", changed), ("/update.json.minisig", MANIFEST_SIGNATURE.to_vec())]) + "/update.json";
        assert!(format!("{:#}", check(&http, &tampered, key, 6).await.unwrap_err()).contains(feed::UNSIGNED));
    }

    /// A GitHub release list on this machine, with the release's files beside it; the list's URL.
    fn feed_server(file: &'static str, digest: &str, sums: &[u8], signature: &[u8]) -> String {
        let (sums, signature, digest) = (sums.to_vec(), signature.to_vec(), digest.to_owned());
        serve_with(move |base| {
            let list = format!(
                r#"[{{"tag_name": "v0.0.1", "draft": false, "prerelease": false, "body": " Notes ", "assets": [
                {{"name": "{file}", "browser_download_url": "{base}/{file}", "size": 4, "digest": "{digest}"}},
                {{"name": "SHA256SUMS", "browser_download_url": "{base}/SHA256SUMS", "size": 1}},
                {{"name": "SHA256SUMS.minisig", "browser_download_url": "{base}/SHA256SUMS.minisig", "size": 1}}]}}]"#
            );
            vec![("/releases", list.into_bytes()), ("/SHA256SUMS", sums), ("/SHA256SUMS.minisig", signature), ("/Unisend-0.0.1-x86_64.AppImage", b"test".to_vec())]
        }) + "/releases"
    }

    #[tokio::test]
    async fn a_desktop_release_counts_only_with_its_signed_checksum() {
        let key = feed::tests::TEST_KEY.trim();
        let http = reqwest::Client::new();
        let (name, sums, signature) = ("Unisend-0.0.1-x86_64.AppImage", feed::tests::SIGNED, feed::tests::SIGNATURE);
        let list = feed_server(name, &format!("sha256:{}", SUM.to_uppercase()), sums, signature);
        let found = check_feed(&http, &list, key, false, "linux", "0.0.0").await.unwrap().unwrap();
        assert_eq!((found.version_name.as_str(), found.sha256.as_str(), found.size, found.notes.as_str(), found.version_code), ("0.0.1", SUM, 4, "Notes", 0));
        assert!(found.url.ends_with(name));
        let to = std::env::temp_dir().join(format!("unisend-feed-{}", std::process::id()));
        file(&http, &found.url, &found.sha256, found.size, &to, |_| {}).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"test");
        let _ = std::fs::remove_file(&to);
        assert_eq!(check_feed(&http, &list, key, false, "linux", "0.0.1").await.unwrap(), None, "same version");
        assert_eq!(check_feed(&http, &list, key, false, "windows", "0.0.0").await.unwrap(), None, "no file for this platform");

        let e = check_feed(&http, &list, feed::KEY, false, "linux", "0.0.0").await.unwrap_err();
        assert!(format!("{e:#}").contains(feed::UNSIGNED), "another key: {e:#}");
        let other = SUM.replace('9', "8");
        let lying = feed_server(name, &format!("sha256:{other}"), sums, signature);
        let e = check_feed(&http, &lying, key, false, "linux", "0.0.0").await.unwrap_err();
        assert!(format!("{e:#}").contains("signed checksum"), "GitHub disagrees: {e:#}");
        let mut changed = sums.to_vec();
        changed[0] = b'8';
        let tampered = feed_server(name, "", &changed, signature);
        assert!(format!("{:#}", check_feed(&http, &tampered, key, false, "linux", "0.0.0").await.unwrap_err()).contains(feed::UNSIGNED));
        let unlisted = feed_server("Unisend-0.0.1-x86_64.AppImage", "", b"", signature);
        assert!(check_feed(&http, &unlisted, key, false, "linux", "0.0.0").await.is_err());
    }

}
