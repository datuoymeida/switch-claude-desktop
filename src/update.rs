//! Updating the app from the project's GitHub releases, when the user asks for it.
//!
//! "Cập nhật ứng dụng" asks GitHub for the latest release. When it is newer than this build,
//! the file for this platform is downloaded, checked against the SHA-256 digest GitHub
//! publishes for it, and put in the place of the running app, which starts again as the
//! new version. The copy it replaced is kept aside until then (see [`finish_update`]).
//! This is the only time the app goes online, and it sends nothing about the user.
//!
//! Downloads go through the operating system's own `curl` (part of macOS, and of Windows
//! since Windows 10 version 1803), which uses the system's certificate store; the app
//! carries no TLS code of its own.
//!
//! What the check proves: the file is the one published on the repository's release page,
//! fetched over HTTPS. The release files carry no developer certificate, so whoever can
//! publish releases on the repository can publish an update.

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::fsutil;
use crate::install;

/// The latest published release, from GitHub's API.
pub const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/datuoymeida/switch-claude-desktop/releases/latest";

/// The version of this build.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The largest download accepted; the release files are 1 to 25 MB.
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

/// A release version, `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    /// Reads `1.2.3` or `v1.2.3`. Anything else, pre-releases included, is not a version
    /// this app updates to.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            if digits {
                part.parse::<u64>().ok()
            } else {
                None
            }
        });
        let version = Version {
            major: parts.next()??,
            minor: parts.next()??,
            patch: parts.next()??,
        };
        parts.next().is_none().then_some(version)
    }

    /// The version of this build.
    pub fn current() -> Self {
        Self::parse(CURRENT_VERSION).expect("the crate version has the form x.y.z")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hexadecimal.
    pub sha256: String,
}

/// The latest release and its file for this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub asset: Asset,
}

/// The release file this platform installs from.
pub fn asset_name() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("AppSwitchClaude.dmg")
    } else if cfg!(windows) {
        Some("AppSwitchClaude.exe")
    } else {
        None
    }
}

/// What the running copy is installed as: its app bundle on macOS, its program file on
/// Windows. `None` where it cannot update itself (`cargo run`, other systems).
pub fn running_target() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        install::running().map(|(bundle, _)| bundle)
    } else if cfg!(windows) {
        std::env::current_exe().ok()
    } else {
        None
    }
}

/// Whether this copy of the app can update itself.
pub fn supported() -> bool {
    asset_name().is_some() && running_target().is_some()
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// `sha256:<hex>`, computed by GitHub when the file was uploaded.
    #[serde(default)]
    digest: Option<String>,
}

/// Read GitHub's description of a release and pick the file named `asset_name`.
pub fn parse_release(json: &[u8], asset_name: &str) -> Result<Release> {
    let release: ApiRelease =
        serde_json::from_slice(json).context("GitHub trả về dữ liệu không đọc được")?;
    ensure!(
        !release.draft && !release.prerelease,
        "Bản {} chưa phải bản phát hành chính thức.",
        release.tag_name
    );
    let version = Version::parse(&release.tag_name)
        .with_context(|| format!("Bản phát hành mới nhất mang số lạ: {}", release.tag_name))?;
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == asset_name)
        .with_context(|| format!("Bản {version} không có file {asset_name}."))?;
    // GitHub's own digest first; the notes of this project's releases list them too.
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|hex| is_sha256(hex))
        .map(str::to_ascii_lowercase)
        .or_else(|| digest_in_notes(release.body.as_deref().unwrap_or_default(), asset_name))
        .with_context(|| {
            format!(
                "Bản {version} không kèm mã SHA-256 của {asset_name}, nên không kiểm chứng được \
                 file tải về."
            )
        })?;
    ensure!(
        asset.size > 0 && asset.size <= MAX_DOWNLOAD,
        "File {asset_name} của bản {version} có kích thước lạ ({} byte).",
        asset.size
    );
    ensure!(
        asset.browser_download_url.starts_with("https://"),
        "File {asset_name} của bản {version} không tải qua HTTPS."
    );
    Ok(Release {
        version,
        asset: Asset {
            name: asset.name.clone(),
            url: asset.browser_download_url.clone(),
            size: asset.size,
            sha256,
        },
    })
}

/// The hash on a `<sha256>  <file name>` line of release notes.
fn digest_in_notes(notes: &str, name: &str) -> Option<String> {
    notes.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let (hash, file) = (words.next()?, words.next()?);
        (file == name && words.next().is_none() && is_sha256(hash))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Check that the file at `path` is the published one: its size and its SHA-256.
pub fn verify_file(path: &Path, size: u64, sha256: &str) -> Result<()> {
    let bytes = fs::read(path).with_context(|| format!("Không đọc được {}", path.display()))?;
    ensure!(
        bytes.len() as u64 == size,
        "File tải về chưa đủ ({} trên {size} byte). Hãy thử lại.",
        bytes.len()
    );
    let actual: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ensure!(
        actual.eq_ignore_ascii_case(sha256),
        "File tải về không khớp mã SHA-256 mà GitHub công bố, nên không được dùng."
    );
    Ok(())
}

/// Ask GitHub for the latest release and its file `asset_name`.
pub fn fetch_latest(asset_name: &str) -> Result<Release> {
    let output = checked(
        curl()
            .args(["--max-time", "30"])
            .args(["--header", "Accept: application/vnd.github+json"])
            .arg(LATEST_RELEASE_URL)
            .output(),
    )?;
    parse_release(&output.stdout, asset_name)
}

/// Download `asset` to `dest` and check that it is the published file. Nothing is left at
/// `dest` when it is not.
pub fn download(asset: &Asset, dest: &Path) -> Result<()> {
    let _ = fs::remove_file(dest);
    let fetched = checked(
        curl()
            .args(["--max-time", "900", "--output"])
            .arg(dest)
            .arg(&asset.url)
            .output(),
    )
    .and_then(|_| verify_file(dest, asset.size, &asset.sha256));
    if fetched.is_err() {
        let _ = fs::remove_file(dest);
    }
    fetched
}

/// The system's curl, set up for fetching from GitHub over HTTPS only.
fn curl() -> Command {
    let program = if cfg!(windows) {
        // An absolute path: Windows would otherwise look next to this program first.
        std::env::var_os("SystemRoot")
            .map(|root| PathBuf::from(root).join("System32").join("curl.exe"))
            .unwrap_or_else(|| PathBuf::from("curl.exe"))
    } else {
        PathBuf::from("/usr/bin/curl")
    };
    let mut command = Command::new(program);
    command
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--retry", "2", "--connect-timeout", "15"])
        .args([
            "--user-agent",
            &format!("AppSwitchClaude/{CURRENT_VERSION}"),
        ])
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The result of a curl run, with its failures put in words.
fn checked(output: io::Result<Output>) -> Result<Output> {
    let output = output.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => anyhow!("Máy thiếu công cụ tải curl của hệ điều hành."),
        _ => anyhow!(error).context("Không chạy được curl"),
    })?;
    if output.status.success() {
        return Ok(output);
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let message = match output.status.code() {
        Some(5 | 6 | 7 | 28 | 35 | 52 | 55 | 56) => {
            String::from("Không kết nối được tới GitHub. Hãy kiểm tra mạng rồi thử lại.")
        }
        Some(60) => String::from("Không kiểm chứng được chứng chỉ HTTPS của GitHub."),
        Some(22) if detail.contains("404") => {
            String::from("Chưa tìm thấy bản phát hành nào trên GitHub.")
        }
        Some(22) if detail.contains("403") || detail.contains("429") => {
            String::from("GitHub đang tạm giới hạn số lần hỏi. Hãy thử lại sau ít phút.")
        }
        _ => format!("Không tải được từ GitHub: {detail}"),
    };
    bail!(message)
}

/// How an update ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Updated {
    /// This build is the latest release (or newer).
    Current(Version),
    /// The new version is in place and starts once this process has exited.
    Restarting(Version),
}

/// Check for a newer release and, if there is one, install it in place of the running app
/// and arrange for it to start once this process exits.
pub fn update_now(progress: &dyn Fn(&str)) -> Result<Updated> {
    let asset_name = asset_name().context("Chưa tự cập nhật được trên hệ điều hành này.")?;
    let target =
        running_target().context("Chỉ tự cập nhật được khi chạy từ ứng dụng đã đóng gói.")?;
    progress("Đang kiểm tra bản mới…");
    let release = fetch_latest(asset_name)?;
    let current = Version::current();
    if release.version <= current {
        return Ok(Updated::Current(current));
    }
    progress(&format!(
        "Đang tải bản {} ({:.1} MB)…",
        release.version,
        release.asset.size as f64 / 1_048_576.0
    ));
    install_release(&release, &target, progress)?;
    Ok(Updated::Restarting(release.version))
}

/// macOS: download the disk image, install the app on it and start it after this exits.
#[cfg(target_os = "macos")]
fn install_release(release: &Release, running: &Path, progress: &dyn Fn(&str)) -> Result<()> {
    let location = install::classify(running, dirs::home_dir().as_deref());
    let work = std::env::temp_dir().join(format!("AppSwitchClaude-update-{}", std::process::id()));
    fsutil::remove_any(&work)?;
    fs::create_dir_all(&work)
        .with_context(|| format!("Không tạo được thư mục tạm {}", work.display()))?;
    let installed = (|| {
        let dmg = work.join(&release.asset.name);
        download(&release.asset, &dmg)?;
        progress(&format!("Đang cài bản {}…", release.version));
        let target = if location == install::Location::Installed {
            Target::Replace(running.to_path_buf())
        } else {
            // Not installed yet: the update installs it too.
            Target::InstallInto(install::applications_dirs(dirs::home_dir().as_deref()))
        };
        install_from_dmg(&dmg, &release.version, &target, &work.join("mnt"))
    })();
    let _ = fsutil::remove_any(&work);
    install::relaunch_when_done(&installed?)
}

/// Windows: download the program next to the running one, swap the two and start it.
#[cfg(windows)]
fn install_release(release: &Release, running: &Path, progress: &dyn Fn(&str)) -> Result<()> {
    let name = running.file_name().unwrap_or_default().to_string_lossy();
    let downloaded = running.with_file_name(format!("{name}.download"));
    download(&release.asset, &downloaded)?;
    progress(&format!("Đang cài bản {}…", release.version));
    if let Err(error) = replace_program(&downloaded, running) {
        let _ = fs::remove_file(&downloaded);
        return Err(error);
    }
    start_detached(running)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn install_release(_release: &Release, _running: &Path, _progress: &dyn Fn(&str)) -> Result<()> {
    bail!("Chưa tự cập nhật được trên hệ điều hành này.")
}

/// Where an update from a disk image goes.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// In the place of the running bundle at this path.
    Replace(PathBuf),
    /// Into the first of these folders that accepts it (the app ran from elsewhere).
    InstallInto(Vec<PathBuf>),
}

/// Install the app from the disk image `dmg`, which must hold version `expected`. The image
/// is mounted at `mount_point` meanwhile, out of sight. Returns the installed bundle.
#[cfg(target_os = "macos")]
pub fn install_from_dmg(
    dmg: &Path,
    expected: &Version,
    target: &Target,
    mount_point: &Path,
) -> Result<PathBuf> {
    let image = DiskImage::attach(dmg, mount_point)?;
    let bundle = install::app_in(&image.mount)
        .context("File tải về không chứa ứng dụng AppSwitchClaude.")?;
    let found = bundle_version(&bundle);
    ensure!(
        found == Some(*expected),
        "File tải về chứa bản {}, không phải bản {expected}.",
        found.map_or_else(|| String::from("không rõ"), |found| found.to_string())
    );
    match target {
        Target::Replace(running) => {
            install::replace_running(&bundle, running)?;
            Ok(running.clone())
        }
        Target::InstallInto(dirs) => install::install(&bundle, dirs),
    }
}

/// A disk image mounted read-only and out of Finder's sight, ejected when dropped.
#[cfg(target_os = "macos")]
struct DiskImage {
    mount: PathBuf,
}

#[cfg(target_os = "macos")]
impl DiskImage {
    fn attach(dmg: &Path, mount: &Path) -> Result<Self> {
        fs::create_dir_all(mount).with_context(|| format!("Không tạo được {}", mount.display()))?;
        install::run(
            Command::new("/usr/bin/hdiutil")
                .args(["attach", "-nobrowse", "-readonly", "-noautoopen"])
                .arg("-mountpoint")
                .arg(mount)
                .arg(dmg),
        )
        .context("Không mở được file tải về")?;
        Ok(Self {
            mount: mount.to_path_buf(),
        })
    }
}

#[cfg(target_os = "macos")]
impl Drop for DiskImage {
    fn drop(&mut self) {
        let detach = |force: bool| {
            let mut command = Command::new("/usr/bin/hdiutil");
            command.args(["detach", "-quiet"]);
            if force {
                command.arg("-force");
            }
            command
                .arg(&self.mount)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        // It is a private, read-only mount of a file this app downloaded.
        if !detach(false) {
            let _ = detach(true);
        }
    }
}

/// The version an app bundle says it is.
#[cfg(target_os = "macos")]
fn bundle_version(bundle: &Path) -> Option<Version> {
    let output = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleShortVersionString"])
        .arg(bundle.join("Contents").join("Info.plist"))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Version::parse(&String::from_utf8_lossy(&output.stdout))
}

/// Put the program file `new` in the place of `running`, keeping the old one aside as
/// [`install::previous_copy`] until the new version has started. Windows lets a running
/// program be renamed, though not deleted or overwritten.
pub fn replace_program(new: &Path, running: &Path) -> Result<()> {
    let previous = install::previous_copy(running);
    fsutil::remove_any(&previous)
        .context("Bản cũ của lần cập nhật trước vẫn đang chạy. Hãy thử lại sau ít giây.")?;
    fs::rename(running, &previous)
        .with_context(|| format!("Không thay được {}", running.display()))?;
    if let Err(error) = fs::rename(new, running) {
        let _ = fs::rename(&previous, running);
        return Err(error).with_context(|| format!("Không thay được {}", running.display()));
    }
    Ok(())
}

/// Start the program at `program` on its own, outliving this process.
#[cfg(windows)]
fn start_detached(program: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    Command::new(program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .context("Không tự mở lại được ứng dụng")?;
    Ok(())
}

/// Finish an update, as the new version: remove the copy it replaced, which lies next to
/// `running`. Returns a note for the user when there was one.
///
/// The removal is retried for up to `wait`: on Windows the old program file cannot be
/// deleted until the old process has exited, so this also waits for it to let go of the
/// account store.
pub fn finish_update(running: &Path, wait: Duration) -> Option<String> {
    let previous = install::previous_copy(running);
    fs::symlink_metadata(&previous).ok()?;
    #[cfg(target_os = "macos")]
    let from = bundle_version(&previous);
    #[cfg(not(target_os = "macos"))]
    let from: Option<Version> = None;

    let deadline = Instant::now() + wait;
    while fsutil::remove_any(&previous).is_err() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
    }
    let to = Version::current();
    Some(match from {
        Some(from) if from != to => format!("Đã cập nhật từ bản {from} lên bản {to}."),
        _ => format!("Đã cập nhật lên bản {to}."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "40110cdc53fee538a2912ad950cd9a4999974b6ffdc6271a00434e94df6da5dc";

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn reads_and_orders_versions() {
        assert_eq!(version("v0.1.3"), version("0.1.3"));
        assert_eq!(version(" v1.20.3\n").to_string(), "1.20.3");
        assert!(version("0.1.10") > version("0.1.9"));
        assert!(version("0.2.0") > version("0.1.99"));
        assert!(version("1.0.0") > version("0.9.9"));
        for bad in [
            "",
            "v",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "1.2.x",
            "+1.2.3",
            "1..3",
            "va.b.c",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert_eq!(Version::current().to_string(), CURRENT_VERSION);
    }

    fn release_json(digest: Option<&str>, body: &str) -> Vec<u8> {
        let mut asset = serde_json::json!({
            "name": "AppSwitchClaude.dmg",
            "size": 12426332,
            "browser_download_url":
                "https://github.com/o/r/releases/download/v0.1.4/AppSwitchClaude.dmg",
        });
        if let Some(digest) = digest {
            asset["digest"] = serde_json::json!(digest);
        }
        serde_json::to_vec(&serde_json::json!({
            "tag_name": "v0.1.4",
            "draft": false,
            "prerelease": false,
            "body": body,
            "assets": [
                {
                    "name": "AppSwitchClaude.exe",
                    "size": 23243264,
                    "browser_download_url":
                        "https://github.com/o/r/releases/download/v0.1.4/AppSwitchClaude.exe",
                    "digest": format!("sha256:{}", "a".repeat(64)),
                },
                asset,
            ],
        }))
        .unwrap()
    }

    #[test]
    fn picks_this_platforms_file_and_its_digest() {
        let json = release_json(Some(&format!("sha256:{}", HASH.to_uppercase())), "");
        let release = parse_release(&json, "AppSwitchClaude.dmg").unwrap();
        assert_eq!(release.version, version("0.1.4"));
        assert_eq!(release.asset.name, "AppSwitchClaude.dmg");
        assert_eq!(release.asset.size, 12426332);
        assert_eq!(release.asset.sha256, HASH);
        assert!(release.asset.url.ends_with("/v0.1.4/AppSwitchClaude.dmg"));

        let exe = parse_release(&json, "AppSwitchClaude.exe").unwrap();
        assert_eq!(exe.asset.sha256, "a".repeat(64));
    }

    #[test]
    fn falls_back_on_the_digests_in_the_release_notes() {
        let notes = format!("## SHA-256\n\n```\n{HASH}  AppSwitchClaude.dmg\n```\n");
        let release = parse_release(&release_json(None, &notes), "AppSwitchClaude.dmg").unwrap();
        assert_eq!(release.asset.sha256, HASH);
    }

    #[test]
    fn refuses_a_release_it_cannot_verify_or_use() {
        let error =
            |json: &[u8], name: &str| format!("{:#}", parse_release(json, name).unwrap_err());
        assert!(error(&release_json(None, "no hashes"), "AppSwitchClaude.dmg").contains("SHA-256"));
        assert!(
            error(
                &release_json(Some("sha256:short"), ""),
                "AppSwitchClaude.dmg"
            )
            .contains("SHA-256")
        );
        assert!(error(&release_json(None, ""), "Other.zip").contains("không có file Other.zip"));
        assert!(error(b"<html>", "AppSwitchClaude.dmg").contains("không đọc được"));

        let mut json: serde_json::Value =
            serde_json::from_slice(&release_json(Some(&format!("sha256:{HASH}")), "")).unwrap();
        json["tag_name"] = serde_json::json!("nightly");
        let bytes = serde_json::to_vec(&json).unwrap();
        assert!(error(&bytes, "AppSwitchClaude.dmg").contains("số lạ"));
        json["tag_name"] = serde_json::json!("v0.1.4");
        json["prerelease"] = serde_json::json!(true);
        let bytes = serde_json::to_vec(&json).unwrap();
        assert!(error(&bytes, "AppSwitchClaude.dmg").contains("chưa phải bản phát hành"));
        json["prerelease"] = serde_json::json!(false);
        json["assets"][1]["browser_download_url"] = serde_json::json!("http://example.com/x.dmg");
        let bytes = serde_json::to_vec(&json).unwrap();
        assert!(error(&bytes, "AppSwitchClaude.dmg").contains("HTTPS"));
    }

    #[test]
    fn a_download_must_match_size_and_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("f");
        fs::write(&file, b"hello").unwrap();
        let hello = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        verify_file(&file, 5, hello).unwrap();
        verify_file(&file, 5, &hello.to_uppercase()).unwrap();
        assert!(format!("{:#}", verify_file(&file, 6, hello).unwrap_err()).contains("chưa đủ"));
        let wrong = "0".repeat(64);
        assert!(format!("{:#}", verify_file(&file, 5, &wrong).unwrap_err()).contains("không khớp"));
    }

    #[test]
    fn picks_the_file_for_this_platform() {
        let expected = if cfg!(target_os = "macos") {
            Some("AppSwitchClaude.dmg")
        } else if cfg!(windows) {
            Some("AppSwitchClaude.exe")
        } else {
            None
        };
        assert_eq!(asset_name(), expected);
    }

    #[test]
    fn swaps_program_files_and_cleans_up_after_the_new_one_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let running = tmp.path().join("AppSwitchClaude.exe");
        let new = tmp.path().join("AppSwitchClaude.exe.download");
        fs::write(&running, b"old").unwrap();
        fs::write(&new, b"new").unwrap();

        replace_program(&new, &running).unwrap();
        assert_eq!(fs::read(&running).unwrap(), b"new");
        let previous = install::previous_copy(&running);
        assert_eq!(fs::read(&previous).unwrap(), b"old");
        assert!(!new.exists());

        // The new version starts: it says so once and removes the old copy.
        let note = finish_update(&running, Duration::from_secs(1)).unwrap();
        assert!(note.starts_with("Đã cập nhật lên bản "), "{note}");
        assert!(!previous.exists());
        assert_eq!(finish_update(&running, Duration::from_secs(1)), None);
    }

    #[test]
    fn a_failed_swap_puts_the_old_program_back() {
        let tmp = tempfile::tempdir().unwrap();
        let running = tmp.path().join("AppSwitchClaude.exe");
        fs::write(&running, b"old").unwrap();
        let missing = tmp.path().join("nothing.download");
        assert!(replace_program(&missing, &running).is_err());
        assert_eq!(fs::read(&running).unwrap(), b"old");
        assert!(!install::previous_copy(&running).exists());
    }

    /// Windows lets a running program be renamed but not deleted: the swap happens while the
    /// old version runs, and the new one waits for it to exit before clearing it away.
    #[cfg(windows)]
    #[test]
    fn a_running_program_is_swapped_out_and_cleared_away_once_it_exits() {
        let tmp = tempfile::tempdir().unwrap();
        let running = tmp.path().join("AppSwitchClaude.exe");
        fs::copy(std::env::current_exe().unwrap(), &running).unwrap();
        // The copy runs this test binary's `sleeper` for a few seconds.
        let mut old_process = Command::new(&running)
            .args(["--ignored", "--exact", "update::tests::sleeper"])
            .env("APP_SWITCH_CLAUDE_TEST_SLEEP", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(800));

        let new = tmp.path().join("AppSwitchClaude.exe.download");
        fs::write(&new, b"new program").unwrap();
        replace_program(&new, &running).unwrap();
        assert_eq!(fs::read(&running).unwrap(), b"new program");

        let note = finish_update(&running, Duration::from_secs(30));
        assert!(note.is_some());
        assert!(!install::previous_copy(&running).exists());
        old_process.wait().unwrap();
    }

    /// Helper for the test above, run in a copy of this binary.
    #[cfg(windows)]
    #[test]
    #[ignore = "run by a_running_program_is_swapped_out_and_cleared_away_once_it_exits"]
    fn sleeper() {
        if std::env::var_os("APP_SWITCH_CLAUDE_TEST_SLEEP").is_some() {
            std::thread::sleep(Duration::from_secs(3));
        }
    }

    /// Installing from a real disk image (macOS only: hdiutil, ditto, codesign).
    #[cfg(target_os = "macos")]
    mod on_macos {
        use super::*;

        /// An ad-hoc signed app bundle that says it is version `version`.
        fn signed_bundle(dir: &Path, version: &str) -> PathBuf {
            let bundle = dir.join("AppSwitchClaude.app");
            let macos = bundle.join("Contents").join("MacOS");
            fs::create_dir_all(&macos).unwrap();
            fs::copy("/usr/bin/true", macos.join("AppSwitchClaude")).unwrap();
            fs::write(
                bundle.join("Contents").join("Info.plist"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                     <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
                     \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
                     <plist version=\"1.0\"><dict>\
                     <key>CFBundleIdentifier</key><string>{}</string>\
                     <key>CFBundleExecutable</key><string>AppSwitchClaude</string>\
                     <key>CFBundleShortVersionString</key><string>{version}</string>\
                     </dict></plist>",
                    install::BUNDLE_ID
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

        /// A disk image holding an app of version `version`, like a release's.
        fn release_image(dir: &Path, version: &str) -> PathBuf {
            let content = dir.join(format!("image-{version}"));
            signed_bundle(&content, version);
            let dmg = dir.join(format!("AppSwitchClaude-{version}.dmg"));
            let created = Command::new("/usr/bin/hdiutil")
                .args([
                    "create",
                    "-quiet",
                    "-format",
                    "UDZO",
                    "-volname",
                    "AppSwitchClaude",
                ])
                .arg("-srcfolder")
                .arg(&content)
                .arg(&dmg)
                .status()
                .unwrap();
            assert!(created.success());
            dmg
        }

        #[test]
        fn updates_the_installed_app_from_a_disk_image() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            let running = signed_bundle(&apps, "0.0.1");
            let dmg = release_image(tmp.path(), "9.9.9");
            let mount = tmp.path().join("mnt");

            let installed = install_from_dmg(
                &dmg,
                &version("9.9.9"),
                &Target::Replace(running.clone()),
                &mount,
            )
            .unwrap();
            assert_eq!(installed, running);
            assert_eq!(bundle_version(&running), Some(version("9.9.9")));
            let previous = install::previous_copy(&running);
            assert_eq!(bundle_version(&previous), Some(version("0.0.1")));
            // The image was ejected again.
            assert!(fs::read_dir(&mount).map_or(true, |mut entries| entries.next().is_none()));

            // The new version starts and tidies up.
            let note = finish_update(&running, Duration::from_secs(1)).unwrap();
            assert_eq!(
                note,
                format!("Đã cập nhật từ bản 0.0.1 lên bản {}.", Version::current())
            );
            assert!(!previous.exists());
        }

        #[test]
        fn an_update_of_an_app_that_was_never_installed_installs_it() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            let dmg = release_image(tmp.path(), "9.9.9");

            let installed = install_from_dmg(
                &dmg,
                &version("9.9.9"),
                &Target::InstallInto(vec![apps.clone()]),
                &tmp.path().join("mnt"),
            )
            .unwrap();
            assert_eq!(installed, apps.join("AppSwitchClaude.app"));
            assert_eq!(bundle_version(&installed), Some(version("9.9.9")));
        }

        #[test]
        fn says_why_a_disk_image_could_not_be_opened() {
            let tmp = tempfile::tempdir().unwrap();
            let dmg = release_image(tmp.path(), "9.9.9");
            // macOS will not attach the same image file twice.
            let held = DiskImage::attach(&dmg, &tmp.path().join("first")).unwrap();
            let target = Target::InstallInto(vec![tmp.path().join("Applications")]);
            let error = install_from_dmg(&dmg, &version("9.9.9"), &target, &tmp.path().join("mnt"))
                .unwrap_err();
            let text = format!("{error:#}");
            assert!(text.starts_with("Không mở được file tải về: "), "{text}");
            assert!(
                text.len() > "Không mở được file tải về: ".len() + 3,
                "{text}"
            );
            drop(held);
        }

        #[test]
        fn an_image_with_another_version_than_announced_is_refused() {
            let tmp = tempfile::tempdir().unwrap();
            let apps = tmp.path().join("Applications");
            fs::create_dir(&apps).unwrap();
            let running = signed_bundle(&apps, "0.0.1");
            let dmg = release_image(tmp.path(), "9.9.8");
            let mount = tmp.path().join("mnt");

            let error = install_from_dmg(
                &dmg,
                &version("9.9.9"),
                &Target::Replace(running.clone()),
                &mount,
            )
            .unwrap_err();
            assert!(
                format!("{error:#}").contains("bản 9.9.8, không phải bản 9.9.9"),
                "{error:#}"
            );
            assert_eq!(bundle_version(&running), Some(version("0.0.1")));
            assert!(!install::previous_copy(&running).exists());
            assert!(fs::read_dir(&mount).map_or(true, |mut entries| entries.next().is_none()));
        }
    }
}
