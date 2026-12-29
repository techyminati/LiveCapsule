// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! A random key that DPAPI keeps for this Windows user, handed out after the
//! person has proven who they are, or without asking when they did so lately,
//! and AES-GCM for what is sealed with it.
//!
//! The proof is the app's own rule: DPAPI would give the key to any program of
//! the same user.

use super::{logic, pcwstr, wide};
use crate::vault::{Secret, Vault, VaultError};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use windows::core::{factory, HSTRING, PCWSTR, PWSTR};
use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_LOGON_FAILURE, ERROR_SUCCESS, HANDLE, HLOCAL, HWND,
};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};
use windows::Win32::Security::Credentials::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, LogonUserW, TokenUser, LOGON32_LOGON_INTERACTIVE,
    LOGON32_PROVIDER_DEFAULT, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::WinRT::{
    IUserConsentVerifierInterop, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SetForegroundWindow, ShowWindow, SW_SHOW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use zeroize::{Zeroize, Zeroizing};

const KEY: usize = 32;
const NONCE: usize = 12;
const TAG: usize = 16;
const FORMAT: u8 = 1;
/// Ties the DPAPI blob to its use.
const ENTROPY: &[u8] = b"LiveCapsule face unlock key";
const WRONG_PASSWORDS: u32 = 3;

type Key = Zeroizing<[u8; KEY]>;

/// Shared by every handle to the vault.
static OPEN: Mutex<Option<Key>> = Mutex::new(None);
/// Held while asking, so that two callers do not show two dialogs.
static ASKING: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct System;

pub fn system() -> Arc<dyn Vault> {
    Arc::new(System)
}

fn other(what: &str, error: impl std::fmt::Display) -> VaultError {
    VaultError::Other(format!("{what}: {error}"))
}

fn folder() -> Result<PathBuf, VaultError> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("LiveCapsule").join("face"))
        .ok_or_else(|| VaultError::Other("there is no local data folder".into()))
}

/// Never leaves half a file under `name`.
fn write_whole(name: &str, bytes: &[u8]) -> Result<(), VaultError> {
    let folder = folder()?;
    let fail = |e| other("cannot save", e);
    std::fs::create_dir_all(&folder).map_err(fail)?;
    let fresh = folder.join(format!("{name}.new"));
    std::fs::write(&fresh, bytes).map_err(fail)?;
    std::fs::rename(&fresh, folder.join(name)).map_err(fail)
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

/// Copies what DPAPI allocated, then wipes and frees it.
fn take_blob(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
    // SAFETY: DPAPI filled `out` with a buffer of `cbData` bytes that is ours.
    unsafe {
        let data = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let copy = Zeroizing::new(data.to_vec());
        data.zeroize();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        copy
    }
}

fn protect(plain: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input blobs are only read, and `out` is taken over.
    unsafe {
        CryptProtectData(
            &blob(plain),
            PCWSTR::null(),
            Some(&blob(ENTROPY)),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|e| other("cannot protect the key", e))?;
    Ok(take_blob(out))
}

fn unprotect(sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`.
    unsafe {
        CryptUnprotectData(
            &blob(sealed),
            None,
            Some(&blob(ENTROPY)),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|_| VaultError::Unreadable)?;
    Ok(take_blob(out))
}

fn random(bytes: &mut [u8]) -> Result<(), VaultError> {
    // SAFETY: fills exactly the slice.
    unsafe { BCryptGenRandom(None, bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|e| other("no random numbers", e))
}

struct CipherKey(BCRYPT_KEY_HANDLE);

impl CipherKey {
    fn new(key: &[u8; KEY]) -> Result<Self, VaultError> {
        let mut handle = BCRYPT_KEY_HANDLE::default();
        // SAFETY: the pseudo handle for AES-GCM, available since Windows 10.
        unsafe { BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut handle, None, key, 0) }
            .ok()
            .map_err(|e| other("cannot use the key", e))?;
        Ok(Self(handle))
    }
}

impl Drop for CipherKey {
    fn drop(&mut self) {
        // SAFETY: created in `new` and destroyed only here.
        let _ = unsafe { BCryptDestroyKey(self.0) };
    }
}

fn mode(nonce: &mut [u8], tag: &mut [u8]) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: nonce.len() as u32,
        pbTag: tag.as_mut_ptr(),
        cbTag: tag.len() as u32,
        ..Default::default()
    }
}

/// Version, nonce, tag, then the ciphertext.
fn encrypt(key: &[u8; KEY], plain: &[u8]) -> Result<Vec<u8>, VaultError> {
    let key = CipherKey::new(key)?;
    let mut nonce = [0; NONCE];
    random(&mut nonce)?;
    let mut tag = [0; TAG];
    let mut sealed = vec![0; plain.len()];
    let info = mode(&mut nonce, &mut tag);
    let mut written = 0;
    // SAFETY: `info` points to `nonce` and `tag`, which outlive the call.
    unsafe {
        BCryptEncrypt(
            key.0,
            Some(plain),
            Some(std::ptr::from_ref(&info).cast()),
            None,
            Some(&mut sealed),
            &mut written,
            BCRYPT_FLAGS(0),
        )
    }
    .ok()
    .map_err(|e| other("cannot seal", e))?;
    Ok([&[FORMAT][..], &nonce, &tag, &sealed].concat())
}

fn decrypt(key: &[u8; KEY], sealed: &[u8]) -> Result<Secret, VaultError> {
    if sealed.len() < 1 + NONCE + TAG || sealed[0] != FORMAT {
        return Err(VaultError::Unreadable);
    }
    let key = CipherKey::new(key)?;
    let (head, body) = sealed[1..].split_at(NONCE + TAG);
    let mut nonce = [0; NONCE];
    let mut tag = [0; TAG];
    nonce.copy_from_slice(&head[..NONCE]);
    tag.copy_from_slice(&head[NONCE..]);
    let mut plain = Zeroizing::new(vec![0; body.len()]);
    let info = mode(&mut nonce, &mut tag);
    let mut written = 0;
    // SAFETY: as in `encrypt`.
    unsafe {
        BCryptDecrypt(
            key.0,
            Some(body),
            Some(std::ptr::from_ref(&info).cast()),
            None,
            Some(&mut plain),
            &mut written,
            BCRYPT_FLAGS(0),
        )
    }
    .ok()
    .map_err(|_| VaultError::Unreadable)?;
    Ok(Secret::new(std::mem::take(&mut *plain)))
}

/// The key on disk, made on first use.
fn load_key() -> Result<Key, VaultError> {
    let folder = folder()?;
    let mut key = Zeroizing::new([0; KEY]);
    match std::fs::read(folder.join("key")) {
        Ok(sealed) => {
            let plain = unprotect(&sealed)?;
            if plain.len() != KEY {
                return Err(VaultError::Unreadable);
            }
            key.copy_from_slice(&plain);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A new key would leave what is already sealed unreadable for good.
            if folder.join("password").exists() {
                return Err(VaultError::Unreadable);
            }
            random(&mut key[..])?;
            write_whole("key", &protect(&key[..])?)?;
        }
        Err(error) => return Err(other("cannot read the key", error)),
    }
    Ok(key)
}

/// A `TOKEN_USER` and the SID it points to, with the alignment of the former.
/// The pointer is into the buffer itself, so this is filled where it stays.
type TokenBuffer = [u64; 32];

fn token_user(token: HANDLE, buffer: &mut TokenBuffer) -> Option<PSID> {
    let mut length = 0;
    // SAFETY: the buffer's size is passed with it, and after a success it holds
    // a `TOKEN_USER`.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(buffer) as u32,
            &mut length,
        )
        .ok()?;
        Some((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// Whether the password signs in the very user the app runs as. One try for
/// each way of reading the name; wrong ones count toward a lockout.
fn check(name: &str, password: &[u16]) -> bool {
    let mut own = HANDLE::default();
    // SAFETY: our own process token, closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own) }.is_err() {
        return false;
    }
    let mut ours = [0; 32];
    let us = token_user(own, &mut ours);
    // SAFETY: opened above.
    let _ = unsafe { CloseHandle(own) };
    let Some(us) = us else {
        return false;
    };
    logic::logon_names(name).into_iter().any(|(domain, user)| {
        let user = wide(user);
        let domain = domain.map(wide);
        let mut token = HANDLE::default();
        // SAFETY: null terminated strings; the token is closed below.
        let signed_in = unsafe {
            LogonUserW(
                pcwstr(&user),
                domain.as_deref().map_or(PCWSTR::null(), pcwstr),
                pcwstr(password),
                LOGON32_LOGON_INTERACTIVE,
                LOGON32_PROVIDER_DEFAULT,
                &mut token,
            )
        };
        if signed_in.is_err() {
            return false;
        }
        let mut theirs = [0; 32];
        let same = token_user(token, &mut theirs)
            // SAFETY: both SIDs point into buffers that are still here.
            .is_some_and(|them| unsafe { EqualSid(us, them) }.is_ok());
        // SAFETY: the token just opened.
        let _ = unsafe { CloseHandle(token) };
        same
    })
}

fn own_name() -> Vec<u16> {
    let mut name = vec![0u16; 512];
    let mut length = name.len() as u32;
    // SAFETY: `length` states the capacity.
    let found = unsafe {
        GetUserNameExW(
            NameSamCompatible,
            Some(PWSTR(name.as_mut_ptr())),
            &mut length,
        )
    };
    name.truncate(if found { length as usize } else { 0 });
    name.push(0);
    name
}

/// Puts the user's name into the dialog ahead of time.
fn prefilled(name: &[u16]) -> Vec<u8> {
    let nothing = [0u16];
    let mut size = 0;
    // SAFETY: null terminated strings; the first call only asks the size.
    unsafe {
        let _ = CredPackAuthenticationBufferW(
            CRED_PACK_GENERIC_CREDENTIALS,
            pcwstr(name),
            pcwstr(&nothing),
            None,
            &mut size,
        );
        let mut buffer = vec![0; size as usize];
        if size == 0
            || CredPackAuthenticationBufferW(
                CRED_PACK_GENERIC_CREDENTIALS,
                pcwstr(name),
                pcwstr(&nothing),
                Some(buffer.as_mut_ptr()),
                &mut size,
            )
            .is_err()
        {
            buffer.clear();
        }
        buffer
    }
}

/// Shows the system's credentials dialog once. `None` when cancelled.
fn prompt(message: &str, failed: bool) -> Option<(String, Zeroizing<Vec<u16>>)> {
    let caption = wide("LiveCapsule");
    let message = wide(message);
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        pszCaptionText: pcwstr(&caption),
        pszMessageText: pcwstr(&message),
        ..Default::default()
    };
    let filled = prefilled(&own_name());
    let mut package = 0;
    let mut out = std::ptr::null_mut();
    let mut size = 0;
    let error = if failed { ERROR_LOGON_FAILURE.0 } else { 0 };
    // SAFETY: every pointer outlives the call; the buffer returned is wiped and
    // freed below.
    let status = unsafe {
        CredUIPromptForWindowsCredentialsW(
            Some(&info),
            error,
            &mut package,
            (!filled.is_empty()).then(|| filled.as_ptr().cast()),
            filled.len() as u32,
            &mut out,
            &mut size,
            None,
            CREDUIWIN_GENERIC,
        )
    };
    if status != ERROR_SUCCESS.0 || out.is_null() {
        return None;
    }
    let mut name = vec![0u16; 514];
    let mut domain = vec![0u16; 338];
    let mut password = Zeroizing::new(vec![0u16; 513]);
    let mut name_length = name.len() as u32;
    let mut domain_length = domain.len() as u32;
    let mut password_length = password.len() as u32;
    // SAFETY: each length states the capacity of its buffer. `out` holds
    // `size` bytes and is ours to wipe and free.
    let unpacked = unsafe {
        let unpacked = CredUnPackAuthenticationBufferW(
            CRED_PACK_FLAGS(0),
            out,
            size,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_length,
            Some(PWSTR(domain.as_mut_ptr())),
            Some(&mut domain_length),
            Some(PWSTR(password.as_mut_ptr())),
            &mut password_length,
        );
        std::slice::from_raw_parts_mut(out.cast::<u8>(), size as usize).zeroize();
        CoTaskMemFree(Some(out.cast_const()));
        unpacked
    };
    unpacked.ok()?;
    let text = |buffer: &[u16]| {
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    };
    let (mut name, domain) = (text(&name), text(&domain));
    if !domain.is_empty() && !name.contains('\\') {
        name = format!(r"{domain}\{name}");
    }
    let end = password.iter().position(|&c| c == 0)?;
    password.truncate(end + 1);
    Some((name, password))
}

/// UTF-16 to UTF-8, sized for the worst case so that no copy is left behind by
/// growing.
fn utf8(wide: &[u16]) -> Option<Secret> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(wide.len() * 3));
    let mut unit = Zeroizing::new([0; 4]);
    for c in char::decode_utf16(wide.iter().copied()) {
        bytes.extend_from_slice(c.ok()?.encode_utf8(&mut *unit).as_bytes());
    }
    Some(Secret::new(std::mem::take(&mut *bytes)))
}

/// Asks until the password is right, the person gives up, or three tries.
fn ask(message: &str) -> Option<Secret> {
    for attempt in 0..WRONG_PASSWORDS {
        let (name, password) = prompt(message, attempt > 0)?;
        // With its terminator, so one unit means empty.
        if password.len() > 1 && check(&name, &password) {
            return utf8(&password[..password.len() - 1]);
        }
    }
    None
}

/// A window of our own for Windows Hello to sit on.
struct Owner(HWND);

impl Owner {
    fn new() -> Option<Self> {
        let class = wide("STATIC");
        // SAFETY: an empty system-class window, destroyed on drop on this
        // thread.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                pcwstr(&class),
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            Some(Self(hwnd))
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: created by `new` on this thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Windows Hello or its PIN. `None` when Hello cannot be used here.
fn hello(message: &str) -> Option<bool> {
    let available = UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|request| request.get())
        .ok()?;
    if available != UserConsentVerifierAvailability::Available {
        return None;
    }
    let message = HSTRING::from(message);
    let owner = Owner::new();
    let on_window = owner.as_ref().and_then(|owner| {
        let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>().ok()?;
        // SAFETY: a live window of this thread.
        unsafe { interop.RequestVerificationForWindowAsync(owner.0, &message) }.ok()
    });
    let request = match on_window {
        Some(request) => Ok(request),
        // Older builds have no window form; the dialog may open behind.
        None => UserConsentVerifier::RequestVerificationAsync(&message),
    };
    let result = request.and_then(|request| request.get()).ok()?;
    match result {
        UserConsentVerificationResult::Verified => Some(true),
        UserConsentVerificationResult::DeviceNotPresent
        | UserConsentVerificationResult::NotConfiguredForUser
        | UserConsentVerificationResult::DisabledByPolicy => None,
        _ => Some(false),
    }
}

/// The gate, on a thread that may wait for Windows Runtime answers.
fn prove(reason: &str) -> bool {
    let message = format!("LiveCapsule wants to {reason}");
    thread::spawn(move || {
        // SAFETY: balanced below on this thread.
        let runtime = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let proven = hello(&message).unwrap_or_else(|| ask(&message).is_some());
        if runtime.is_ok() {
            // SAFETY: balances the successful initialization above.
            unsafe { RoUninitialize() };
        }
        proven
    })
    .join()
    .unwrap_or(false)
}

fn key() -> Result<Key, VaultError> {
    lock(&OPEN).clone().ok_or(VaultError::Closed)
}

/// Loads the key once `proof` has passed, unless open already.
fn open_after(proof: impl FnOnce() -> Result<(), VaultError>) -> Result<(), VaultError> {
    let _asking = lock(&ASKING);
    if lock(&OPEN).is_some() {
        return Ok(());
    }
    proof()?;
    let key = load_key()?;
    *lock(&OPEN) = Some(key);
    Ok(())
}

impl Vault for System {
    fn is_open(&self) -> bool {
        lock(&OPEN).is_some()
    }

    fn open(&self, reason: &str) -> Result<(), VaultError> {
        open_after(|| prove(reason).then_some(()).ok_or(VaultError::Refused))
    }

    fn reopen(&self) -> Result<(), VaultError> {
        open_after(|| Ok(()))
    }

    fn close(&self) {
        *lock(&OPEN) = None;
    }

    fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>, VaultError> {
        encrypt(&*key()?, bytes)
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Secret, VaultError> {
        decrypt(&*key()?, sealed)
    }

    fn ask_for_password(&self) -> Option<Secret> {
        let _asking = lock(&ASKING);
        ask("Enter the password you sign in to Windows with. A PIN does not work here.")
    }

    fn has_password(&self) -> bool {
        folder().is_ok_and(|folder| folder.join("password").is_file())
    }

    fn save_password(&self, password: &Secret) -> Result<(), VaultError> {
        write_whole("password", &self.seal(password.bytes())?)
    }

    fn password(&self) -> Result<Secret, VaultError> {
        let key = key()?;
        let sealed = std::fs::read(folder()?.join("password"))
            .map_err(|e| other("cannot read the password", e))?;
        decrypt(&key, &sealed)
    }

    fn clear(&self) -> Result<(), VaultError> {
        self.close();
        let folder = folder()?;
        for name in ["password", "password.new", "key", "key.new"] {
            match std::fs::remove_file(folder.join(name)) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(other("cannot delete", error));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

// These touch neither the real key file nor any dialog.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealing_round_trips_and_notices_changes() {
        let key = [7; KEY];
        let sealed = encrypt(&key, b"a password").expect("seals");
        assert_eq!(
            decrypt(&key, &sealed).expect("opens").bytes(),
            b"a password"
        );
        let mut changed = sealed.clone();
        *changed.last_mut().expect("not empty") ^= 1;
        let unreadable =
            |key, sealed: &[u8]| matches!(decrypt(key, sealed), Err(VaultError::Unreadable));
        assert!(unreadable(&key, &changed));
        assert!(unreadable(&[8; KEY], &sealed));
        assert!(unreadable(&key, &sealed[..5]));
    }

    #[test]
    fn dpapi_gives_back_what_it_took() {
        let sealed = protect(b"key").expect("protects");
        assert_eq!(&unprotect(&sealed).expect("unprotects")[..], b"key");
    }
}
