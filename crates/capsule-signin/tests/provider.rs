// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Loads the built DLL and walks the provider through its life the way LogonUI
//! does, without registering anything.
//!
//! It runs as whoever runs the tests, not as SYSTEM, and nothing signs in: what
//! LogonUI would do with the credential is not covered.
//!
//! `CAPSULE_SIGNIN_DLL=<path> cargo test -p capsule-signin -- --ignored`

#![cfg(windows)]

#[allow(dead_code)]
#[path = "../src/wire.rs"]
mod wire;

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::core::{s, Interface, Result, GUID, HRESULT, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, E_NOTIMPL, HANDLE, NTSTATUS, PROPERTYKEY, S_OK};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_WRITE_DATA};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, IClassFactory, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::*;
use windows_core::{implement, BOOL};

const LOCAL_PROVIDER: GUID = GUID::from_u128(0xA198529B_730F_4089_B646_A12557F5665E);
const WRONG_PASSWORD: NTSTATUS = NTSTATUS(0xC000_006D_u32 as i32);

type GetClassObject =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnloadNow = unsafe extern "system" fn() -> HRESULT;

fn copy(text: &str) -> Result<PWSTR> {
    // SAFETY: the source is null terminated for the length of the call.
    unsafe { SHStrDupW(&HSTRING::from(text)) }
}

fn taken(text: PWSTR) -> String {
    // SAFETY: a string that was handed over to us.
    unsafe {
        let copy = text.to_string().expect("UTF-16");
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        copy
    }
}

fn own_sid() -> String {
    // SAFETY: our own token, into a buffer whose size is passed along.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).expect("token");
        let mut buffer = [0u64; 32];
        let mut length = 0;
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut length,
        )
        .expect("user");
        CloseHandle(token).expect("close");
        let mut text = PWSTR::null();
        let sid = (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        ConvertSidToStringSidW(sid, &mut text).expect("SID");
        // Freed with the process.
        text.to_string().expect("UTF-16")
    }
}

#[implement(ICredentialProviderUser)]
struct User {
    sid: String,
}

impl ICredentialProviderUser_Impl for User_Impl {
    fn GetSid(&self) -> Result<PWSTR> {
        copy(&self.sid)
    }

    fn GetProviderID(&self) -> Result<GUID> {
        Ok(LOCAL_PROVIDER)
    }

    fn GetStringValue(&self, _key: *const PROPERTYKEY) -> Result<PWSTR> {
        copy(r"RUNNER\nobody")
    }

    fn GetValue(&self, _key: *const PROPERTYKEY) -> Result<PROPVARIANT> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(ICredentialProviderUserArray)]
struct Users(ICredentialProviderUser);

impl ICredentialProviderUserArray_Impl for Users_Impl {
    fn SetProviderFilter(&self, _provider: *const GUID) -> Result<()> {
        Ok(())
    }

    fn GetAccountOptions(&self) -> Result<CREDENTIAL_PROVIDER_ACCOUNT_OPTIONS> {
        Ok(CPAO_NONE)
    }

    fn GetCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetAt(&self, _index: u32) -> Result<ICredentialProviderUser> {
        Ok(self.0.clone())
    }
}

#[implement(ICredentialProviderEvents)]
struct Events(Arc<AtomicUsize>);

impl ICredentialProviderEvents_Impl for Events_Impl {
    fn CredentialsChanged(&self, context: usize) -> Result<()> {
        assert_eq!(context, 42);
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn pipe_name() -> String {
    let mut session = 0;
    // SAFETY: our own process id and a writable out value.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }.expect("session");
    wire::pipe_name(session)
}

fn open_pipe(patience: Duration) -> Option<File> {
    let deadline = Instant::now() + patience;
    loop {
        let opened = OpenOptions::new()
            .access_mode(FILE_GENERIC_READ.0 | FILE_WRITE_DATA.0)
            .open(pipe_name());
        match opened {
            Ok(pipe) => return Some(pipe),
            Err(_) if Instant::now() < deadline => sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
}

fn send(message: &[u8]) -> u8 {
    let mut pipe = open_pipe(Duration::from_secs(5)).expect("the provider serves a pipe");
    pipe.write_all(message).expect("writes");
    let mut reply = [u8::MAX];
    pipe.read_exact(&mut reply).expect("answers");
    reply[0]
}

struct Count {
    count: u32,
    default: u32,
    sign_in: bool,
}

fn count(provider: &ICredentialProvider) -> Count {
    let (mut count, mut default, mut sign_in) = (7, 7, BOOL(7));
    // SAFETY: three writable out values.
    unsafe { provider.GetCredentialCount(&mut count, &mut default, &mut sign_in) }.expect("count");
    Count {
        count,
        default,
        sign_in: sign_in.as_bool(),
    }
}

fn serialize(tile: &ICredentialProviderCredential) -> Option<u32> {
    let mut response = CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE::default();
    let mut serialization = CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION::default();
    let mut text = PWSTR::null();
    let mut icon = CREDENTIAL_PROVIDER_STATUS_ICON::default();
    // SAFETY: four writable out values; the buffer returned is freed here.
    unsafe {
        tile.GetSerialization(&mut response, &mut serialization, &mut text, &mut icon)
            .expect("serializes");
        if response != CPGSR_RETURN_CREDENTIAL_FINISHED {
            assert_eq!(response, CPGSR_NO_CREDENTIAL_NOT_FINISHED);
            return None;
        }
        assert_eq!(
            serialization.clsidCredentialProvider,
            GUID::from_u128(wire::CLSID)
        );
        assert!(!serialization.rgbSerialization.is_null());
        CoTaskMemFree(Some(serialization.rgbSerialization.cast_const().cast()));
        Some(serialization.cbSerialization)
    }
}

#[test]
#[ignore = "needs the built DLL, see above"]
fn the_provider_signs_in_once_and_only_with_a_password() {
    let dll = std::env::var("CAPSULE_SIGNIN_DLL").expect("CAPSULE_SIGNIN_DLL");
    // SAFETY: the DLL under test, its two exports, and their documented types.
    let (get_class, can_unload) = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .expect("COM");
        let module = LoadLibraryW(&HSTRING::from(dll)).expect("loads");
        let get_class = GetProcAddress(module, s!("DllGetClassObject")).expect("export");
        let can_unload = GetProcAddress(module, s!("DllCanUnloadNow")).expect("export");
        (
            std::mem::transmute::<unsafe extern "system" fn() -> isize, GetClassObject>(get_class),
            std::mem::transmute::<unsafe extern "system" fn() -> isize, CanUnloadNow>(can_unload),
        )
    };
    // SAFETY: valid pointers for the three arguments.
    let factory = unsafe {
        let mut object = std::ptr::null_mut();
        get_class(
            &GUID::from_u128(wire::CLSID),
            &IClassFactory::IID,
            &mut object,
        )
        .ok()
        .expect("class object");
        IClassFactory::from_raw(object)
    };
    // SAFETY: an ordinary creation without aggregation.
    let create =
        || -> ICredentialProvider { unsafe { factory.CreateInstance(None) }.expect("provider") };

    // Nothing but an unlock. A logon counts only with a user signed in to the
    // session, which only SYSTEM can tell.
    for scenario in [CPUS_LOGON, CPUS_CREDUI, CPUS_CHANGE_PASSWORD, CPUS_PLAP] {
        // SAFETY: a plain call on a live object.
        let refused = unsafe { create().SetUsageScenario(scenario, 0) };
        assert_eq!(refused.map_err(|e| e.code()), Err(E_NOTIMPL));
    }

    let sid = own_sid();
    let user: ICredentialProviderUser = User { sid: sid.clone() }.into();
    let users: ICredentialProviderUserArray = Users(user).into();
    let changed = Arc::new(AtomicUsize::new(0));
    let events: ICredentialProviderEvents = Events(changed.clone()).into();
    let provider = create();
    // SAFETY: the calls LogonUI makes, on live objects.
    unsafe {
        provider
            .SetUsageScenario(CPUS_UNLOCK_WORKSTATION, 0)
            .expect("unlock");
        provider
            .cast::<ICredentialProviderSetUserArray>()
            .expect("takes users")
            .SetUserArray(&users)
            .expect("users");
        provider.Advise(&events, 42).expect("advise");
        assert_eq!(provider.GetFieldDescriptorCount().expect("fields"), 1);
    }

    // Silent without a password.
    let silent = count(&provider);
    assert_eq!(silent.count, 0);
    assert_eq!(silent.default, CREDENTIAL_PROVIDER_NO_DEFAULT);
    assert!(!silent.sign_in);
    assert_eq!(send(b"garbage"), wire::REFUSED);
    assert_eq!(changed.load(Ordering::SeqCst), 0);
    assert_eq!(count(&provider).count, 0);

    let message = wire::encode(b"not the password").expect("encodes");
    assert_eq!(send(&message), wire::ACCEPTED);
    let deadline = Instant::now() + Duration::from_secs(5);
    while changed.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "LogonUI was not told");
        sleep(Duration::from_millis(20));
    }
    assert_eq!(send(&message), wire::REFUSED);

    let ready = count(&provider);
    assert_eq!((ready.count, ready.default, ready.sign_in), (1, 0, true));
    // SAFETY: the tile the provider just announced.
    let tile = unsafe {
        let tile = provider.GetCredentialAt(0).expect("tile");
        let owner = tile
            .cast::<ICredentialProviderCredential2>()
            .expect("a user's tile")
            .GetUserSid()
            .expect("SID");
        assert_eq!(taken(owner), sid);
        assert!(tile.SetSelected().expect("selected").as_bool());
        tile
    };
    assert!(serialize(&tile).is_some_and(|length| length > 0));
    assert_eq!(serialize(&tile), None);
    assert_eq!(count(&provider).count, 0);

    // Windows says no: that was the only try, even for a new provider.
    let mut text = PWSTR::null();
    let mut icon = CREDENTIAL_PROVIDER_STATUS_ICON::default();
    // SAFETY: two writable out values.
    unsafe {
        tile.ReportResult(WRONG_PASSWORD, NTSTATUS(0), &mut text, &mut icon)
            .expect("reports");
    }
    assert_eq!(send(&message), wire::REFUSED);
    // SAFETY: ends what was advised above.
    unsafe { provider.UnAdvise() }.expect("unadvise");
    assert!(open_pipe(Duration::from_millis(500)).is_none());
    let again = create();
    // SAFETY: as above.
    unsafe {
        again
            .SetUsageScenario(CPUS_UNLOCK_WORKSTATION, 0)
            .expect("unlock");
        again
            .cast::<ICredentialProviderSetUserArray>()
            .expect("takes users")
            .SetUserArray(&users)
            .expect("users");
        again.Advise(&events, 42).expect("advise");
    }
    assert_eq!(send(&message), wire::REFUSED);
    assert_eq!(changed.load(Ordering::SeqCst), 1);
    // SAFETY: as above.
    unsafe { again.UnAdvise() }.expect("unadvise");

    drop((tile, provider, again, factory));
    // SAFETY: the DLL's own export.
    assert_eq!(unsafe { can_unload() }, S_OK);
}
