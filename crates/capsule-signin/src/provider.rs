// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The provider and its one tile, as LogonUI sees them.

use crate::com::{guard, lock, Alive};
use crate::logic::{pick_user, Gate};
use crate::pipe::Server;
use crate::system;
use crate::wire;
use std::sync::Mutex;
use std::time::Instant;
use windows::core::{Error, Ref, Result, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    E_INVALIDARG, E_NOTIMPL, E_POINTER, E_UNEXPECTED, NTSTATUS, PROPERTYKEY,
};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Com::{CoTaskMemAlloc, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    ICredentialProvider, ICredentialProviderCredential, ICredentialProviderCredential2,
    ICredentialProviderCredential2_Impl, ICredentialProviderCredentialEvents,
    ICredentialProviderCredential_Impl, ICredentialProviderEvents, ICredentialProviderSetUserArray,
    ICredentialProviderSetUserArray_Impl, ICredentialProviderUser, ICredentialProviderUserArray,
    ICredentialProvider_Impl, SHStrDupW, CPFIS_NONE, CPFS_DISPLAY_IN_BOTH, CPFT_LARGE_TEXT,
    CPGSR_NO_CREDENTIAL_NOT_FINISHED, CPGSR_RETURN_CREDENTIAL_FINISHED, CPSI_NONE, CPUS_LOGON,
    CPUS_UNLOCK_WORKSTATION, CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
    CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR, CREDENTIAL_PROVIDER_FIELD_INTERACTIVE_STATE,
    CREDENTIAL_PROVIDER_FIELD_STATE, CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE,
    CREDENTIAL_PROVIDER_NO_DEFAULT, CREDENTIAL_PROVIDER_STATUS_ICON,
    CREDENTIAL_PROVIDER_USAGE_SCENARIO,
};
use windows_core::{implement, BOOL};

/// One for the whole process, so that LogonUI cannot get a second try by
/// making a new provider.
static GATE: Mutex<Gate> = Mutex::new(Gate::new());

const LABEL: &str = "LiveCapsule face unlock";
/// `PKEY_Identity_QualifiedUserName`.
const USER_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xDA520E51_F4E9_4739_AC82_02E0A95C9030),
    pid: 100,
};
/// `Identity_LocalUserProvider`: local and domain accounts.
const LOCAL_PROVIDER: GUID = GUID::from_u128(0xA198529B_730F_4089_B646_A12557F5665E);

#[derive(Clone)]
struct User {
    sid: Vec<u16>,
    qualified: Vec<u16>,
    local: bool,
}

/// What the provider and its tile both know.
#[derive(Clone)]
struct Chosen {
    user: User,
    unlock_scenario: bool,
}

#[derive(Default)]
struct State {
    scenario: Option<CREDENTIAL_PROVIDER_USAGE_SCENARIO>,
    user: Option<User>,
    tile: Option<ICredentialProviderCredential>,
    server: Option<Server>,
}

#[implement(ICredentialProvider, ICredentialProviderSetUserArray)]
pub struct Provider {
    state: Mutex<State>,
    _alive: Alive,
}

impl Provider {
    pub fn new() -> Self {
        Self {
            state: Mutex::default(),
            _alive: Alive::new(),
        }
    }
}

/// Only an unlock. Windows 10 and newer usually call a locked screen a logon,
/// so that counts too, but only in a session that somebody is signed in to: a
/// first sign-in has no user yet.
fn serves(scenario: CREDENTIAL_PROVIDER_USAGE_SCENARIO) -> bool {
    scenario == CPUS_UNLOCK_WORKSTATION
        || (scenario == CPUS_LOGON && system::session_user().is_some())
}

/// The LogonUI side of the events, carried to the pipe's thread.
struct Events(ICredentialProviderEvents, usize);

// SAFETY: LogonUI takes `CredentialsChanged` from other threads; providers that
// wait for hardware raise it from theirs. The object is only used for that.
unsafe impl Send for Events {}

impl Events {
    fn changed(&self) {
        // SAFETY: the interface is kept alive by this reference.
        let _ = unsafe { self.0.CredentialsChanged(self.1) };
    }
}

fn read_user(user: &ICredentialProviderUser) -> Option<User> {
    // SAFETY: a live user object from LogonUI; each string is freed by
    // `take_string`.
    unsafe {
        let sid = system::take_string(user.GetSid().ok()?);
        let qualified = system::take_string(user.GetStringValue(&USER_NAME).ok()?);
        let local = user.GetProviderID().ok()? == LOCAL_PROVIDER;
        (!sid.is_empty() && !qualified.is_empty()).then_some(User {
            sid,
            qualified,
            local,
        })
    }
}

fn session_user_of(users: &ICredentialProviderUserArray) -> Option<User> {
    // SAFETY: a live array from LogonUI, indexed below its own count.
    let users: Vec<User> = unsafe {
        let count = users.GetCount().ok()?;
        (0..count)
            .filter_map(|i| read_user(&users.GetAt(i).ok()?))
            .collect()
    };
    let sids: Vec<Vec<u16>> = users.iter().map(|user| user.sid.clone()).collect();
    let at = pick_user(&sids, system::session_user().as_deref())?;
    users.into_iter().nth(at)
}

impl ICredentialProviderSetUserArray_Impl for Provider_Impl {
    fn SetUserArray(&self, users: Ref<ICredentialProviderUserArray>) -> Result<()> {
        guard(|| {
            let user = session_user_of(users.ok()?);
            let mut state = lock(&self.state);
            state.user = user;
            state.tile = None;
            Ok(())
        })
    }
}

impl ICredentialProvider_Impl for Provider_Impl {
    fn SetUsageScenario(
        &self,
        scenario: CREDENTIAL_PROVIDER_USAGE_SCENARIO,
        _flags: u32,
    ) -> Result<()> {
        guard(|| {
            if !serves(scenario) {
                return Err(E_NOTIMPL.into());
            }
            lock(&self.state).scenario = Some(scenario);
            Ok(())
        })
    }

    fn SetSerialization(
        &self,
        _serialization: *const CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Advise(&self, events: Ref<ICredentialProviderEvents>, context: usize) -> Result<()> {
        guard(|| {
            let events = Events(events.ok()?.clone(), context);
            let user = {
                let state = lock(&self.state);
                if state.scenario.is_none() {
                    return Ok(());
                }
                state.user.as_ref().map(|user| user.sid.clone())
            };
            // Without knowing whose screen this is, stay silent.
            let Some(user) = user else {
                return Ok(());
            };
            let server = Server::start(user, &GATE, Box::new(move || events.changed()));
            let old = std::mem::replace(&mut lock(&self.state).server, server);
            drop(old);
            Ok(())
        })
    }

    fn UnAdvise(&self) -> Result<()> {
        guard(|| {
            // Dropped outside the lock, which its thread may be waiting for.
            let server = lock(&self.state).server.take();
            drop(server);
            lock(&GATE).forget();
            Ok(())
        })
    }

    fn GetFieldDescriptorCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetFieldDescriptorAt(
        &self,
        index: u32,
    ) -> Result<*mut CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR> {
        guard(|| {
            if index != 0 {
                return Err(E_INVALIDARG.into());
            }
            let label = copy(LABEL)?;
            // SAFETY: LogonUI frees both the descriptor and its label.
            unsafe {
                let field = CoTaskMemAlloc(size_of::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>())
                    .cast::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>();
                if field.is_null() {
                    CoTaskMemFree(Some(label.0.cast_const().cast()));
                    return Err(E_UNEXPECTED.into());
                }
                field.write(CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR {
                    dwFieldID: 0,
                    cpft: CPFT_LARGE_TEXT,
                    pszLabel: label,
                    guidFieldType: GUID::zeroed(),
                });
                Ok(field)
            }
        })
    }

    fn GetCredentialCount(
        &self,
        count: *mut u32,
        default: *mut u32,
        sign_in: *mut BOOL,
    ) -> Result<()> {
        guard(|| {
            if count.is_null() || default.is_null() || sign_in.is_null() {
                return Err(E_POINTER.into());
            }
            // There is a tile only while there is a password to sign in with.
            let ready =
                lock(&self.state).user.is_some() && lock(&GATE).has_password(Instant::now());
            // SAFETY: checked for null; LogonUI owns all three.
            unsafe {
                *count = u32::from(ready);
                *default = if ready {
                    0
                } else {
                    CREDENTIAL_PROVIDER_NO_DEFAULT
                };
                *sign_in = ready.into();
            }
            Ok(())
        })
    }

    fn GetCredentialAt(&self, index: u32) -> Result<ICredentialProviderCredential> {
        guard(|| {
            let mut state = lock(&self.state);
            let (Some(scenario), Some(user), 0) = (state.scenario, state.user.clone(), index)
            else {
                return Err(E_INVALIDARG.into());
            };
            let tile = state.tile.get_or_insert_with(|| {
                let chosen = Chosen {
                    user,
                    unlock_scenario: scenario == CPUS_UNLOCK_WORKSTATION,
                };
                let tile: ICredentialProviderCredential2 = Tile {
                    chosen,
                    _alive: Alive::new(),
                }
                .into();
                tile.into()
            });
            Ok(tile.clone())
        })
    }
}

#[implement(ICredentialProviderCredential2, ICredentialProviderCredential)]
struct Tile {
    chosen: Chosen,
    _alive: Alive,
}

/// A copy that LogonUI frees.
fn copy(text: &str) -> Result<PWSTR> {
    // SAFETY: the source is null terminated for the length of the call.
    unsafe { SHStrDupW(&HSTRING::from(text)) }
}

impl ICredentialProviderCredential_Impl for Tile_Impl {
    fn Advise(&self, _events: Ref<ICredentialProviderCredentialEvents>) -> Result<()> {
        Ok(())
    }

    fn UnAdvise(&self) -> Result<()> {
        Ok(())
    }

    fn SetSelected(&self) -> Result<BOOL> {
        guard(|| Ok(lock(&GATE).has_password(Instant::now()).into()))
    }

    fn SetDeselected(&self) -> Result<()> {
        Ok(())
    }

    fn GetFieldState(
        &self,
        field: u32,
        state: *mut CREDENTIAL_PROVIDER_FIELD_STATE,
        interactive: *mut CREDENTIAL_PROVIDER_FIELD_INTERACTIVE_STATE,
    ) -> Result<()> {
        guard(|| {
            if field != 0 {
                return Err(E_INVALIDARG.into());
            }
            if state.is_null() || interactive.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: checked for null; LogonUI owns both.
            unsafe {
                *state = CPFS_DISPLAY_IN_BOTH;
                *interactive = CPFIS_NONE;
            }
            Ok(())
        })
    }

    fn GetStringValue(&self, field: u32) -> Result<PWSTR> {
        guard(|| match field {
            0 => copy(LABEL),
            _ => Err(E_INVALIDARG.into()),
        })
    }

    fn GetBitmapValue(&self, _field: u32) -> Result<HBITMAP> {
        Err(E_NOTIMPL.into())
    }

    fn GetCheckboxValue(&self, _field: u32, _checked: *mut BOOL, _label: *mut PWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSubmitButtonValue(&self, _field: u32) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }

    fn GetComboBoxValueCount(
        &self,
        _field: u32,
        _count: *mut u32,
        _selected: *mut u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetComboBoxValueAt(&self, _field: u32, _item: u32) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn SetStringValue(&self, _field: u32, _value: &PCWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetCheckboxValue(&self, _field: u32, _checked: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetComboBoxSelectedValue(&self, _field: u32, _selected: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn CommandLinkClicked(&self, _field: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSerialization(
        &self,
        response: *mut CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE,
        serialization: *mut CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
        status_text: *mut PWSTR,
        status_icon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        guard(|| {
            if response.is_null()
                || serialization.is_null()
                || status_text.is_null()
                || status_icon.is_null()
            {
                return Err(E_POINTER.into());
            }
            // SAFETY: checked for null; LogonUI owns them.
            unsafe {
                *response = CPGSR_NO_CREDENTIAL_NOT_FINISHED;
                *status_text = PWSTR::null();
                *status_icon = CPSI_NONE;
            }
            // Taken before packing: whatever happens next, it is not sent twice.
            let Some(password) = lock(&GATE).take(Instant::now()) else {
                return Ok(());
            };
            let chosen = &self.chosen;
            let packed = system::pack(
                &chosen.user.qualified,
                &password,
                chosen.user.local,
                chosen.unlock_scenario,
            )?;
            // SAFETY: as above. The buffer is LogonUI's to free.
            unsafe {
                serialization.write(CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION {
                    ulAuthenticationPackage: packed.package,
                    clsidCredentialProvider: GUID::from_u128(wire::CLSID),
                    cbSerialization: packed.length,
                    rgbSerialization: packed.bytes,
                });
                *response = CPGSR_RETURN_CREDENTIAL_FINISHED;
            }
            Ok(())
        })
    }

    fn ReportResult(
        &self,
        status: NTSTATUS,
        _substatus: NTSTATUS,
        status_text: *mut PWSTR,
        status_icon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        guard(|| {
            lock(&GATE).report(status.is_ok());
            // Windows' own message says what was wrong.
            if !status_text.is_null() && !status_icon.is_null() {
                // SAFETY: checked for null; LogonUI owns both.
                unsafe {
                    *status_text = PWSTR::null();
                    *status_icon = CPSI_NONE;
                }
            }
            Ok(())
        })
    }
}

impl ICredentialProviderCredential2_Impl for Tile_Impl {
    fn GetUserSid(&self) -> Result<PWSTR> {
        guard(|| {
            let sid =
                String::from_utf16(&self.chosen.user.sid).map_err(|_| Error::from(E_UNEXPECTED))?;
            copy(&sid)
        })
    }
}
