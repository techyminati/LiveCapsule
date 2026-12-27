// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The system's own `curl`, which comes with Windows and macOS and spares the
//! app a network stack.

use std::process::Command;

/// `https` only, and `-q` first so that no `.curlrc` can add tracing, which
/// would record a private link.
const ARGS: &[&str] = &[
    "-q",
    "--fail",
    "--silent",
    "--globoff",
    "--proto",
    "=https",
    "--proto-redir",
    "=https",
    "--max-time",
    "20",
    "--user-agent",
    "LiveCapsule",
];

pub fn command() -> Command {
    let mut command = system("curl");
    command.args(ARGS);
    command
}

/// A program that comes with the system.
#[cfg(not(windows))]
pub fn system(program: &str) -> Command {
    Command::new(program)
}

/// The full path, so that no other `curl.exe` is given a private link, and
/// without a console window.
#[cfg(windows)]
pub fn system(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let path = std::path::Path::new(&root)
        .join("System32")
        .join(program)
        .with_extension("exe");
    let mut command = Command::new(path);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_curlrc_and_speaks_https_only() {
        let command = command();
        let args: Vec<_> = command.get_args().filter_map(|a| a.to_str()).collect();
        // curl honors `-q` only as the first argument.
        assert_eq!(args.first(), Some(&"-q"));
        for option in ["--proto", "--proto-redir"] {
            let at = args.iter().position(|a| *a == option).expect(option);
            assert_eq!(args[at + 1], "=https");
        }
    }
}
