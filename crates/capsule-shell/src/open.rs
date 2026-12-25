// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Hands web pages and files to the person's own apps.

use std::path::Path;

/// Opens an `https` address in the browser. Some addresses come out of
/// calendars, so anything else is refused.
pub fn url(address: &str) -> Result<(), String> {
    if !is_web(address) {
        return Err("not a web address".into());
    }
    open(address.as_ref(), false)
}

/// Opens a text file for editing.
pub fn text(file: &Path) -> Result<(), String> {
    absolute(file)?;
    open(file, true)
}

/// Opens a file in its own app. The caller decides which kinds are safe.
pub fn file(file: &Path) -> Result<(), String> {
    absolute(file)?;
    open(file, false)
}

/// Shows a file in its folder, without opening it.
pub fn reveal(file: &Path) -> Result<(), String> {
    absolute(file)?;
    show(file)
}

/// Anything else could be taken for an option.
fn absolute(file: &Path) -> Result<(), String> {
    if file.is_absolute() {
        Ok(())
    } else {
        Err("not an absolute path".into())
    }
}

fn is_web(address: &str) -> bool {
    address
        .strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty())
        && address.bytes().all(|b| b.is_ascii_graphic())
        && !address.contains(['"', '\'', '<', '>', '\\', '^', '`', '|'])
}

#[cfg(target_os = "macos")]
fn show(file: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new("/usr/bin/open");
    command.arg("-R").arg(file);
    start(command)
}

/// There is no command that selects the file on every desktop.
#[cfg(all(unix, not(target_os = "macos")))]
fn show(file: &Path) -> Result<(), String> {
    open(file.parent().unwrap_or(file), false)
}

#[cfg(windows)]
fn show(file: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let windows = std::env::var_os("SystemRoot").ok_or("no Windows folder")?;
    let mut select = std::ffi::OsString::from("/select,\"");
    // A Windows path cannot contain a quotation mark.
    select.push(file);
    select.push("\"");
    std::process::Command::new(Path::new(&windows).join("explorer.exe"))
        .raw_arg(select)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(unix)]
fn open(what: &Path, text: bool) -> Result<(), String> {
    use std::process::Command;
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("/usr/bin/open");
        if text {
            command.arg("-t");
        }
        command
    } else {
        Command::new("xdg-open")
    };
    command.arg(what);
    start(command)
}

#[cfg(unix)]
fn start(mut command: std::process::Command) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Some of these stay until the app they started quits.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(windows)]
fn open(what: &Path, _text: bool) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let what: Vec<u16> = what.as_os_str().encode_wide().chain([0]).collect();
    let what = PCWSTR(what.as_ptr());
    // SAFETY: both strings end in a zero and outlive the call.
    let result = unsafe { ShellExecuteW(None, w!("open"), what, None, None, SW_SHOWNORMAL) };
    // Documented: anything above 32 is success.
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open it ({})", result.0 as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_web_addresses_are_opened() {
        assert!(is_web("https://meet.google.com/abc-defg-hij"));
        assert!(is_web("https://zoom.us/j/123?pwd=a%20b&x=1#s"));
        for bad in [
            "",
            "https://",
            "http://zoom.us/j/1",
            "file:///etc/passwd",
            "-a Calculator",
            "https://zoom.us/j/1 --args",
            "https://zoom.us/\"&calc",
            "https://zoom.us/\n",
            "javascript:alert(1)",
            "https://z\u{f6}om.us/",
        ] {
            assert!(!is_web(bad), "{bad:?}");
        }
    }
}
