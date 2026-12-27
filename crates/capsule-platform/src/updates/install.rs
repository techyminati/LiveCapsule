// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Replaces this copy of the app with a newer release, once someone asks.
//!
//! The old copy stays in place until the new one has arrived whole, matches
//! its checksum, and has shown that it runs on this computer. On macOS it also
//! has to be signed like the old one, or it would lose what the person allowed.

use super::RELEASES;
use crate::curl;
use capsule_core::{PlatformEvent, Updating};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::thread::sleep;
use std::time::Duration;

/// Holds the download, next to what it replaces, so that putting it in place
/// is only a change of names.
const STAGE: &str = ".livecapsule-update";
/// Made and removed to learn whether a folder can be written to.
const PROBE: &str = ".livecapsule-probe";
/// In bytes. A release is about 20 MB.
const LARGEST: &str = "100000000";
const POLL: Duration = Duration::from_millis(200);
/// What the archive has next to the program that is replaced along with it: the
/// part for the lock screen, which the program copies to where Windows finds it.
const BESIDE: &[&str] = if cfg!(windows) {
    &["capsule_signin.dll"]
} else {
    &[]
};

enum Trouble {
    /// This copy is not ours to replace, such as one in a folder that belongs
    /// to someone else.
    ByHand(String),
    Failed(String),
}

impl From<String> for Trouble {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// Installs `version`, and reports how it goes with [`PlatformEvent::Updating`].
/// Ends with anything but [`Updating::Downloading`].
pub fn install(events: Sender<PlatformEvent>, version: String) {
    std::thread::spawn(move || {
        let mut shown = None;
        let mut progress = |share: f32| {
            let percent = (share * 100.0) as u8;
            if shown.replace(percent) != Some(percent) {
                let _ = events.send(PlatformEvent::Updating(Updating::Downloading(share)));
            }
        };
        let result = std::env::current_exe()
            .map_err(|e| Trouble::Failed(e.to_string()))
            .and_then(|program| replace(&program, &version, &mut progress));
        let end = match result {
            Ok(start) => Updating::Installed(start),
            Err(Trouble::ByHand(reason)) => {
                log::info!("this copy cannot update itself: {reason}");
                Updating::ByHand
            }
            Err(Trouble::Failed(reason)) => {
                log::warn!("could not update to {version}: {reason}");
                Updating::Failed
            }
        };
        let _ = events.send(PlatformEvent::Updating(end));
    });
}

/// Whether [`install`] can replace this copy with nobody there: not a package,
/// which needs a password, and not somewhere it may not write.
pub fn installs_itself() -> bool {
    std::env::current_exe().is_ok_and(|program| unattended(&program))
}

fn unattended(program: &Path) -> bool {
    #[cfg(target_os = "linux")]
    if package::of(program).is_some() {
        return false;
    }
    let folder = unit(program).and_then(|target| target.parent().map(Path::to_path_buf));
    archive("0.0.0").is_some()
        && folder.is_some_and(|folder| Stage::new(&folder.join(PROBE)).is_ok())
}

/// Removes what the copy before this one could not: on Windows, a program that
/// runs cannot be deleted. Call after an update only.
pub fn clean_up() {
    #[cfg(windows)]
    std::thread::spawn(|| {
        let program = std::env::current_exe().ok();
        let Some(stage) = program.and_then(|p| Some(p.parent()?.join(STAGE))) else {
            return;
        };
        // The old copy may still be on its way out.
        for _ in 0..40 {
            if !stage.exists() || fs::remove_dir_all(&stage).is_ok() {
                return;
            }
            sleep(Duration::from_millis(250));
        }
        log::warn!("could not remove {}", stage.display());
    });
}

/// Returns what to start. `program` is the running executable.
fn replace(
    program: &Path,
    version: &str,
    progress: &mut dyn FnMut(f32),
) -> Result<PathBuf, Trouble> {
    #[cfg(target_os = "linux")]
    if let Some(package) = package::of(program) {
        return package.replace(program, version, progress);
    }
    let target = unit(program).ok_or_else(|| Trouble::ByHand("not an app bundle".into()))?;
    let folder = target
        .parent()
        .ok_or_else(|| Trouble::ByHand("no folder".into()))?;
    let archive = archive(version)
        .ok_or_else(|| Trouble::ByHand("nothing is published for this computer".into()))?;
    // Fails in a folder of the system's, and where macOS runs an app from a
    // disk image or from the temporary copy it makes of one just downloaded.
    let stage = Stage::new(&folder.join(STAGE))
        .map_err(|e| Trouble::ByHand(format!("{}: {e}", folder.display())))?;
    progress(0.0);
    let file = stage.0.join(&archive);
    fetch(version, &archive, &file, progress)?;
    let unpacked = stage.0.join("new");
    fs::create_dir(&unpacked).map_err(|e| e.to_string())?;
    unpack(&file, &unpacked)?;
    let new = unpacked.join(inside(&archive));
    if cfg!(target_os = "macos") {
        signed_alike(&target, &new)?;
    }
    if !runs(&executable(&new), version) {
        return Err(format!("{archive} does not run here").into());
    }
    swap(&new, &target, &stage.0.join("old")).map_err(|e| e.to_string())?;
    for name in BESIDE {
        // The app is new already. Without this only the face unlock's set-up
        // would miss something, and it says so.
        if let Err(error) = bring_along(name, &new, &target, &stage.0) {
            log::warn!("{name} stays as it was: {error}");
        }
    }
    Ok(target)
}

/// A folder of our own, removed at the end as far as possible.
struct Stage(PathBuf);

impl Stage {
    fn new(path: &Path) -> io::Result<Self> {
        match fs::remove_dir_all(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        fs::create_dir(path)?;
        Ok(Self(path.into()))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            log::debug!("{} stays for now: {error}", self.0.display());
        }
    }
}

/// What is replaced as a whole: the app bundle on macOS, else the executable.
fn unit(program: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        // LiveCapsule.app/Contents/MacOS/livecapsule
        let app = program.ancestors().nth(3)?;
        (app.extension() == Some(OsStr::new("app"))).then(|| app.into())
    } else {
        Some(program.into())
    }
}

/// The reverse of [`unit`].
fn executable(unit: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        unit.join("Contents/MacOS/livecapsule")
    } else {
        unit.into()
    }
}

fn arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("x64"),
        "aarch64" => Some("arm64"),
        _ => None,
    }
}

/// The release's file for this system.
fn archive(version: &str) -> Option<String> {
    let arch = arch()?;
    Some(if cfg!(target_os = "macos") {
        format!("livecapsule-{version}-macos-universal.zip")
    } else if cfg!(windows) {
        format!("livecapsule-{version}-windows-{arch}.zip")
    } else {
        format!("livecapsule-{version}-linux-{arch}.tar.gz")
    })
}

/// Where the archive has what replaces this copy.
fn inside(archive: &str) -> PathBuf {
    if cfg!(target_os = "macos") {
        return "LiveCapsule.app".into();
    }
    let folder = archive.trim_end_matches(".zip").trim_end_matches(".tar.gz");
    Path::new(folder).join(if cfg!(windows) {
        "livecapsule.exe"
    } else {
        "livecapsule"
    })
}

/// Downloads one of the release's files and compares it with its checksum.
fn fetch(
    version: &str,
    name: &str,
    to: &Path,
    progress: &mut dyn FnMut(f32),
) -> Result<(), String> {
    let base = format!("{RELEASES}/download/v{version}");
    let sums = to.with_file_name("SHA256SUMS");
    download(&format!("{base}/SHA256SUMS"), &sums, &mut |_| {})?;
    let sums = fs::read_to_string(&sums).map_err(|e| e.to_string())?;
    let expected = checksum(&sums, name).ok_or_else(|| format!("no checksum for {name}"))?;
    download(&format!("{base}/{name}"), to, progress)?;
    let bytes = fs::read(to).map_err(|e| e.to_string())?;
    let found: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if found == expected {
        Ok(())
    } else {
        Err(format!("{name} arrived damaged"))
    }
}

/// The line for `name` in the output of `sha256sum`.
fn checksum<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(' ')?;
        // A star marks a file that was read as binary.
        let file = file.trim_start_matches([' ', '*']);
        let valid = sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        (file == name && valid).then_some(sum)
    })
}

fn download(url: &str, to: &Path, progress: &mut dyn FnMut(f32)) -> Result<(), String> {
    let headers = to.with_extension("headers");
    let mut child = curl::command()
        // Of an option given twice, the last one counts.
        .args(["--max-time", "1800", "--connect-timeout", "20"])
        .args(["--speed-time", "30", "--speed-limit", "500"])
        .args(["--max-filesize", LARGEST, "--show-error", "--location"])
        .arg("--dump-header")
        .arg(&headers)
        .arg("--output")
        .arg(to)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut total = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if total.is_none() {
            let headers = fs::read_to_string(&headers).unwrap_or_default();
            total = content_length(&headers);
        }
        if let (Some(total), Ok(file)) = (total, fs::metadata(to)) {
            progress((file.len() as f32 / total as f32).min(1.0));
        }
        sleep(POLL);
    };
    if status.success() {
        progress(1.0);
        return Ok(());
    }
    let mut error = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut error);
    }
    Err(format!("{url}: {}", error.trim()))
}

/// The size in the answer that has the file. The redirects before it have
/// sizes of their own.
fn content_length(headers: &str) -> Option<u64> {
    let mut found = false;
    let mut length = None;
    for line in headers.lines() {
        if line.starts_with("HTTP/") {
            found = line.split(' ').nth(1) == Some("200");
        } else if let Some((name, value)) = line.split_once(':').filter(|_| found) {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok().filter(|length| *length > 0);
            }
        }
    }
    length
}

/// With the system's own tools, which also keep the bundle's signature.
fn unpack(archive: &Path, to: &Path) -> Result<(), String> {
    let mut command = if cfg!(target_os = "macos") {
        let mut ditto = Command::new("/usr/bin/ditto");
        ditto.args(["-x", "-k"]).arg(archive).arg(to);
        ditto
    } else {
        // The one of Windows reads zip archives too.
        let mut tar = curl::system("tar");
        tar.arg("-xf").arg(archive).arg("-C").arg(to);
        tar
    };
    finish(&mut command).map(|_| ())
}

/// Runs a command to its end and returns what it printed.
fn finish(command: &mut Command) -> Result<String, String> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", command.get_program().to_string_lossy()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{}: {} {}",
            command.get_program().to_string_lossy(),
            output.status,
            error.trim()
        ))
    }
}

/// Whether macOS will take `new` for the same app as `current`. It ties the
/// camera, Accessibility and the keychain to who signed an app, and nobody else
/// can sign as we do. Anything goes for a copy without a certificate, which
/// macOS takes for another app whatever comes after it.
fn signed_alike(current: &Path, new: &Path) -> Result<(), String> {
    let codesign = || Command::new("/usr/bin/codesign");
    let said = finish(
        codesign()
            .args(["--display", "--requirements", "-"])
            .arg(current),
    );
    let said = said.unwrap_or_default();
    let Some(requirement) = requirement(&said) else {
        return Ok(());
    };
    finish(
        codesign()
            .args(["--verify", "--deep", "--strict"])
            .arg(format!("-R={requirement}"))
            .arg(new),
    )
    .map(|_| ())
}

/// What `codesign` says that an app has to satisfy to be the same one, if that
/// is about a certificate.
fn requirement(said: &str) -> Option<&str> {
    said.lines()
        .find_map(|line| line.strip_prefix("designated => "))
        .filter(|requirement| requirement.contains("certificate "))
}

/// Whether this is the app in that version, for this kind of computer.
fn runs(program: &Path, version: &str) -> bool {
    match finish(Command::new(program).arg("--version")) {
        Ok(said) => said.trim() == format!("LiveCapsule {version}"),
        Err(error) => {
            log::warn!("{error}");
            false
        }
    }
}

/// Puts `new` where `target` is, and `target` where `old` says. A program can
/// be renamed while it runs, on Windows too.
fn swap(new: &Path, target: &Path, old: &Path) -> io::Result<()> {
    rename(target, old)?;
    rename(new, target).inspect_err(|_| {
        if let Err(error) = rename(old, target) {
            log::error!("the app is now at {}: {error}", old.display());
        }
    })
}

/// Puts the file called `name` next to `new` in the place of the one next to
/// `target`, if there is one.
fn bring_along(name: &str, new: &Path, target: &Path, stage: &Path) -> io::Result<()> {
    let (from, to) = (new.with_file_name(name), target.with_file_name(name));
    if to.exists() {
        swap(&from, &to, &stage.join(name))
    } else {
        rename(&from, &to)
    }
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    // A virus scanner can hold a new file for a moment.
    let mut tries = if cfg!(windows) { 15 } else { 1 };
    loop {
        tries -= 1;
        match fs::rename(from, to) {
            Err(_) if tries > 0 => sleep(POLL),
            result => return result,
        }
    }
}

/// An app that came as a package stays one: the package manager replaces it,
/// after the system has asked for a password.
#[cfg(target_os = "linux")]
mod package {
    use super::{fetch, finish, runs, Stage, Trouble};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Package {
        Debian,
        Arch,
    }

    /// The kind of package that `program` belongs to, if any.
    pub fn of(program: &Path) -> Option<Package> {
        let asked = |command: &str, options: &[&str]| {
            finish(Command::new(command).args(options).arg(program)).unwrap_or_default()
        };
        if !program.starts_with("/usr") {
            None
        } else if asked("dpkg-query", &["--search"]).starts_with("livecapsule:") {
            Some(Package::Debian)
        } else if asked("pacman", &["-Qqo"]).trim() == "livecapsule" {
            Some(Package::Arch)
        } else {
            None
        }
    }

    impl Package {
        /// The release's file for this system.
        pub fn file(self, version: &str) -> Option<String> {
            match (self, std::env::consts::ARCH) {
                (Self::Debian, "x86_64") => Some(format!("livecapsule_{version}_amd64.deb")),
                (Self::Debian, "aarch64") => Some(format!("livecapsule_{version}_arm64.deb")),
                (Self::Arch, "x86_64") => {
                    Some(format!("livecapsule-{version}-1-x86_64.pkg.tar.zst"))
                }
                _ => None,
            }
        }

        fn command(self) -> &'static [&'static str] {
            match self {
                // Waits while the system installs something else.
                Self::Debian => &[
                    "apt-get",
                    "install",
                    "--yes",
                    "--option=DPkg::Lock::Timeout=60",
                ],
                Self::Arch => &["pacman", "-U", "--noconfirm"],
            }
        }

        pub fn replace(
            self,
            program: &Path,
            version: &str,
            progress: &mut dyn FnMut(f32),
        ) -> Result<PathBuf, Trouble> {
            let name = self
                .file(version)
                .ok_or_else(|| Trouble::ByHand("no package for this computer".into()))?;
            let cache = cache().ok_or_else(|| Trouble::ByHand("no cache folder".into()))?;
            fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
            let stage = Stage::new(&cache.join("update")).map_err(|e| e.to_string())?;
            progress(0.0);
            let file = stage.0.join(&name);
            fetch(version, &name, &file, progress)?;
            finish(Command::new("pkexec").args(self.command()).arg(&file))?;
            if runs(program, version) {
                Ok(program.into())
            } else {
                Err(format!("{name} is installed, but does not run").into())
            }
        }
    }

    fn cache() -> Option<PathBuf> {
        let folder = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        folder("XDG_CACHE_HOME")
            .or_else(|| Some(folder("HOME")?.join(".cache")))
            .map(|cache| cache.join("livecapsule"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("livecapsule-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("folder");
        path
    }

    #[test]
    fn finds_the_checksum_of_one_file() {
        let sum = "36329cbf86c4537480a1c42b93a0bab5abed8b5ca32a10d6de197f56b1ee8923";
        let sums = format!("{sum}  a-debug.zip\n{sum} *a.zip\nshort  b.zip\n");
        assert_eq!(checksum(&sums, "a.zip"), Some(sum));
        for unknown in ["debug.zip", "b.zip", "c.zip", ""] {
            assert_eq!(checksum(&sums, unknown), None, "{unknown:?}");
        }
    }

    #[test]
    fn the_size_is_the_one_after_the_redirect() {
        let redirect = "HTTP/2 302 \r\ncontent-length: 7\r\nlocation: https://x\r\n\r\n";
        assert_eq!(content_length(redirect), None);
        let both = format!("{redirect}HTTP/2 200 \r\nContent-Length: 5145951\r\n\r\n");
        assert_eq!(content_length(&both), Some(5_145_951));
        assert_eq!(content_length("HTTP/1.1 200 OK\r\n"), None);
        assert_eq!(content_length(""), None);
    }

    #[test]
    fn the_old_copy_returns_when_the_new_one_cannot_take_its_place() {
        let dir = folder("swap");
        let (new, target, old) = (dir.join("new"), dir.join("app"), dir.join("old"));
        fs::write(&target, "1").expect("write");
        assert!(swap(&new, &target, &old).is_err());
        assert_eq!(fs::read(&target).expect("read"), b"1");
        fs::write(&new, "2").expect("write");
        swap(&new, &target, &old).expect("swap");
        assert_eq!(fs::read(&target).expect("read"), b"2");
        assert_eq!(fs::read(&old).expect("read"), b"1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_belongs_to_the_program_comes_along() {
        let dir = folder("beside");
        let (old, new) = (dir.join("old"), dir.join("new"));
        for (dir, text) in [(&old, "1"), (&new, "2")] {
            fs::create_dir(dir).expect("create");
            fs::write(dir.join("part"), text).expect("write");
        }
        fs::write(new.join("more"), "2").expect("write");
        let bring = |name| bring_along(name, &new.join("program"), &old.join("program"), &dir);
        bring("part").expect("replace");
        bring("more").expect("add");
        // There is no newer one.
        assert!(bring("part").is_err());
        for name in ["part", "more"] {
            assert_eq!(fs::read(old.join(name)).expect("read"), b"2");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_certificate_ties_versions_together() {
        let signed = "identifier \"com.techyminati.livecapsule\" and certificate leaf = H\"00ff\"";
        assert_eq!(
            requirement(&format!("designated => {signed}\n")),
            Some(signed)
        );
        for other in [
            "",
            "# designated => cdhash H\"00ff\"\n",
            "designated => cdhash H\"00ff\"\n",
        ] {
            assert_eq!(requirement(other), None, "{other:?}");
        }
    }

    /// Needs two apps that are signed with one certificate, and one that is
    /// signed ad hoc: `SIGNED_ALIKE=first.app:second.app:other.app`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs signed apps"]
    fn only_an_app_that_we_signed_replaces_one() {
        let apps = std::env::var("SIGNED_ALIKE").expect("three apps");
        let apps: Vec<&Path> = apps.split(':').map(Path::new).collect();
        let [first, second, other] = apps[..] else {
            panic!("three apps");
        };
        assert_eq!(signed_alike(first, second), Ok(()));
        assert!(signed_alike(first, other).is_err());
        // From a version before the certificate, anything of ours goes.
        assert_eq!(signed_alike(other, first), Ok(()));
    }

    #[test]
    fn only_a_whole_app_is_replaced() {
        let program = Path::new("/Applications/LiveCapsule 2.app/Contents/MacOS/livecapsule");
        let found = unit(program).expect("an app");
        assert_eq!(executable(&found), program);
        if cfg!(target_os = "macos") {
            assert_eq!(found, Path::new("/Applications/LiveCapsule 2.app"));
            assert_eq!(unit(Path::new("/code/target/debug/livecapsule")), None);
        }
    }

    #[test]
    fn a_copy_updates_unattended_only_where_it_may_write() {
        let dir = folder("unattended");
        let program = |folder: &Path| {
            executable(&folder.join(if cfg!(target_os = "macos") {
                "LiveCapsule.app"
            } else {
                "livecapsule"
            }))
        };
        assert!(unattended(&program(&dir)));
        assert!(!dir.join(PROBE).exists());
        assert!(!unattended(&program(&dir.join("missing"))));
        if cfg!(target_os = "macos") {
            assert!(!unattended(&dir.join("livecapsule")), "not in a bundle");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_outside_usr_belongs_to_no_package() {
        assert_eq!(package::of(Path::new("/home/me/livecapsule")), None);
    }

    /// Installs a published release over a stand-in, all the way. Needs the
    /// network, so CI runs it by name.
    #[test]
    #[ignore = "downloads a release"]
    fn a_published_release_takes_the_place_of_this_copy() {
        let dir = folder("release");
        let target = dir.join(if cfg!(target_os = "macos") {
            "LiveCapsule.app"
        } else {
            "livecapsule.exe"
        });
        let program = executable(&target);
        fs::create_dir_all(program.parent().expect("folder")).expect("folder");
        fs::write(&program, "old").expect("write");
        let mut shares = Vec::new();
        let start = match replace(&program, "1.2.0", &mut |share| shares.push(share)) {
            Ok(start) => start,
            Err(Trouble::ByHand(error) | Trouble::Failed(error)) => panic!("{error}"),
        };
        assert_eq!(start, target);
        assert!(runs(&program, "1.2.0"));
        assert_eq!(
            (shares.first(), shares.last()),
            (Some(&0.0), Some(&1.0)),
            "{shares:?}"
        );
        assert!(!dir.join(STAGE).exists(), "nothing is left behind");
        let _ = fs::remove_dir_all(&dir);
    }
}
