// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Headphone batteries, which Windows keeps as a property of the Bluetooth
//! device nodes. Read through CfgMgr32, which needs no rights and no COM.

use crate::battery::Target;
use crate::windows_convert::{container_battery, guid_text};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW,
    CM_Locate_DevNodeW, CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT,
    CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_ContainerId, DEVPROPTYPE, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID,
};
use windows::Win32::Foundation::DEVPROPKEY;

/// The percent that Windows' own Bluetooth settings show. Not in any header.
const BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
    pid: 2,
};

/// Hands-free and other classic services, then low energy devices.
const ENUMERATORS: [&str; 4] = ["BTHENUM", "BTHHFENUM", "BTHLE", "BTHLEDEVICE"];

/// `target.id` is the container of the audio endpoint.
pub fn read(target: &Target) -> Option<u8> {
    let nodes: Vec<(String, u8)> = ENUMERATORS
        .iter()
        .flat_map(|enumerator| device_ids(enumerator))
        .filter_map(|id| node_battery(&id))
        .collect();
    container_battery(&target.id, &nodes)
}

/// Instance IDs of the present devices of one enumerator, each NUL terminated.
fn device_ids(enumerator: &str) -> Vec<Vec<u16>> {
    let filter: Vec<u16> = enumerator.encode_utf16().chain([0]).collect();
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut length = 0;
    // SAFETY: `filter` is NUL terminated, and `length` receives one u32.
    let status =
        unsafe { CM_Get_Device_ID_List_SizeW(&mut length, PCWSTR(filter.as_ptr()), flags) };
    if status != CR_SUCCESS {
        return Vec::new();
    }
    let mut list = vec![0u16; length as usize];
    // SAFETY: `filter` is NUL terminated, and the slice carries its own length.
    let status = unsafe { CM_Get_Device_ID_ListW(PCWSTR(filter.as_ptr()), &mut list, flags) };
    // A device that arrived in between makes the list too long; a later look
    // will find it.
    if status != CR_SUCCESS {
        return Vec::new();
    }
    list.split_inclusive(|&unit| unit == 0)
        .filter(|id| id.len() > 1)
        .map(<[u16]>::to_vec)
        .collect()
}

/// The container and battery of a device node that has both.
fn node_battery(id: &[u16]) -> Option<(String, u8)> {
    let mut node = 0;
    // SAFETY: `id` is NUL terminated, as `device_ids` leaves it.
    let status =
        unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) };
    if status != CR_SUCCESS {
        return None;
    }
    let [percent] = property(node, &BATTERY, DEVPROP_TYPE_BYTE)?;
    let container = property(node, &DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID)?;
    Some((guid_text(container), percent))
}

/// A device node property of exactly `N` bytes and the expected type.
fn property<const N: usize>(node: u32, key: &DEVPROPKEY, wanted: DEVPROPTYPE) -> Option<[u8; N]> {
    let mut value = [0u8; N];
    let mut size = N as u32;
    let mut kind = DEVPROPTYPE::default();
    // SAFETY: `value` holds `size` bytes, and the other pointers are live locals.
    let status = unsafe {
        CM_Get_DevNode_PropertyW(node, key, &mut kind, Some(value.as_mut_ptr()), &mut size, 0)
    };
    (status == CR_SUCCESS && kind == wanted && size as usize == N).then_some(value)
}
