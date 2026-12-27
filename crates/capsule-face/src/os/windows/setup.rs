// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Installs the sign-in provider. That takes administrator rights, so the app
//! starts itself once more, elevated, to do just that.
//!
//! LogonUI loads the DLL as SYSTEM: it is only ever registered from a folder
//! under Program Files, where a normal user cannot write.

use super::{pcwstr, wide, wire};
use crate::lock::Readiness;
use std::path::{Path, PathBuf};
use std::thread;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, IsWow64Process2, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, SHGetKnownFolderPath, ShellExecuteExW, KF_FLAG_DEFAULT,
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const DLL: &str = "capsule_signin.dll";
const INSTALL: &str = "--face-signin-setup";
const REMOVE: &str = "--face-signin-remove";

const PROVIDERS: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers";
const CLASSES: &str = r"SOFTWARE\Classes\CLSID";
const PARENT: &str = r"SOFTWARE\LiveCapsule";
const OURS: &str = r"SOFTWARE\LiveCapsule\SignIn";
const VERSION: &str = "Version";
const NAME: &str = "LiveCapsule face unlock";

// Exit codes of the elevated copy.
const NO_DLL: u8 = 1;
const NO_COPY: u8 = 2;
const NO_REGISTRY: u8 = 3;

fn provider_key() -> String {
    format!(r"{PROVIDERS}\{}", wire::CLSID_TEXT)
}

fn class_key() -> String {
    format!(r"{CLASSES}\{}", wire::CLSID_TEXT)
}

fn server_key() -> String {
    format!(r"{}\InprocServer32", class_key())
}

/// Asked of the system, not of the environment, which a user can change.
fn install_folder() -> Option<PathBuf> {
    // SAFETY: the returned string is allocated for us and freed here.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0.cast_const().cast()));
        Some(PathBuf::from(text?).join("LiveCapsule"))
    }
}

/// LogonUI is a native program and cannot load a DLL built for another machine,
/// as an x64 copy of the app running on ARM would install.
fn right_machine() -> bool {
    let built_for = if cfg!(target_arch = "aarch64") {
        IMAGE_FILE_MACHINE_ARM64
    } else {
        IMAGE_FILE_MACHINE_AMD64
    };
    let mut process = IMAGE_FILE_MACHINE::default();
    let mut native = IMAGE_FILE_MACHINE::default();
    // SAFETY: the current process and two writable out values.
    let asked = unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, Some(&mut native)) };
    asked.is_ok() && native == built_for
}

fn read_text(key: &str, value: &str) -> Option<String> {
    let (key, value) = (wide(key), wide(value));
    let mut data = [0u16; 520];
    let mut size = size_of_val(&data) as u32;
    // SAFETY: both strings are null terminated and `size` states the capacity.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            pcwstr(&key),
            pcwstr(&value),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    let length = data.iter().position(|&c| c == 0).unwrap_or(data.len());
    Some(String::from_utf16_lossy(&data[..length]))
}

fn write_text(key: &str, value: Option<&str>, text: &str) -> windows::core::Result<()> {
    let key = wide(key);
    let value = value.map(wide);
    let name = value.as_deref().map_or(PCWSTR::null(), pcwstr);
    let data: Vec<u8> = wide(text).iter().flat_map(|c| c.to_le_bytes()).collect();
    let mut handle = HKEY::default();
    // SAFETY: null terminated strings, and the key is closed before returning.
    unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            pcwstr(&key),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE | KEY_WOW64_64KEY,
            None,
            &mut handle,
            None,
        )
        .ok()?;
        let written = RegSetValueExW(handle, name, None, REG_SZ, Some(&data)).ok();
        let _ = RegCloseKey(handle);
        written
    }
}

/// Removes a key with all that is under it. A missing one is fine.
fn delete_key(parent: &str, name: &str) -> windows::core::Result<()> {
    let (parent, name) = (wide(parent), wide(name));
    let mut handle = HKEY::default();
    // SAFETY: null terminated strings, and the key is closed before returning.
    unsafe {
        let opened = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            pcwstr(&parent),
            None,
            KEY_ALL_ACCESS | KEY_WOW64_64KEY,
            &mut handle,
        );
        if opened == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        opened.ok()?;
        let deleted = RegDeleteTreeW(handle, pcwstr(&name));
        let _ = RegCloseKey(handle);
        if deleted == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        deleted.ok()
    }
}

fn registered() -> bool {
    read_text(&provider_key(), "").is_some() || read_text(&server_key(), "").is_some()
}

/// The provider is registered, is the file we put there, and is recent enough.
fn installed() -> bool {
    let Some(dll) = install_folder().map(|folder| folder.join(DLL)) else {
        return false;
    };
    let server = read_text(&server_key(), "");
    read_text(&provider_key(), "").is_some()
        && server.is_some_and(|server| dll.to_string_lossy().eq_ignore_ascii_case(&server))
        && read_text(OURS, VERSION).is_some_and(|v| v == wire::PROVIDER_VERSION.to_string())
        && dll.is_file()
}

pub fn readiness() -> Readiness {
    if !right_machine() {
        Readiness::Unsupported
    } else if installed() {
        Readiness::Ready
    } else {
        Readiness::NeedsSetup
    }
}

/// Starts this program again as an administrator and waits for it.
fn elevated(option: &'static str) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| format!("cannot find the app: {e}"))?;
    thread::spawn(move || run_as_administrator(&program, option))
        .join()
        .unwrap_or_else(|_| Err("setup failed".into()))
}

fn run_as_administrator(program: &Path, option: &str) -> Result<(), String> {
    let verb = wide("runas");
    let file = HSTRING::from(program.as_os_str());
    let parameters = wide(option);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: pcwstr(&verb),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: pcwstr(&parameters),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call; the process handle is closed here.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = match ShellExecuteExW(&mut info) {
            Err(error) => Err(format!("Windows did not allow the setup: {error}")),
            Ok(()) if info.hProcess.is_invalid() => Err("the setup did not start".into()),
            Ok(()) => {
                let mut code = 0;
                let done = WaitForSingleObject(info.hProcess, 60_000) == WAIT_OBJECT_0
                    && GetExitCodeProcess(info.hProcess, &mut code).is_ok();
                let _ = CloseHandle(info.hProcess);
                match u8::try_from(code) {
                    _ if !done => Err("the setup did not finish".into()),
                    Ok(0) => Ok(()),
                    Ok(NO_DLL) => Err(format!("{DLL} is missing next to the app")),
                    Ok(NO_COPY) => Err("cannot write to Program Files".into()),
                    _ => Err("cannot change the registry".into()),
                }
            }
        };
        if com.is_ok() {
            CoUninitialize();
        }
        result
    }
}

pub fn set_up() -> Result<(), String> {
    if !right_machine() {
        return Err("this copy of the app is not built for this computer".into());
    }
    elevated(INSTALL)?;
    if installed() {
        Ok(())
    } else {
        Err("the setup did not take".into())
    }
}

pub fn tear_down() -> Result<(), String> {
    let file = install_folder().is_some_and(|folder| folder.join(DLL).exists());
    if !file && !registered() {
        return Ok(());
    }
    elevated(REMOVE)
}

/// Deletes a file now, or at the next start when it is still loaded.
fn delete(path: &Path) {
    if std::fs::remove_file(path).is_ok() || !path.exists() {
        return;
    }
    let path = HSTRING::from(path.as_os_str());
    // SAFETY: a null terminated path; no new name means delete.
    let _ = unsafe {
        MoveFileExW(
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        )
    };
}

fn install() -> Result<(), u8> {
    let source = std::env::current_exe()
        .ok()
        .and_then(|program| Some(program.parent()?.join(DLL)))
        .filter(|source| source.is_file())
        .ok_or(NO_DLL)?;
    let folder = install_folder().ok_or(NO_COPY)?;
    std::fs::create_dir_all(&folder).map_err(|_| NO_COPY)?;
    let target = folder.join(DLL);
    let fresh = folder.join("capsule_signin.new");
    std::fs::copy(&source, &fresh).map_err(|_| NO_COPY)?;
    // A loaded DLL cannot be overwritten, but it can be moved out of the way.
    if target.exists() {
        let old = folder.join("capsule_signin.old");
        delete(&old);
        std::fs::rename(&target, &old).map_err(|_| NO_COPY)?;
        delete(&old);
    }
    std::fs::rename(&fresh, &target).map_err(|_| NO_COPY)?;

    let server = server_key();
    let version = wire::PROVIDER_VERSION.to_string();
    // Listed as a provider last, when everything it points to is in place.
    write_text(&class_key(), None, NAME)
        .and_then(|()| write_text(&server, None, &target.to_string_lossy()))
        .and_then(|()| write_text(&server, Some("ThreadingModel"), "Apartment"))
        .and_then(|()| write_text(OURS, Some(VERSION), &version))
        .and_then(|()| write_text(&provider_key(), None, NAME))
        .map_err(|_| NO_REGISTRY)
}

fn remove() -> Result<(), u8> {
    // Unlisted first, so that LogonUI stops asking for it.
    delete_key(PROVIDERS, wire::CLSID_TEXT)
        .and_then(|()| delete_key(CLASSES, wire::CLSID_TEXT))
        .and_then(|()| delete_key(PARENT, "SignIn"))
        .map_err(|_| NO_REGISTRY)?;
    if let Some(folder) = install_folder() {
        delete(&folder.join(DLL));
        delete(&folder.join("capsule_signin.new"));
        delete(&folder.join("capsule_signin.old"));
        // Only goes when empty.
        let _ = std::fs::remove_dir(&folder);
    }
    Ok(())
}

/// For `main`, before anything else: runs the step the app was started elevated
/// for, and returns the exit code. `None` for an ordinary start.
pub fn setup_command() -> Option<u8> {
    let result = match std::env::args().nth(1)?.as_str() {
        INSTALL => install(),
        REMOVE => remove(),
        _ => return None,
    };
    Some(result.err().unwrap_or(0))
}
