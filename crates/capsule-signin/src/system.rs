// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! What the provider asks Windows: who the locked session belongs to, and how a
//! password is wrapped for the sign-in.

use crate::logic::split_qualified;
use std::ffi::c_void;
use windows::core::{Result, PCWSTR, PSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, E_FAIL, E_OUTOFMEMORY, HANDLE, HLOCAL};
use windows::Win32::Security::Authentication::Identity::{
    KerbInteractiveLogon, KerbWorkstationUnlockLogon, LsaConnectUntrusted,
    LsaDeregisterLogonProcess, LsaLookupAuthenticationPackage, KERB_INTERACTIVE_UNLOCK_LOGON,
    LSA_STRING,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::Credentials::{
    CredPackAuthenticationBufferW, CredProtectW, CRED_PACK_ID_PROVIDER_CREDENTIALS,
    CRED_PACK_PROTECTED_CREDENTIALS, CRED_PROTECTION_TYPE,
};
use windows::Win32::Security::{GetTokenInformation, TokenUser, PSID, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Com::{CoTaskMemAlloc, CoTaskMemFree};
use windows::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken};
use zeroize::{Zeroize, Zeroizing};

const SYSTEM_SID: &str = "S-1-5-18";

pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value and closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn session_id() -> Option<u32> {
    let mut session = 0;
    // SAFETY: the current process id and a writable out value.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.ok()?;
    Some(session)
}

/// A string Windows allocated with `CoTaskMemAlloc`, copied and freed.
pub fn take_string(text: PWSTR) -> Vec<u16> {
    if text.is_null() {
        return Vec::new();
    }
    // SAFETY: a null terminated string that the caller handed over to us.
    unsafe {
        let copy = text.as_wide().to_vec();
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        copy
    }
}

fn sid_text(sid: PSID) -> Option<Vec<u16>> {
    let mut text = PWSTR::null();
    // SAFETY: `sid` is a valid SID from a token; `text` is freed below.
    unsafe {
        ConvertSidToStringSidW(sid, &mut text).ok()?;
        let copy = text.as_wide().to_vec();
        LocalFree(Some(HLOCAL(text.0.cast())));
        Some(copy)
    }
}

fn token_sid(token: &Handle) -> Option<Vec<u16>> {
    // A TOKEN_USER and the SID it points to, with the alignment of the former.
    let mut buffer = [0u64; 32];
    let mut length = 0;
    // SAFETY: the buffer's size is passed with it.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut length,
        )
        .ok()?;
        sid_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// The user signed in to this session. `None` before anybody has, which is how
/// a first sign-in is told from an unlock. Only SYSTEM may ask.
pub fn session_user() -> Option<Vec<u16>> {
    let session = session_id()?;
    let mut token = HANDLE::default();
    // SAFETY: a writable handle, closed by `Handle`.
    unsafe { WTSQueryUserToken(session, &mut token) }.ok()?;
    token_sid(&Handle(token))
}

pub fn running_as_system() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: opens our own process token for reading; `Handle` closes it.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    opened.is_ok()
        && token_sid(&Handle(token))
            .is_some_and(|sid| sid.iter().copied().eq(SYSTEM_SID.encode_utf16()))
}

/// What LogonUI is given to sign in with. `bytes` comes from `CoTaskMemAlloc`
/// and belongs to the caller.
pub struct Packed {
    pub package: u32,
    pub bytes: *mut u8,
    pub length: u32,
}

fn negotiate_package() -> Result<u32> {
    let mut lsa = HANDLE::default();
    let mut name = *b"Negotiate";
    let name = LSA_STRING {
        Length: name.len() as u16,
        MaximumLength: name.len() as u16,
        Buffer: PSTR(name.as_mut_ptr()),
    };
    let mut package = 0;
    // SAFETY: `name` and its buffer outlive the call, and the connection is
    // closed before returning.
    unsafe {
        LsaConnectUntrusted(&mut lsa).ok()?;
        let status = LsaLookupAuthenticationPackage(lsa, &name, &mut package);
        let _ = LsaDeregisterLogonProcess(lsa);
        status.ok()?;
    }
    Ok(package)
}

/// Encrypts the password for the trip to the authentication package.
fn protect(password: &[u16]) -> Result<Zeroizing<Vec<u16>>> {
    let mut plain = Zeroizing::new(Vec::with_capacity(password.len() + 1));
    plain.extend_from_slice(password);
    plain.push(0);
    let mut kind = CRED_PROTECTION_TYPE::default();
    let mut length = 0;
    // SAFETY: a first call for the size only, which is expected to fail.
    unsafe {
        let _ = CredProtectW(false, &plain, PWSTR::null(), &mut length, Some(&mut kind));
    }
    if length == 0 {
        return Err(E_FAIL.into());
    }
    let mut out = Zeroizing::new(vec![0u16; length as usize]);
    // SAFETY: `out` holds the `length` characters that were asked for.
    unsafe {
        CredProtectW(
            false,
            &plain,
            PWSTR(out.as_mut_ptr()),
            &mut length,
            Some(&mut kind),
        )?;
    }
    Ok(out)
}

fn allocate(length: usize) -> Result<*mut u8> {
    // SAFETY: a plain allocation, checked before use.
    let bytes = unsafe { CoTaskMemAlloc(length) }.cast::<u8>();
    if bytes.is_null() {
        return Err(E_OUTOFMEMORY.into());
    }
    Ok(bytes)
}

/// A local or domain account: `KERB_INTERACTIVE_UNLOCK_LOGON` with its strings
/// behind it, their pointers written as offsets.
fn pack_kerberos(domain: &[u16], user: &[u16], password: &[u16], unlock: bool) -> Result<Packed> {
    let texts = [domain, user, password];
    let head = size_of::<KERB_INTERACTIVE_UNLOCK_LOGON>();
    let length = head + texts.iter().map(|text| text.len() * 2).sum::<usize>();
    if texts
        .iter()
        .any(|text| text.len() > usize::from(u16::MAX) / 2)
    {
        return Err(E_FAIL.into());
    }
    let package = negotiate_package()?;

    let mut logon = KERB_INTERACTIVE_UNLOCK_LOGON::default();
    logon.Logon.MessageType = if unlock {
        KerbWorkstationUnlockLogon
    } else {
        KerbInteractiveLogon
    };
    let bytes = allocate(length)?;
    let mut at = head;
    let targets = [
        &mut logon.Logon.LogonDomainName,
        &mut logon.Logon.UserName,
        &mut logon.Logon.Password,
    ];
    for (target, text) in targets.into_iter().zip(texts) {
        let size = text.len() * 2;
        target.Length = size as u16;
        target.MaximumLength = size as u16;
        target.Buffer = PWSTR(at as *mut u16);
        // SAFETY: `at + size` stays within the `length` bytes allocated above.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr().cast::<u8>(), bytes.add(at), size) };
        at += size;
    }
    // SAFETY: the allocation is at least as long as the structure.
    unsafe { std::ptr::write_unaligned(bytes.cast(), logon) };
    Ok(Packed {
        package,
        bytes,
        length: length as u32,
    })
}

/// A Microsoft account, packed the way the credential dialogs do it.
fn pack_online(name: &[u16], password: &[u16]) -> Result<Packed> {
    let mut name = name.to_vec();
    name.push(0);
    let package = negotiate_package()?;
    let mut length = 0;
    let (name, secret) = (PCWSTR(name.as_ptr()), PCWSTR(password.as_ptr()));
    let flags = CRED_PACK_PROTECTED_CREDENTIALS | CRED_PACK_ID_PROVIDER_CREDENTIALS;
    // SAFETY: both strings are null terminated; this call only asks the size.
    unsafe {
        let _ = CredPackAuthenticationBufferW(flags, name, secret, None, &mut length);
    }
    if length == 0 {
        return Err(E_FAIL.into());
    }
    let bytes = allocate(length as usize)?;
    // SAFETY: `bytes` holds the `length` bytes that were asked for.
    let packed =
        unsafe { CredPackAuthenticationBufferW(flags, name, secret, Some(bytes), &mut length) };
    if let Err(error) = packed {
        // SAFETY: the allocation above, not yet handed to anyone.
        unsafe {
            std::slice::from_raw_parts_mut(bytes, length as usize).zeroize();
            CoTaskMemFree(Some(bytes.cast_const().cast::<c_void>()));
        }
        return Err(error);
    }
    Ok(Packed {
        package,
        bytes,
        length,
    })
}

/// `password` has no terminator. `local` is false for a Microsoft account.
pub fn pack(qualified: &[u16], password: &[u16], local: bool, unlock: bool) -> Result<Packed> {
    // Always null terminated once protected.
    let protected = protect(password)?;
    let length = protected
        .iter()
        .position(|&c| c == 0)
        .ok_or(windows::core::Error::from(E_FAIL))?;
    if local {
        let (domain, user) = split_qualified(qualified);
        pack_kerberos(domain, user, &protected[..length], unlock)
    } else {
        pack_online(qualified, &protected[..=length])
    }
}
