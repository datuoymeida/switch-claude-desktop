//! Installing the app into Applications (macOS).
//!
//! A downloaded app is easily left uninstalled without anyone noticing. Opened straight
//! from its disk image it runs from that image, or, while macOS still treats it as freshly
//! downloaded, from a temporary copy macOS makes of it ("App Translocation"). A drag into
//! Applications that misses its target copies nothing and says nothing. In every case the
//! copy in use disappears once the image is ejected or the Mac restarts, and the app looks
//! deleted. So the window shows where the app runs from when that is not an Applications
//! folder, and installs it there itself.

use anyhow::{Context, Result};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::fsutil;

/// The bundle identifier `scripts/bundle-macos.sh` gives the app.
pub const BUNDLE_ID: &str = "local.app-switch-claude";

/// Where the running app lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// In an Applications folder.
    Installed,
    /// On a mounted volume: normally the disk image the app came in.
    Volume,
    /// In the temporary copy macOS runs a downloaded app from until it has been moved.
    Translocated,
    /// In some other folder, such as Downloads or a build folder.
    Elsewhere(PathBuf),
}

/// The app bundle that `exe`, a running program, belongs to; `None` for a program that
/// does not run from a bundle (`cargo run`, say).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_bundle = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app";
    is_bundle.then(|| bundle.to_path_buf())
}

/// The Applications folders an install tries, best first: the shared one, then the user's
/// own for an account that may not write to the shared one.
pub fn applications_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/Applications")];
    dirs.extend(home.map(|home| home.join("Applications")));
    dirs
}

/// Where the app bundle at `bundle` lives.
pub fn classify(bundle: &Path, home: Option<&Path>) -> Location {
    if bundle
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Location::Translocated;
    }
    let mut installed = applications_dirs(home);
    // The shared Applications folder as reached through the data volume.
    installed.push(PathBuf::from("/System/Volumes/Data/Applications"));
    if installed.iter().any(|dir| bundle.starts_with(dir)) {
        return Location::Installed;
    }
    if bundle.starts_with("/Volumes") {
        return Location::Volume;
    }
    Location::Elsewhere(bundle.parent().map(Path::to_path_buf).unwrap_or_default())
}

/// The bundle this program runs from and where it lives, when it is an app on macOS.
pub fn running() -> Option<(PathBuf, Location)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let bundle = bundle_of(&std::env::current_exe().ok()?)?;
    let location = classify(&bundle, dirs::home_dir().as_deref());
    Some((bundle, location))
}

/// Copy the app bundle at `bundle` into the first of `targets` that accepts it, replacing an
/// older copy of the app there. Returns the installed bundle.
///
/// The copy leaves out the quarantine flag macOS puts on downloads. Every launch of a
/// flagged copy outside the folder it was moved to by the user would again run from a
/// temporary location, which is the very problem being fixed; and this copy is made on the
/// user's request by the app they have already allowed to run.
pub fn install(bundle: &Path, targets: &[PathBuf]) -> Result<PathBuf> {
    let name = bundle
        .file_name()
        .context("Không xác định được tên ứng dụng.")?;
    for dir in targets {
        if let Some(installed) = install_into(bundle, dir, name)? {
            return Ok(installed);
        }
    }
    let tried: Vec<String> = targets
        .iter()
        .map(|dir| dir.display().to_string())
        .collect();
    anyhow::bail!("Không có quyền chép ứng dụng vào {}.", tried.join(" hay "))
}

/// Put the app bundle at `new_bundle` in the place of the running bundle at `running`, for an
/// update. The running bundle is moved aside to [`previous_copy`] rather than deleted: the
/// process still runs from it, and the new version removes it once it has started.
pub fn replace_running(new_bundle: &Path, running: &Path) -> Result<()> {
    let dir = running
        .parent()
        .context("Không xác định được thư mục của ứng dụng.")?;
    let name = running
        .file_name()
        .context("Không xác định được tên ứng dụng.")?;
    let staging = dir.join(hidden(name, "installing"));
    fsutil::remove_any(&staging)?;
    if let Err(error) = fs::create_dir(&staging) {
        return Err(not_allowed(error, dir));
    }
    let swapped = copy_verified(new_bundle, &staging).and_then(|()| {
        let previous = previous_copy(running);
        fsutil::remove_any(&previous)?;
        fs::rename(running, &previous).map_err(|error| not_allowed(error, dir))?;
        if let Err(error) = fs::rename(&staging, running) {
            let _ = fs::rename(&previous, running);
            return Err(not_allowed(error, dir));
        }
        Ok(())
    });
    if swapped.is_err() {
        let _ = fsutil::remove_any(&staging);
    }
    swapped
}

/// Where an update keeps the copy it replaced, next to `path`, until the new version runs.
pub fn previous_copy(path: &Path) -> PathBuf {
    path.with_file_name(hidden(path.file_name().unwrap_or_default(), "previous"))
}

/// An error about changing `dir`, worded for the case macOS or the account forbids it.
fn not_allowed(error: io::Error, dir: &Path) -> anyhow::Error {
    if error.kind() == io::ErrorKind::PermissionDenied {
        anyhow::anyhow!(
            "Không có quyền thay ứng dụng trong {}. Nếu macOS hỏi, hãy cho phép AppSwitchClaude ở \
             Cài đặt hệ thống → Quyền riêng tư & Bảo mật → Quản lý ứng dụng, rồi thử lại.",
            dir.display()
        )
    } else {
        anyhow::Error::new(error)
            .context(format!("Không thay được ứng dụng trong {}", dir.display()))
    }
}

/// Install into `dir`. `Ok(None)` when this account may not write there.
fn install_into(bundle: &Path, dir: &Path, name: &OsStr) -> Result<Option<PathBuf>> {
    let target = dir.join(name);
    if same_file(bundle, &target) {
        return Ok(Some(target));
    }
    if let Err(error) = fs::create_dir_all(dir) {
        return refused_or(error, dir);
    }
    let staging = dir.join(hidden(name, "installing"));
    // Left over from an install that was interrupted.
    fsutil::remove_any(&staging)?;
    if let Err(error) = fs::create_dir(&staging) {
        return refused_or(error, dir);
    }
    let installed = copy_verified(bundle, &staging).and_then(|()| replace(&staging, &target));
    if installed.is_err() {
        let _ = fsutil::remove_any(&staging);
    }
    installed.map(Some)
}

fn refused_or(error: io::Error, dir: &Path) -> Result<Option<PathBuf>> {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Ok(None),
        _ => Err(error).with_context(|| format!("Không mở được {}", dir.display())),
    }
}

/// Copy the bundle into the existing, empty `staging` folder and check the result.
pub(crate) fn copy_verified(bundle: &Path, staging: &Path) -> Result<()> {
    // ditto keeps everything a code signature covers; `--noqtn` leaves out the quarantine
    // flag (see `install`).
    run(Command::new("/usr/bin/ditto")
        .arg("--noqtn")
        .arg(bundle)
        .arg(staging))
    .context("Không chép được ứng dụng")?;
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(staging))
    .context("Bản chép của ứng dụng không còn nguyên vẹn")
}

/// Put `staging` in the place of `target`, which may hold an older copy of the app.
fn replace(staging: &Path, target: &Path) -> Result<PathBuf> {
    let name = target.file_name().unwrap_or_default();
    let old = target.with_file_name(hidden(name, "old"));
    let had_old_copy = fs::symlink_metadata(target).is_ok();
    if had_old_copy {
        fsutil::remove_any(&old)?;
        fs::rename(target, &old)
            .with_context(|| format!("Không thay được bản cũ ở {}", target.display()))?;
    }
    if let Err(error) = fs::rename(staging, target) {
        if had_old_copy {
            let _ = fs::rename(&old, target);
        }
        return Err(error)
            .with_context(|| format!("Không đặt được ứng dụng vào {}", target.display()));
    }
    if had_old_copy {
        let _ = fsutil::remove_any(&old);
    }
    Ok(target.to_path_buf())
}

/// A hidden sibling name used while installing, such as `.AppSwitchClaude.app.old`.
pub(crate) fn hidden(name: &OsStr, purpose: &str) -> String {
    format!(".{}.{purpose}", name.to_string_lossy())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Run `command`; its error output becomes the error.
pub(crate) fn run(command: &mut Command) -> Result<()> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("Không chạy được {:?}", command.get_program()))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    let detail = detail.trim();
    // Some tools print nothing when they fail; the exit status is all there is then.
    if detail.is_empty() {
        anyhow::bail!("{:?} báo lỗi ({})", command.get_program(), output.status)
    }
    anyhow::bail!("{detail}")
}

/// Open the installed copy at `installed` once this process has exited (the account store
/// admits one copy of the app at a time), then eject the disk images that hold the app, so
/// that the installed copy is the one left to open.
#[cfg(unix)]
pub fn relaunch_when_done(installed: &Path) -> Result<()> {
    relaunch_after(std::process::id(), installed, &images_holding_this_app())
}

/// Once process `pid` has exited, open the app at `app` and eject the volumes in `eject`,
/// from a background process that outlives the caller.
#[cfg(unix)]
pub fn relaunch_after(pid: u32, app: &Path, eject: &[PathBuf]) -> Result<()> {
    use std::os::unix::process::CommandExt;

    // Gives up after a minute rather than open a second copy next to a running one.
    const SCRIPT: &str = r#"
pid=$1 app=$2
shift 2
tries=0
while /bin/kill -0 "$pid" 2>/dev/null; do
    tries=$((tries + 1))
    [ "$tries" -gt 300 ] && exit 1
    /bin/sleep 0.2
done
/usr/bin/open -n "$app"
for volume in "$@"; do
    /usr/bin/hdiutil detach -quiet "$volume" >/dev/null 2>&1
done
exit 0
"#;
    Command::new("/bin/sh")
        .arg("-c")
        .arg(SCRIPT)
        .arg("relaunch")
        .arg(pid.to_string())
        .arg(app)
        .args(eject)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Its own process group: it must outlive this process.
        .process_group(0)
        .spawn()
        .context("Không tự mở lại được ứng dụng")?;
    Ok(())
}

/// Mount points of the disk images that hold a copy of this app.
#[cfg(unix)]
fn images_holding_this_app() -> Vec<PathBuf> {
    let Ok(output) = Command::new("/usr/bin/hdiutil")
        .arg("info")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    mount_points(&String::from_utf8_lossy(&output.stdout))
        .into_iter()
        .filter(|mount| holds_this_app(mount))
        .collect()
}

/// The mount points in the output of `hdiutil info`.
#[cfg_attr(not(unix), allow(dead_code))]
fn mount_points(hdiutil_info: &str) -> Vec<PathBuf> {
    hdiutil_info
        .lines()
        .filter_map(|line| line.find("\t/Volumes/").map(|at| &line[at + 1..]))
        .map(|mount| PathBuf::from(mount.trim_end()))
        .collect()
}

/// Whether the top level of `folder` holds an app with this app's bundle identifier.
#[cfg_attr(not(unix), allow(dead_code))]
fn holds_this_app(folder: &Path) -> bool {
    app_in(folder).is_some()
}

/// The app with this app's bundle identifier at the top level of `folder`.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn app_in(folder: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(folder).ok()?;
    entries.flatten().map(|entry| entry.path()).find(|path| {
        path.extension().is_some_and(|ext| ext == "app")
            && fs::read(path.join("Contents").join("Info.plist")).is_ok_and(|plist| {
                plist
                    .windows(BUNDLE_ID.len())
                    .any(|window| window == BUNDLE_ID.as_bytes())
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_bundle_of_a_running_program() {
        assert_eq!(
            bundle_of(Path::new(
                "/Volumes/AppSwitchClaude/AppSwitchClaude.app/Contents/MacOS/AppSwitchClaude"
            )),
            Some(PathBuf::from(
                "/Volumes/AppSwitchClaude/AppSwitchClaude.app"
            ))
        );
        // `cargo run` and other programs outside a bundle.
        assert_eq!(
            bundle_of(Path::new(
                "/Users/me/project/target/debug/app-switch-claude"
            )),
            None
        );
        assert_eq!(
            bundle_of(Path::new("/Users/me/Thing.app/Contents/Resources/tool")),
            None
        );
        assert_eq!(bundle_of(Path::new("/x")), None);
    }

    #[test]
    fn tells_where_the_app_runs_from() {
        let home = Some(Path::new("/Users/me"));
        let at = |path: &str| classify(Path::new(path), home);
        assert_eq!(at("/Applications/AppSwitchClaude.app"), Location::Installed);
        assert_eq!(
            at("/Applications/Tools/AppSwitchClaude.app"),
            Location::Installed
        );
        assert_eq!(
            at("/System/Volumes/Data/Applications/AppSwitchClaude.app"),
            Location::Installed
        );
        assert_eq!(
            at("/Users/me/Applications/AppSwitchClaude.app"),
            Location::Installed
        );
        assert_eq!(
            at("/Volumes/AppSwitchClaude/AppSwitchClaude.app"),
            Location::Volume
        );
        assert_eq!(
            at("/Volumes/AppSwitchClaude 1/AppSwitchClaude.app"),
            Location::Volume
        );
        assert_eq!(
            at("/private/var/folders/gg/x/T/AppTranslocation/0A1B-2C3D/d/AppSwitchClaude.app"),
            Location::Translocated
        );
        assert_eq!(
            at("/Users/me/Downloads/AppSwitchClaude.app"),
            Location::Elsewhere(PathBuf::from("/Users/me/Downloads"))
        );
        // Names that only look like an Applications folder.
        assert_eq!(
            at("/Applications Old/AppSwitchClaude.app"),
            Location::Elsewhere(PathBuf::from("/Applications Old"))
        );
        assert_eq!(
            at("/Users/me/Applications2/AppSwitchClaude.app"),
            Location::Elsewhere(PathBuf::from("/Users/me/Applications2"))
        );
    }

    #[test]
    fn tries_the_shared_applications_folder_first() {
        assert_eq!(
            applications_dirs(Some(Path::new("/Users/me"))),
            [
                PathBuf::from("/Applications"),
                PathBuf::from("/Users/me/Applications")
            ]
        );
        assert_eq!(applications_dirs(None), [PathBuf::from("/Applications")]);
    }

    #[test]
    fn reads_mount_points_from_hdiutil() {
        let info = "framework       : 681.120.1\n\
                    ================================================\n\
                    image-path      : /Users/me/Downloads/AppSwitchClaude.dmg\n\
                    /dev/disk4\tGUID_partition_scheme\t\n\
                    /dev/disk4s1\t41504653-0000-11AA-AA11-00306543ECAC\t/Volumes/AppSwitchClaude 1\n\
                    /dev/disk6s1\tApple_HFS\t/Volumes/Other\n";
        assert_eq!(
            mount_points(info),
            [
                PathBuf::from("/Volumes/AppSwitchClaude 1"),
                PathBuf::from("/Volumes/Other")
            ]
        );
    }

    #[test]
    fn recognises_a_folder_holding_this_app() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!holds_this_app(tmp.path()));
        let contents = tmp.path().join("Something.app").join("Contents");
        fs::create_dir_all(&contents).unwrap();
        fs::write(
            contents.join("Info.plist"),
            "<string>com.example.other</string>",
        )
        .unwrap();
        assert!(!holds_this_app(tmp.path()));
        fs::write(
            contents.join("Info.plist"),
            format!("<string>{BUNDLE_ID}</string>"),
        )
        .unwrap();
        assert!(holds_this_app(tmp.path()));
    }

    /// Installing, with a real signed bundle (macOS only: it needs ditto and codesign).
    #[cfg(target_os = "macos")]
    mod on_macos {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// An ad-hoc signed app bundle around a copy of /usr/bin/true.
        fn signed_bundle(dir: &Path, marker: &str) -> PathBuf {
            let bundle = dir.join("AppSwitchClaude.app");
            let macos = bundle.join("Contents").join("MacOS");
            fs::create_dir_all(&macos).unwrap();
            fs::copy("/usr/bin/true", macos.join("AppSwitchClaude")).unwrap();
            fs::write(
                bundle.join("Contents").join("Info.plist"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                     <key>CFBundleIdentifier</key><string>{BUNDLE_ID}</string>\
                     <key>CFBundleExecutable</key><string>AppSwitchClaude</string>\
                     <key>CFBundleShortVersionString</key><string>{marker}</string>\
                     </dict></plist>"
                ),
            )
            .unwrap();
            let signed = Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&bundle)
                .output()
                .unwrap();
            assert!(signed.status.success(), "{signed:?}");
            bundle
        }

        fn version(bundle: &Path) -> String {
            fs::read_to_string(bundle.join("Contents").join("Info.plist")).unwrap()
        }

        fn has_quarantine(path: &Path) -> bool {
            let listing = Command::new("/usr/bin/xattr")
                .arg("-r")
                .arg(path)
                .output()
                .unwrap();
            String::from_utf8_lossy(&listing.stdout).contains("com.apple.quarantine")
        }

        fn leftovers(dir: &Path) -> Vec<String> {
            fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with('.'))
                .collect()
        }

        #[test]
        fn installs_a_copy_that_runs_without_the_download_flag() {
            let tmp = tempfile::tempdir().unwrap();
            let source = signed_bundle(&tmp.path().join("image"), "new");
            // As on a downloaded disk image.
            let flagged = Command::new("/usr/bin/xattr")
                .args(["-w", "com.apple.quarantine", "0281;00000000;Chrome;"])
                .arg(&source)
                .status()
                .unwrap();
            assert!(flagged.success());
            assert!(has_quarantine(&source));

            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            let installed = install(&source, std::slice::from_ref(&apps)).unwrap();

            assert_eq!(installed, apps.join("AppSwitchClaude.app"));
            assert!(version(&installed).contains("new"));
            assert!(!has_quarantine(&installed));
            let verified = Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(&installed)
                .status()
                .unwrap();
            assert!(verified.success());
            assert!(leftovers(&apps).is_empty(), "{:?}", leftovers(&apps));
            // The source is only copied.
            assert!(version(&source).contains("new"));
        }

        #[test]
        fn replaces_an_older_copy() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            signed_bundle(&apps, "old");
            let source = signed_bundle(&tmp.path().join("image"), "new");

            let installed = install(&source, std::slice::from_ref(&apps)).unwrap();
            assert!(version(&installed).contains("new"));
            assert!(leftovers(&apps).is_empty(), "{:?}", leftovers(&apps));
        }

        #[test]
        fn falls_back_to_the_users_own_folder() {
            let tmp = tempfile::tempdir().unwrap();
            let shared = tmp.path().join("Applications");
            fs::create_dir(&shared).unwrap();
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o555)).unwrap();
            let own = tmp.path().join("home").join("Applications");
            let source = signed_bundle(&tmp.path().join("image"), "new");

            let installed = install(&source, &[shared.clone(), own.clone()]);
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(installed.unwrap(), own.join("AppSwitchClaude.app"));
            assert!(fs::read_dir(&shared).unwrap().next().is_none());
        }

        #[test]
        fn says_so_when_no_folder_accepts_it() {
            let tmp = tempfile::tempdir().unwrap();
            let shared = tmp.path().join("Applications");
            fs::create_dir(&shared).unwrap();
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o555)).unwrap();
            let source = signed_bundle(&tmp.path().join("image"), "new");

            let result = install(&source, std::slice::from_ref(&shared));
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
            let error = format!("{:#}", result.unwrap_err());
            assert!(error.contains("Không có quyền chép"), "{error}");
        }

        #[test]
        fn a_broken_copy_is_not_installed_and_the_old_one_stays() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            signed_bundle(&apps, "old");
            let source = signed_bundle(&tmp.path().join("image"), "new");
            // Damage the source after signing: its signature no longer matches.
            fs::write(
                source
                    .join("Contents")
                    .join("MacOS")
                    .join("AppSwitchClaude"),
                b"x",
            )
            .unwrap();

            let error = format!(
                "{:#}",
                install(&source, std::slice::from_ref(&apps)).unwrap_err()
            );
            assert!(error.contains("không còn nguyên vẹn"), "{error}");
            assert!(version(&apps.join("AppSwitchClaude.app")).contains("old"));
            assert!(leftovers(&apps).is_empty(), "{:?}", leftovers(&apps));
        }

        /// Waits for a process to end, opens an app, ejects a disk image: run with
        /// `cargo test --lib relaunch -- --ignored`.
        #[test]
        #[ignore = "opens an app and mounts a disk image in the user's session"]
        fn relaunches_after_the_process_has_exited_and_ejects_the_image() {
            let tmp = tempfile::tempdir().unwrap();
            // A stand-in app that records its own start.
            let marker = tmp.path().join("started");
            let app = tmp.path().join("RelaunchMarker.app");
            let macos = app.join("Contents").join("MacOS");
            fs::create_dir_all(&macos).unwrap();
            fs::write(
                app.join("Contents").join("Info.plist"),
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                 <key>CFBundleIdentifier</key><string>local.app-switch-claude.relaunch-test</string>\
                 <key>CFBundleExecutable</key><string>RelaunchMarker</string>\
                 <key>CFBundlePackageType</key><string>APPL</string>\
                 </dict></plist>",
            )
            .unwrap();
            let program = macos.join("RelaunchMarker");
            fs::write(
                &program,
                format!("#!/bin/sh\ndate > '{}'\n", marker.display()),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();

            // A disk image to eject.
            let content = tmp.path().join("content");
            fs::create_dir(&content).unwrap();
            fs::write(content.join("file"), "x").unwrap();
            let image = tmp.path().join("relaunch-test.dmg");
            let volume_name = format!("ASC-relaunch-test-{}", std::process::id());
            let created = Command::new("/usr/bin/hdiutil")
                .args([
                    "create",
                    "-quiet",
                    "-format",
                    "UDRO",
                    "-volname",
                    &volume_name,
                ])
                .arg("-srcfolder")
                .arg(&content)
                .arg(&image)
                .status()
                .unwrap();
            assert!(created.success());
            let attached = Command::new("/usr/bin/hdiutil")
                .args(["attach", "-quiet", "-nobrowse"])
                .arg(&image)
                .status()
                .unwrap();
            assert!(attached.success());
            let volume = PathBuf::from("/Volumes").join(&volume_name);
            assert!(volume.join("file").exists());

            // The process to wait for.
            let mut waited_for = Command::new("/bin/sleep").arg("2").spawn().unwrap();
            relaunch_after(waited_for.id(), &app, std::slice::from_ref(&volume)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(800));
            assert!(
                !marker.exists(),
                "the app was opened before the process ended"
            );
            waited_for.wait().unwrap();

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !(marker.exists() && !volume.exists()) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            let still_mounted = volume.exists();
            if still_mounted {
                let _ = Command::new("/usr/bin/hdiutil")
                    .arg("detach")
                    .arg(&volume)
                    .status();
            }
            assert!(marker.exists(), "the app was not opened");
            assert!(!still_mounted, "the disk image was not ejected");
            let _ = Command::new(
                "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister",
            )
            .arg("-u")
            .arg(&app)
            .status();
        }

        #[test]
        fn an_update_replaces_the_running_copy_and_keeps_it_aside() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            let running = signed_bundle(&apps, "old");
            let new = signed_bundle(&tmp.path().join("image"), "new");

            replace_running(&new, &running).unwrap();
            assert!(version(&running).contains("new"));
            let previous = previous_copy(&running);
            assert_eq!(previous, apps.join(".AppSwitchClaude.app.previous"));
            assert!(version(&previous).contains("old"));
            assert!(!apps.join(".AppSwitchClaude.app.installing").exists());
        }

        #[test]
        fn a_broken_update_leaves_the_running_copy_alone() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            let running = signed_bundle(&apps, "old");
            let new = signed_bundle(&tmp.path().join("image"), "new");
            fs::write(
                new.join("Contents").join("MacOS").join("AppSwitchClaude"),
                b"x",
            )
            .unwrap();

            assert!(replace_running(&new, &running).is_err());
            assert!(version(&running).contains("old"));
            assert!(!previous_copy(&running).exists());
            assert!(leftovers(&apps).is_empty(), "{:?}", leftovers(&apps));
        }

        #[test]
        fn installing_the_installed_copy_changes_nothing() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            let bundle = signed_bundle(&apps, "same");
            assert_eq!(
                install(&bundle, std::slice::from_ref(&apps)).unwrap(),
                bundle
            );
            assert!(version(&bundle).contains("same"));
        }
    }
}
