// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Starts LiveCapsule at login. Each system has its own mechanism; the
//! functions that write files take their folder as an argument so tests can
//! use a temporary one.

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2_foundation::{NSString, NSURL};
    use std::ffi::{c_char, c_int, c_void};
    use std::fs;
    use std::path::{Path, PathBuf};

    const LABEL: &str = "com.techyminati.livecapsule";
    /// Up to version 1.4.
    const FORMER: &str = "dev.livecapsule.desktop";
    /// The copy in Applications, which a restart does not remove.
    const INSTALLED: &str = "/Applications/LiveCapsule.app";
    const NOT_LASTING: &str =
        "LiveCapsule is running from a temporary copy, which will be gone after a restart. \
         Move LiveCapsule to the Applications folder, open it from there, and turn this on again.";

    extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const RTLD_LAZY: c_int = 1;
    /// Not in the public headers. Looked up at run time so that a missing
    /// symbol never stops the app from starting.
    type Original = unsafe extern "C" fn(*const c_void, *mut *mut c_void) -> *mut c_void;

    pub fn is_enabled() -> bool {
        crate::paths::home().is_some_and(|home| agent_path(&home).exists())
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let home = crate::paths::home().ok_or_else(|| "no home folder".to_string())?;
        let path = agent_path(&home);
        if !enabled {
            return match fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.to_string()),
            };
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let program = lasting_program(&exe, &home).ok_or_else(|| NOT_LASTING.to_string())?;
        let program = program
            .to_str()
            .ok_or_else(|| "executable path is not UTF-8".to_string())?;
        fs::create_dir_all(path.parent().unwrap_or(&home)).map_err(|e| e.to_string())?;
        fs::write(&path, plist(program)).map_err(|e| e.to_string())
    }

    /// Run at every start. Gives the agent of a version that had another id
    /// the one of today, and points an agent at a copy that is gone or
    /// temporary to this copy's lasting path.
    pub fn update_agent() {
        let Some(home) = crate::paths::home() else {
            return;
        };
        if let Err(error) = rename_agent(&home) {
            log::warn!("could not rename the login item: {error}");
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => return log::warn!("could not repair the login item: {error}"),
        };
        if let Err(error) = repair_agent(&home, &exe) {
            log::warn!("could not repair the login item: {error}");
        }
    }

    fn rename_agent(home: &Path) -> std::io::Result<()> {
        let former = agent(home, FORMER);
        let text = match fs::read_to_string(&former) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            text => text?,
        };
        let path = agent_path(home);
        if !path.exists() {
            // It starts the same copy of the app, which may not be this one.
            let label = |id| format!("<string>{id}</string>");
            fs::write(&path, text.replace(&label(FORMER), &label(LABEL)))?;
        }
        fs::remove_file(&former)
    }

    fn repair_agent(home: &Path, exe: &Path) -> std::io::Result<()> {
        let path = agent_path(home);
        let text = match fs::read_to_string(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            text => text?,
        };
        let lasting = lasting_program(exe, home);
        match repaired_agent(&text, lasting.as_deref(), Path::exists) {
            Repair::Keep => Ok(()),
            Repair::Rewrite(text) => fs::write(&path, text),
            Repair::NoLastingPath => {
                log::warn!("the login item starts a copy that is gone or temporary: {NOT_LASTING}");
                Ok(())
            }
        }
    }

    /// The executable that a restart will still find: this copy when it is
    /// not temporary, else the original download or an installed copy.
    pub fn lasting_program(exe: &Path, home: &Path) -> Option<PathBuf> {
        choose_program(exe, home, original_bundle, Path::exists)
    }

    fn choose_program(
        exe: &Path,
        home: &Path,
        original: impl Fn(&Path) -> Option<PathBuf>,
        exists: impl Fn(&Path) -> bool,
    ) -> Option<PathBuf> {
        if !is_temporary(exe) {
            return Some(exe.to_path_buf());
        }
        let name = exe.file_name()?;
        // A disk image has no original for macOS to find, so only the
        // installed copies count there.
        let from_download = exe
            .ancestors()
            .nth(3)
            .filter(|_| !exe.starts_with("/Volumes"))
            .and_then(&original);
        from_download
            .into_iter()
            .chain([INSTALLED.into(), home.join("Applications/LiveCapsule.app")])
            .map(|bundle| bundle.join("Contents/MacOS").join(name))
            .find(|program| exists(program))
    }

    /// Copies that macOS runs from a throwaway place or from a disk image.
    fn is_temporary(exe: &Path) -> bool {
        exe.starts_with("/Volumes")
            || exe
                .components()
                .any(|part| part.as_os_str() == "AppTranslocation")
    }

    /// The app bundle that a translocated copy was downloaded to, as the
    /// Security framework knows it.
    fn original_bundle(bundle: &Path) -> Option<PathBuf> {
        let path = bundle.to_str()?;
        let framework = c"/System/Library/Frameworks/Security.framework/Security";
        // SAFETY: a valid C string; dlopen reports failure as null.
        let handle = unsafe { dlopen(framework.as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: a live handle and a valid C string.
        let symbol = unsafe { dlsym(handle, c"SecTranslocateCreateOriginalPathForURL".as_ptr()) };
        if symbol.is_null() {
            return None;
        }
        // SAFETY: the function has this signature in Security.framework, and
        // the URL stays alive for the call. The result is owned by us.
        unsafe {
            let function = std::mem::transmute::<*mut c_void, Original>(symbol);
            let url = NSURL::fileURLWithPath(&NSString::from_str(path));
            let original = function(&*url as *const NSURL as *const c_void, std::ptr::null_mut());
            let original = Retained::from_raw(original as *mut NSURL)?;
            Some(PathBuf::from(original.path()?.to_string()))
        }
    }

    /// The file for this person's agent, the one that is run at login.
    fn agent(home: &Path, id: &str) -> PathBuf {
        home.join("Library/LaunchAgents")
            .join(format!("{id}.plist"))
    }

    /// The launch agent file for this person.
    pub fn agent_path(home: &Path) -> PathBuf {
        agent(home, LABEL)
    }

    /// What the agent file should say now.
    #[derive(Debug, PartialEq)]
    enum Repair {
        Keep,
        Rewrite(String),
        NoLastingPath,
    }

    fn repaired_agent(
        text: &str,
        lasting: Option<&Path>,
        exists: impl Fn(&Path) -> bool,
    ) -> Repair {
        let ours = text.contains(&format!("<string>{LABEL}</string>"));
        let Some(program) = program_of(text).filter(|_| ours) else {
            return Repair::Keep;
        };
        let program = PathBuf::from(program);
        if !is_temporary(&program) && exists(&program) {
            return Repair::Keep;
        }
        match lasting.and_then(Path::to_str) {
            Some(lasting) => Repair::Rewrite(plist(lasting)),
            None => Repair::NoLastingPath,
        }
    }

    /// The first string of the program arguments, unescaped, if the file has one.
    fn program_of(text: &str) -> Option<String> {
        let after = text.split_once("<key>ProgramArguments</key>")?.1;
        let start = after.find("<string>")? + "<string>".len();
        let rest = &after[start..];
        unescape(&rest[..rest.find("</string>")?])
    }

    /// The reverse of `xml_escape`. Anything else is an entity we did not write.
    fn unescape(text: &str) -> Option<String> {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('&') {
            out.push_str(&rest[..at]);
            let end = rest[at..].find(';')? + at;
            out.push(match &rest[at..=end] {
                "&amp;" => '&',
                "&lt;" => '<',
                "&gt;" => '>',
                "&quot;" => '"',
                "&apos;" => '\'',
                _ => return None,
            });
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        Some(out)
    }

    /// The program arguments of the agent are the executable itself, also
    /// when it lives inside an app bundle, so the agent starts the same binary
    /// the person launched.
    pub fn plist(exe: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>\n\
             \t<string>{LABEL}</string>\n\
             \t<key>ProgramArguments</key>\n\
             \t<array>\n\
             \t\t<string>{}</string>\n\
             \t</array>\n\
             \t<key>RunAtLoad</key>\n\
             \t<true/>\n\
             </dict>\n\
             </plist>\n",
            xml_escape(exe)
        )
    }

    fn xml_escape(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                other => out.push(other),
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const TRANSLOCATED: &str = "/private/var/folders/vl/x/T/AppTranslocation/UUID/d/LiveCapsule.app/Contents/MacOS/livecapsule";
        const DOWNLOAD: &str = "/Users/someone/Downloads/LiveCapsule.app";
        const EXE: &str = "livecapsule";

        fn installed() -> String {
            format!("{INSTALLED}/Contents/MacOS/{EXE}")
        }

        #[test]
        fn plist_escapes_the_path_and_runs_at_load() {
            let text = plist("/Applications/Live & <Capsule>.app/Contents/MacOS/livecapsule");
            assert!(text.contains(
                "<string>/Applications/Live &amp; &lt;Capsule&gt;.app/Contents/MacOS/livecapsule</string>"
            ));
            assert!(text.contains("<key>RunAtLoad</key>\n\t<true/>"));
            assert!(text.contains("<string>com.techyminati.livecapsule</string>"));
        }

        #[test]
        fn escaped_path_comes_back_unchanged() {
            let path = "/Users/a&b/<x>/\"y\"/it's/100%/livecapsule";
            assert_eq!(program_of(&plist(path)).as_deref(), Some(path));
        }

        #[test]
        fn unknown_entity_is_not_read() {
            let text = plist("/a/b").replace("<string>/a/b</string>", "<string>/a&nbsp;b</string>");
            assert_eq!(program_of(&text), None);
        }

        #[test]
        fn translocated_copy_gives_the_original_download() {
            let original = |bundle: &Path| {
                (bundle == Path::new(TRANSLOCATED).ancestors().nth(3)?)
                    .then(|| PathBuf::from(DOWNLOAD))
            };
            let exists = |p: &Path| p == Path::new(DOWNLOAD).join("Contents/MacOS").join(EXE);
            let home = Path::new("/Users/someone");
            assert_eq!(
                choose_program(Path::new(TRANSLOCATED), home, original, exists),
                Some(Path::new(DOWNLOAD).join("Contents/MacOS").join(EXE))
            );
        }

        #[test]
        fn translocated_copy_without_original_uses_applications() {
            let exists = |p: &Path| p == Path::new(&installed());
            let home = Path::new("/Users/someone");
            assert_eq!(
                choose_program(Path::new(TRANSLOCATED), home, |_| None, exists),
                Some(PathBuf::from(installed()))
            );
        }

        #[test]
        fn disk_image_prefers_the_applications_copy() {
            let image = "/Volumes/LiveCapsule/LiveCapsule.app/Contents/MacOS/livecapsule";
            let home = Path::new("/Users/someone");
            let original = |_: &Path| panic!("no original for a disk image");
            assert_eq!(
                choose_program(Path::new(image), home, original, |p| p
                    == Path::new(&installed())),
                Some(PathBuf::from(installed()))
            );
            assert_eq!(
                choose_program(Path::new(image), home, original, |_| false),
                None
            );
        }

        #[test]
        fn nothing_known_gives_no_path() {
            let home = Path::new("/Users/someone");
            assert_eq!(
                choose_program(Path::new(TRANSLOCATED), home, |_| None, |_| false),
                None
            );
        }

        #[test]
        fn copy_that_is_not_temporary_is_its_own_path() {
            let exe =
                Path::new("/Users/someone/Downloads/LiveCapsule.app/Contents/MacOS/livecapsule");
            let home = Path::new("/Users/someone");
            assert_eq!(
                choose_program(exe, home, |_| None, |_| false),
                Some(exe.to_path_buf())
            );
        }

        #[test]
        fn healthy_agent_is_left_alone() {
            let text = plist(&installed());
            let lasting = PathBuf::from(
                "/Users/someone/Downloads/LiveCapsule.app/Contents/MacOS/livecapsule",
            );
            assert_eq!(
                repaired_agent(&text, Some(&lasting), |_| true),
                Repair::Keep
            );
        }

        #[test]
        fn dead_or_translocated_agent_is_repaired() {
            let lasting = PathBuf::from(installed());
            let dead = plist(TRANSLOCATED);
            assert_eq!(
                repaired_agent(&dead, Some(&lasting), |_| false),
                Repair::Rewrite(plist(&installed()))
            );
            // The translocated copy still exists while it runs, but not after a restart.
            assert_eq!(
                repaired_agent(&dead, Some(&lasting), |_| true),
                Repair::Rewrite(plist(&installed()))
            );
        }

        #[test]
        fn agent_without_a_lasting_path_is_left_for_a_warning() {
            assert_eq!(
                repaired_agent(&plist(TRANSLOCATED), None, |_| false),
                Repair::NoLastingPath
            );
        }

        #[test]
        fn file_we_cannot_read_is_not_touched() {
            let text = "<plist><dict><key>Label</key><string>com.techyminati.livecapsule</string></dict></plist>";
            assert_eq!(repaired_agent(text, None, |_| false), Repair::Keep);
            assert_eq!(repaired_agent("not ours", None, |_| false), Repair::Keep);
        }

        #[test]
        fn repair_rewrites_the_file_in_the_test_folder() {
            let home = crate::paths::test_dir("repair");
            let path = agent_path(&home);
            fs::create_dir_all(path.parent().expect("folder")).expect("create");
            fs::write(&path, plist(TRANSLOCATED)).expect("write");
            let exe = PathBuf::from(installed());
            repair_agent(&home, &exe).expect("repair");
            assert_eq!(
                fs::read_to_string(&path).expect("read"),
                plist(&installed())
            );
            let _ = fs::remove_dir_all(&home);
        }

        #[test]
        fn agent_lives_in_launch_agents() {
            let path = agent_path(Path::new("/Users/someone"));
            assert_eq!(
                path,
                Path::new("/Users/someone/Library/LaunchAgents/com.techyminati.livecapsule.plist")
            );
        }

        #[test]
        fn the_agent_of_an_older_version_gets_the_new_name() {
            let home = crate::paths::test_dir("agent");
            let (former, new) = (agent(&home, FORMER), agent_path(&home));
            // There may be none.
            rename_agent(&home).expect("nothing to do");
            assert!(!new.exists());
            fs::create_dir_all(new.parent().expect("folder")).expect("create");
            let exe = "/Applications/LiveCapsule.app/Contents/MacOS/livecapsule";
            fs::write(&former, plist(exe).replace(LABEL, FORMER)).expect("write");
            rename_agent(&home).expect("rename");
            assert!(!former.exists());
            assert_eq!(fs::read_to_string(&new).expect("read"), plist(exe));
            // One that is there already stays as it is.
            fs::write(&former, "old").expect("write");
            rename_agent(&home).expect("rename");
            assert!(!former.exists());
            assert_eq!(fs::read_to_string(&new).expect("read"), plist(exe));
            let _ = fs::remove_dir_all(&home);
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::fs;
    use std::path::{Path, PathBuf};

    pub fn is_enabled() -> bool {
        crate::paths::xdg_config_home().is_some_and(|config| entry_path(&config).exists())
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let config =
            crate::paths::xdg_config_home().ok_or_else(|| "no config folder".to_string())?;
        let path = entry_path(&config);
        if !enabled {
            return match fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.to_string()),
            };
        }
        // An AppImage's own file path changes between runs; $APPIMAGE names
        // the file that was actually launched.
        let exe = match crate::paths::absolute_env("APPIMAGE") {
            Some(appimage) => appimage,
            None => std::env::current_exe().map_err(|e| e.to_string())?,
        };
        let exe = exe
            .to_str()
            .ok_or_else(|| "executable path is not UTF-8".to_string())?;
        let entry = desktop_entry(exe)?;
        fs::create_dir_all(path.parent().unwrap_or(&config)).map_err(|e| e.to_string())?;
        fs::write(&path, entry).map_err(|e| e.to_string())
    }

    /// The autostart entry for this person.
    pub fn entry_path(config: &Path) -> PathBuf {
        config.join("autostart").join("livecapsule.desktop")
    }

    /// A desktop entry whose `Exec` line is escaped at both levels: the
    /// argument quoting the Desktop Entry spec defines, then the backslash
    /// escapes of a string value.
    pub fn desktop_entry(exe: &str) -> Result<String, String> {
        if exe.contains(['\n', '\r']) {
            return Err("executable path contains a line break".into());
        }
        let exec = exec_value(exe);
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=LiveCapsule\nExec={exec}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        ))
    }

    fn exec_value(exe: &str) -> String {
        const SPECIAL: &[char] = &[
            ' ', '\t', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(', ')',
            '`',
        ];
        let argument = if exe.contains(SPECIAL) {
            let mut quoted = String::from("\"");
            for c in exe.chars() {
                if matches!(c, '"' | '`' | '$' | '\\') {
                    quoted.push('\\');
                }
                quoted.push(c);
            }
            quoted.push('"');
            quoted
        } else {
            exe.to_string()
        };
        // `%` starts a field code in Exec, so a literal one is written `%%`.
        argument.replace('%', "%%").replace('\\', "\\\\")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn plain_path_is_not_quoted() {
            assert_eq!(exec_value("/opt/livecapsule"), "/opt/livecapsule");
        }

        #[test]
        fn path_with_space_is_quoted() {
            assert_eq!(
                exec_value("/opt/My Apps/livecapsule"),
                "\"/opt/My Apps/livecapsule\""
            );
        }

        #[test]
        fn percent_is_doubled() {
            assert_eq!(
                exec_value("/opt/100%/livecapsule"),
                "/opt/100%%/livecapsule"
            );
        }

        #[test]
        fn quotes_and_dollars_are_escaped_twice() {
            // Argument level: \" and \$. String level doubles each backslash.
            assert_eq!(exec_value("/a b\"$/x"), "\"/a b\\\\\"\\\\$/x\"");
        }

        #[test]
        fn line_break_is_refused() {
            assert!(desktop_entry("/opt/a\nb").is_err());
        }

        #[test]
        fn entry_path_uses_config_autostart_folder() {
            assert_eq!(
                entry_path(Path::new("/home/me/.config")),
                Path::new("/home/me/.config/autostart/livecapsule.desktop")
            );
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
    };

    const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const VALUE: PCWSTR = w!("LiveCapsule");

    /// An open registry key, closed on drop.
    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the handle came from RegOpenKeyExW and is closed only here.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn open(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Result<Key, String> {
        let mut key = HKEY::default();
        // SAFETY: RUN_KEY is a valid, nul-terminated wide string and `key` is a valid out pointer.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, Some(0), access, &mut key) };
        if status == ERROR_SUCCESS {
            Ok(Key(key))
        } else {
            Err(format!("could not open the Run key: error {}", status.0))
        }
    }

    pub fn is_enabled() -> bool {
        let Ok(key) = open(KEY_QUERY_VALUE) else {
            return false;
        };
        // SAFETY: no data buffer is requested; the call only reports whether the value exists.
        let status = unsafe { RegQueryValueExW(key.0, VALUE, None, None, None, None) };
        status == ERROR_SUCCESS
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let key = open(KEY_SET_VALUE)?;
        if !enabled {
            // SAFETY: VALUE is a valid wide string and `key` is open with write access.
            let status = unsafe { RegDeleteValueW(key.0, VALUE) };
            return if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!(
                    "could not remove the Run value: error {}",
                    status.0
                ))
            };
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe
            .to_str()
            .ok_or_else(|| "executable path is not UTF-8".to_string())?;
        let data: Vec<u8> = run_value(exe)
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        // SAFETY: `data` is a UTF-16 buffer with its terminating nul, and its length is passed in bytes.
        let status = unsafe { RegSetValueExW(key.0, VALUE, Some(0), REG_SZ, Some(&data)) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("could not write the Run value: error {}", status.0))
        }
    }

    /// The command Windows runs at sign-in. The quotes keep a path with spaces intact.
    pub fn run_value(exe: &str) -> String {
        format!("\"{exe}\"")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn path_is_quoted() {
            assert_eq!(
                run_value(r"C:\Program Files\LiveCapsule\livecapsule.exe"),
                r#""C:\Program Files\LiveCapsule\livecapsule.exe""#
            );
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod imp {
    pub fn is_enabled() -> bool {
        false
    }

    pub fn set_enabled(_enabled: bool) -> Result<(), String> {
        Err("open at login is not supported on this system".into())
    }
}

#[cfg(target_os = "macos")]
pub use imp::update_agent;
pub use imp::{is_enabled, set_enabled};
