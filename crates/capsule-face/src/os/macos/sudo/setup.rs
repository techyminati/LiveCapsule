// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Installs the module that `sudo` loads, with the system's own dialog for an
//! administrator's password.

use objc2_foundation::NSUserName;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const SCRIPT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packaging/macos/sudo/setup.sh"
));
const INSTALLED: &str = "/Library/PrivilegedHelperTools/com.techyminati.livecapsule.pam.so";
const SUDO_LOCAL: &str = "/etc/pam.d/sudo_local";
const MARK: &str = "# LiveCapsule begin";
const MODULE: &str = "pam_livecapsule.so";

/// The error of a dialog that the person canceled: there is nothing to say.
pub const CANCELED: &str = "";

/// Every value arrives as an argument and is quoted by AppleScript, so none of
/// it is ever read as script.
const APPLESCRIPT: &str = r#"on run argv
set command to "/bin/sh -c " & quoted form of (item 1 of argv) & " livecapsule"
repeat with i from 2 to count of argv
set command to command & " " & quoted form of (item i of argv)
end repeat
do shell script command with prompt "LiveCapsule changes how sudo asks for your password." with administrator privileges
end run"#;

/// Whether `sudo` asks LiveCapsule.
pub fn installed() -> bool {
    Path::new(INSTALLED).exists()
        && fs::read_to_string(SUDO_LOCAL).is_ok_and(|text| has_block(&text))
}

fn has_block(sudo_local: &str) -> bool {
    sudo_local.lines().any(|line| line.trim() == MARK)
}

/// Waits for the dialog, so not to be called from the main thread.
pub fn install() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("the app was not found: {e}"))?;
    let module = module_beside(&exe)
        .filter(|module| module.is_file())
        .ok_or("face unlock for sudo can only be set up from the LiveCapsule app")?;
    let module = module
        .to_str()
        .ok_or("the app is in a folder with an unreadable name")?;
    run(&["install", module, &NSUserName().to_string()])
}

/// Waits for the dialog, like [`install`].
pub fn remove() -> Result<(), String> {
    run(&["remove"])
}

/// `Contents/Frameworks` of the app that `exe` is the program of.
fn module_beside(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent().filter(|f| f.ends_with("Contents/MacOS"))?;
    Some(folder.parent()?.join("Frameworks").join(MODULE))
}

fn arguments<'a>(script: &'a str, values: &[&'a str]) -> Vec<&'a str> {
    [&["-e", APPLESCRIPT, script], values].concat()
}

fn run(values: &[&str]) -> Result<(), String> {
    let output = Command::new("/usr/bin/osascript")
        .args(arguments(SCRIPT, values))
        .output()
        .map_err(|e| format!("the system's dialog could not be shown: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(explain(&String::from_utf8_lossy(&output.stderr)))
}

/// What went wrong, without `osascript`'s own wrapping.
fn explain(stderr: &str) -> String {
    let text = stderr.trim();
    if text.ends_with("(-128)") {
        return CANCELED.into();
    }
    let text = text
        .split_once("execution error: ")
        .map_or(text, |(_, rest)| rest);
    let text = text
        .rsplit_once(" (")
        .filter(|(_, code)| code.ends_with(')'))
        .map_or(text, |(rest, _)| rest);
    if text.is_empty() {
        "sudo could not be set up".into()
    } else {
        text.replace('\r', "\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_an_argument_and_none_of_it_script() {
        let odd = "/Apps/It's \"here\"/x";
        let arguments = arguments("echo", &["install", odd, "sam"]);
        assert_eq!(
            arguments,
            ["-e", APPLESCRIPT, "echo", "install", odd, "sam"]
        );
    }

    /// The same AppleScript without the privileges, so no dialog.
    #[test]
    fn the_shell_gets_the_values_as_they_are() {
        let plain = APPLESCRIPT.replace(
            " with prompt \"LiveCapsule changes how sudo asks for your password.\" with administrator privileges",
            "",
        );
        assert!(!plain.contains("administrator"));
        let odd = "it's \"a\" $(path); `x`";
        let output = Command::new("/usr/bin/osascript")
            .args([
                "-e",
                &plain,
                "#\nprintf '%s|' \"$0\" \"$@\"",
                "install",
                odd,
            ])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim_end(),
            format!("livecapsule|install|{odd}|")
        );
    }

    #[test]
    fn the_module_is_looked_for_in_the_app_only() {
        let exe = Path::new("/Applications/LiveCapsule.app/Contents/MacOS/livecapsule");
        assert_eq!(
            module_beside(exe).unwrap(),
            Path::new("/Applications/LiveCapsule.app/Contents/Frameworks/pam_livecapsule.so")
        );
        assert_eq!(
            module_beside(Path::new("/x/target/debug/livecapsule")),
            None
        );
    }

    #[test]
    fn canceling_is_told_apart_from_failing() {
        assert_eq!(
            explain("0:1: execution error: User canceled. (-128)\n"),
            CANCELED
        );
        assert_eq!(
            explain("0:1: execution error: sudo_local is in the way (1)\n"),
            "sudo_local is in the way"
        );
        assert!(!has_block("auth sufficient pam_tid.so\n"));
        assert!(has_block("# LiveCapsule begin\nauth optional x\n"));
    }
}
