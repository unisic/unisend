//! Installing a desktop update in place, as unisic does: the AppImage is replaced by one rename,
//! a macOS bundle by the new one, and a plain install (`install.sh`'s `~/.local/bin`, the Windows
//! zip's folder) gets its binaries renamed over, out of the checked download. A copy in a folder
//! the user cannot write (a system package) is left to whatever installed it. Nothing restarts by
//! itself: a chat app may hold a draft, an upload or a recording, so the user taps Restart.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

/// Set for the copy a restart starts: it waits for the old one to let go of the data directory
/// instead of handing over to it (`instance::claim`).
pub(crate) const RESTARTED: &str = "BEEPER_GPUI_RESTARTED";
const UNPACK_TIME: Duration = Duration::from_secs(600);
/// The binary of the AppImage and of the plain installs; `install.sh` puts the sign-in browser beside it.
const BINARIES: [&str; 2] = ["beeper-gpui-weblogin", if cfg!(windows) { "beeper-gpui.exe" } else { "beeper-gpui" }];

/// Where this copy is installed, as it can be replaced.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Place {
    /// The AppImage file this process runs from.
    AppImage(PathBuf),
    /// The folder of a plain binary, with the binary's own path.
    Binary { dir: PathBuf, exe: PathBuf },
    /// The macOS bundle this process runs from.
    Bundle(PathBuf),
}

static PLACE: OnceLock<Option<Place>> = OnceLock::new();

/// Reads the place once, at start: after an update replaced the binary, the running one's own path
/// names a deleted file on Linux.
pub(crate) fn init() {
    PLACE.get_or_init(detect);
}

pub(crate) fn place() -> Option<&'static Place> {
    PLACE.get_or_init(detect).as_ref()
}

fn detect() -> Option<Place> {
    let exe = std::env::current_exe().ok()?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    let place = if let Some(image) = appimage_of(std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"), &exe) {
        Place::AppImage(image)
    } else if cfg!(target_os = "macos") {
        Place::Bundle(bundle_of(&exe)?)
    } else {
        Place::Binary { dir: exe.parent()?.to_owned(), exe }
    };
    writable_place(&place).then_some(place)
}

/// The file to replace and its folder must be the user's to write; the new file lands beside the
/// old one, for one rename.
fn writable_place(place: &Place) -> bool {
    let both = |path: &Path| writable(path) && path.parent().is_some_and(writable);
    match place {
        Place::AppImage(image) => image.is_file() && both(image),
        Place::Binary { dir, exe } => writable(dir) && writable(exe),
        Place::Bundle(bundle) => both(bundle),
    }
}

/// The AppImage this process runs from. $APPIMAGE alone is not enough: a child of another
/// AppImage inherits it, and that file is not ours to replace. The binary must sit in the mounted
/// $APPDIR as well.
fn appimage_of(appimage: Option<OsString>, appdir: Option<OsString>, exe: &Path) -> Option<PathBuf> {
    let image = PathBuf::from(appimage.filter(|v| !v.is_empty())?);
    let dir = appdir.filter(|v| !v.is_empty())?;
    let inside = fs::canonicalize(&dir).is_ok_and(|dir| exe.starts_with(dir));
    inside.then(|| fs::canonicalize(&image).unwrap_or(image))
}

/// The bundle of a binary at <x>.app/Contents/MacOS/<binary>.
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let bundle = macos.parent()?.parent()?;
    (macos.ends_with("Contents/MacOS") && bundle.extension().is_some_and(|e| e == "app")).then(|| bundle.to_owned())
}

#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc_access(c.as_ptr()) })
}

#[cfg(unix)]
unsafe fn libc_access(path: *const std::ffi::c_char) -> bool {
    unsafe extern "C" {
        fn access(path: *const std::ffi::c_char, mode: std::ffi::c_int) -> std::ffi::c_int;
    }
    // W_OK is 2 on Linux and macOS.
    unsafe { access(path, 2) == 0 }
}

/// Windows ACLs do not show in the readonly bit: a folder like Program Files is tried for real.
/// A file, such as the running exe, which Windows keeps locked, needs only to not be read-only:
/// it is renamed aside, which its folder allows.
#[cfg(not(unix))]
fn writable(path: &Path) -> bool {
    if !path.is_dir() {
        return fs::metadata(path).is_ok_and(|m| !m.permissions().readonly());
    }
    let probe = path.join(format!(".unisend-probe-{}", std::process::id()));
    fs::File::create(&probe).is_ok() && fs::remove_file(&probe).is_ok()
}

/// Where the download goes: beside the AppImage, for one rename; else the update folder.
pub(crate) fn download_to(place: &Place, folder: &Path) -> PathBuf {
    match place {
        Place::AppImage(image) => image.with_file_name(".Unisend-update.part"),
        _ => folder.join("Unisend-update"),
    }
}

/// Puts the checked download `pkg` in place of this copy. Blocking: an unpack may take seconds.
pub(crate) fn install(place: &Place, pkg: &Path, folder: &Path) -> Result<()> {
    match place {
        Place::AppImage(image) => {
            set_executable(pkg, Some(image))?;
            fs::rename(pkg, image).context("cannot replace the AppImage")
        }
        Place::Binary { dir, exe } => {
            let unpacked = folder.join("unpacked");
            let _ = fs::remove_dir_all(&unpacked);
            fs::create_dir_all(&unpacked)?;
            unpack(pkg, &unpacked)?;
            let from = if cfg!(windows) { unpacked.clone() } else { unpacked.join("squashfs-root/usr/bin") };
            let main = from.join(BINARIES[1]);
            if !main.is_file() {
                bail!("the download holds no Unisend binary");
            }
            // The helper first: a new binary with an old helper still signs in, the other way round may not.
            let helper = from.join(BINARIES[0]);
            if helper.is_file() && dir.join(BINARIES[0]).exists() {
                put(&helper, &dir.join(BINARIES[0]))?;
            }
            put(&main, exe)
        }
        Place::Bundle(bundle) => swap_bundle(pkg, bundle),
    }
}

/// Copies `from` beside `to` and renames it over: `to` is never missing or half written. A running
/// binary cannot be written over on Windows but can be renamed: it moves aside to `<name>.old`,
/// which `sweep` removes at the next start.
fn put(from: &Path, to: &Path) -> Result<()> {
    let name = to.file_name().context("no file name")?.to_string_lossy();
    let part = to.with_file_name(format!(".{name}.part"));
    let _ = fs::remove_file(&part);
    fs::copy(from, &part).with_context(|| format!("cannot write beside {name}"))?;
    // On disk before the rename: a power cut after it must not leave an empty binary.
    fs::File::options().write(true).open(&part).and_then(|f| f.sync_all())?;
    set_executable(&part, Some(to))?;
    if cfg!(windows) {
        let old = to.with_file_name(format!("{name}.old"));
        let _ = fs::remove_file(&old);
        if to.exists() {
            fs::rename(to, &old).with_context(|| format!("cannot move {name} aside"))?;
        }
        if let Err(e) = fs::rename(&part, to) {
            let _ = fs::rename(&old, to);
            let _ = fs::remove_file(&part);
            return Err(e).with_context(|| format!("cannot replace {name}"));
        }
        return Ok(());
    }
    fs::rename(&part, to).map_err(|e| {
        let _ = fs::remove_file(&part);
        e
    })
    .with_context(|| format!("cannot replace {name}"))
}

/// The macOS install: the checked zip unpacks beside the bundle, the old bundle moves aside, the
/// new one takes its name and the old one goes. The running copy keeps its mapped binary.
fn swap_bundle(pkg: &Path, bundle: &Path) -> Result<()> {
    let parent = bundle.parent().context("the app has no folder")?;
    // Hidden from the Finder while they last.
    let (unpacked, old) = (parent.join(".Unisend-update.d"), parent.join(".Unisend-old.app"));
    let _ = fs::remove_dir_all(&unpacked);
    let _ = fs::remove_dir_all(&old);
    fs::create_dir(&unpacked)?;
    let done = unpack(pkg, &unpacked).and_then(|()| {
        let new = unpacked.join("Unisend.app");
        if !new.join("Contents/MacOS").join(BINARIES[1]).is_file() {
            bail!("the download holds no Unisend.app");
        }
        fs::rename(bundle, &old).context("cannot move the app aside")?;
        if let Err(e) = fs::rename(&new, bundle) {
            let _ = fs::rename(&old, bundle);
            return Err(e).context("cannot replace the app");
        }
        Ok(())
    });
    let _ = fs::remove_dir_all(&unpacked);
    let _ = fs::remove_dir_all(&old);
    done
}

/// The AppImage unpacks itself, without FUSE, and only its binaries; the Windows zip goes through
/// the system's own tar (bsdtar, which refuses entries that climb out with ".."); the macOS zip
/// through ditto, which made it and keeps the bundle's modes and signature.
fn unpack_command(pkg: &Path) -> Command {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let mut cmd = Command::new(root.join("System32").join("tar.exe"));
        cmd.arg("-xf").arg(pkg);
        cmd
    } else if cfg!(target_os = "macos") {
        let mut cmd = Command::new("/usr/bin/ditto");
        cmd.args(["-x", "-k"]).arg(pkg).arg(".");
        cmd
    } else {
        let mut cmd = Command::new(pkg);
        cmd.arg("--appimage-extract").arg("usr/bin/*");
        cmd
    }
}

/// Unpacks `pkg` into `dir`, within ten minutes.
fn unpack(pkg: &Path, dir: &Path) -> Result<()> {
    if !cfg!(any(windows, target_os = "macos")) {
        set_executable(pkg, None)?;
    }
    let mut cmd = unpack_command(pkg);
    cmd.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let end = Instant::now() + UNPACK_TIME;
    let mut tries = 0;
    let mut child = loop {
        match cmd.spawn() {
            Ok(child) => break child,
            // ETXTBSY: another thread's child still holds the file open for writing, between
            // its fork and its exec.
            Err(e) if e.raw_os_error() == Some(26) && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e).context("cannot unpack the download"),
        }
    };
    loop {
        let failed = match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => bail!("unpacking the download ended with {status}"),
            Ok(None) if Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Ok(None) => anyhow::anyhow!("unpacking the download took too long"),
            Err(e) => anyhow::Error::new(e).context("cannot watch the unpacking"),
        };
        let _ = child.kill();
        let _ = child.wait();
        return Err(failed);
    }
}

/// Exec bits, over the target's own mode when there is one.
fn set_executable(file: &Path, like: Option<&Path>) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = like.and_then(|like| fs::metadata(like).ok()).map_or(0o755, |m| m.permissions().mode());
        fs::set_permissions(file, fs::Permissions::from_mode(mode & 0o777 | 0o111))?;
    }
    let _ = (file, like);
    Ok(())
}

/// What an update cut short left beside this copy, and the binary Windows moved aside. Once at start.
pub(crate) fn sweep() {
    match place() {
        Some(Place::AppImage(image)) => drop(fs::remove_file(image.with_file_name(".Unisend-update.part"))),
        Some(Place::Binary { dir, .. }) => {
            for name in BINARIES {
                let _ = fs::remove_file(dir.join(format!(".{name}.part")));
                keep_or_remove(&dir.join(format!("{name}.old")), &dir.join(name));
            }
        }
        Some(Place::Bundle(bundle)) => {
            if let Some(parent) = bundle.parent() {
                let _ = fs::remove_dir_all(parent.join(".Unisend-update.d"));
                keep_or_remove(&parent.join(".Unisend-old.app"), bundle);
            }
        }
        None => {}
    }
}

/// An update cut off between moving `target` aside to `old` and putting the new one in its
/// place leaves only `old`: it goes back. Otherwise `old` is a leftover and goes.
fn keep_or_remove(old: &Path, target: &Path) {
    if !old.exists() {
        return;
    }
    if !target.exists() {
        let _ = fs::rename(old, target);
    } else if old.is_dir() {
        let _ = fs::remove_dir_all(old);
    } else {
        let _ = fs::remove_file(old);
    }
}

/// Starts the installed version; the caller quits right after. The new copy waits until this one
/// has let go of the data directory. On Linux systemd-run, where there is one, puts it in a scope
/// of its own: a desktop launch runs in a unit whose processes systemd ends when this one quits.
/// False when nothing started: the app then stays up.
pub(crate) fn restart() -> bool {
    let Some(place) = place() else { return false };
    let exe = match place {
        Place::AppImage(image) => image.clone(),
        Place::Binary { exe, .. } => exe.clone(),
        Place::Bundle(bundle) => bundle.join("Contents/MacOS/beeper-gpui"),
    };
    let command = |program: &Path, args: &[&std::ffi::OsStr]| {
        let mut cmd = Command::new(program);
        cmd.args(args).env(RESTARTED, "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd
    };
    if cfg!(target_os = "linux") && let Some(run) = find_program("systemd-run") {
        let args = ["--user", "--scope", "--collect", "--quiet", "--"].map(std::ffi::OsStr::new);
        let mut args = args.to_vec();
        args.push(exe.as_os_str());
        // The scope runs the app itself, so an early end is systemd-run failing, not the app.
        if let Ok(mut child) = command(&run, &args).spawn() {
            std::thread::sleep(Duration::from_secs(1));
            match child.try_wait() {
                Ok(Some(status)) if !status.success() => log::warn!("restart: systemd-run ended with {status}"),
                _ => return true,
            }
        }
    }
    command(&exe, &[]).spawn().map_err(|e| log::warn!("restart: {e}")).is_ok()
}

fn find_program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(name)).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("unisend-desktop-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn only_the_appimage_this_binary_runs_from_is_ours() {
        let dir = scratch("appimage");
        let (image, mount) = (dir.join("Unisend.AppImage"), dir.join("mount"));
        fs::write(&image, b"x").unwrap();
        fs::create_dir_all(mount.join("usr/bin")).unwrap();
        let exe = mount.join("usr/bin/beeper-gpui");
        let found = appimage_of(Some(image.clone().into()), Some(mount.clone().into()), &exe);
        assert_eq!(found, Some(image.clone()));
        assert_eq!(appimage_of(Some(image.clone().into()), Some(mount.into()), Path::new("/usr/bin/beeper-gpui")), None, "a child of another AppImage");
        assert_eq!(appimage_of(Some(image.into()), None, &exe), None);
        assert_eq!(appimage_of(Some("".into()), Some("x".into()), &exe), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_bundle_is_found_from_its_binary() {
        assert_eq!(bundle_of(Path::new("/Applications/Unisend.app/Contents/MacOS/beeper-gpui")), Some(PathBuf::from("/Applications/Unisend.app")));
        assert_eq!(bundle_of(Path::new("/usr/local/bin/beeper-gpui")), None);
        assert_eq!(bundle_of(Path::new("/x/Unisend/Contents/MacOS/beeper-gpui")), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_moved_aside_comes_back_when_its_place_is_empty() {
        let dir = scratch("old");
        let (old, target) = (dir.join("beeper-gpui.old"), dir.join("beeper-gpui"));
        fs::write(&old, "previous").unwrap();
        keep_or_remove(&old, &target);
        assert_eq!(fs::read_to_string(&target).unwrap(), "previous");
        fs::write(&old, "leftover").unwrap();
        keep_or_remove(&old, &target);
        assert!(!old.exists() && fs::read_to_string(&target).unwrap() == "previous");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_binary_is_renamed_over_and_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("put");
        let (from, to) = (dir.join("new"), dir.join("beeper-gpui"));
        fs::write(&from, b"new").unwrap();
        fs::write(&to, b"old").unwrap();
        fs::set_permissions(&to, fs::Permissions::from_mode(0o750)).unwrap();
        put(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert_eq!(fs::metadata(&to).unwrap().permissions().mode() & 0o777, 0o751);
        assert!(!dir.join(".beeper-gpui.part").exists());
        assert!(writable(&dir) && !writable(Path::new("/proc/1/mem")));
        let _ = fs::remove_dir_all(dir);
    }

    /// The AppImage runtime's own extraction, played by a script that answers as it does.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_plain_install_takes_the_binaries_out_of_the_appimage() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("plain");
        let (bin, folder) = (dir.join("bin"), dir.join("update"));
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&folder).unwrap();
        for name in BINARIES {
            fs::write(bin.join(name), b"old").unwrap();
            fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let pkg = folder.join("Unisend-update");
        let script = "#!/bin/sh\n[ \"$1\" = --appimage-extract ] && [ \"$2\" = 'usr/bin/*' ] || exit 3\nmkdir -p squashfs-root/usr/bin\necho new > squashfs-root/usr/bin/beeper-gpui\necho helper > squashfs-root/usr/bin/beeper-gpui-weblogin\n";
        fs::write(&pkg, script).unwrap();
        let place = Place::Binary { dir: bin.clone(), exe: bin.join("beeper-gpui") };
        install(&place, &pkg, &folder).unwrap();
        assert_eq!(fs::read_to_string(bin.join("beeper-gpui")).unwrap(), "new\n");
        assert_eq!(fs::read_to_string(bin.join("beeper-gpui-weblogin")).unwrap(), "helper\n");

        fs::write(&pkg, "#!/bin/sh\nexit 0\n").unwrap();
        let e = install(&place, &pkg, &folder).unwrap_err();
        assert!(format!("{e:#}").contains("no Unisend binary"), "{e:#}");
        assert_eq!(fs::read_to_string(bin.join("beeper-gpui")).unwrap(), "new\n", "a failed update leaves the binary");
        let _ = fs::remove_dir_all(dir);
    }

    /// A published AppImage through both Linux installs:
    /// `UNISEND_TEST_APPIMAGE=<Unisend-*.AppImage> cargo test --lib -- --ignored real_appimage`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a released AppImage"]
    fn a_real_appimage_installs_both_ways() {
        let real = PathBuf::from(std::env::var_os("UNISEND_TEST_APPIMAGE").expect("UNISEND_TEST_APPIMAGE"));
        let dir = scratch("real");
        let (bin, folder) = (dir.join("bin"), dir.join("update"));
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(bin.join("beeper-gpui"), b"old").unwrap();
        fs::write(bin.join("beeper-gpui-weblogin"), b"old").unwrap();
        let pkg = folder.join("Unisend-update");
        fs::copy(&real, &pkg).unwrap();
        install(&Place::Binary { dir: bin.clone(), exe: bin.join("beeper-gpui") }, &pkg, &folder).unwrap();
        for name in BINARIES {
            let got = fs::read(bin.join(name)).unwrap();
            assert!(got.starts_with(b"\x7fELF") && got.len() > 1 << 20, "{name} is the released binary");
        }

        let image = dir.join("Unisend.AppImage");
        fs::write(&image, b"old").unwrap();
        let place = Place::AppImage(image.clone());
        let part = download_to(&place, &folder);
        fs::copy(&real, &part).unwrap();
        install(&place, &part, &folder).unwrap();
        assert_eq!(fs::read(&image).unwrap(), fs::read(&real).unwrap());
        assert!(!part.exists());
        let _ = fs::remove_dir_all(dir);
    }
}
