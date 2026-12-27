// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The key in the desktop's keyring, through the Secret Service (GNOME Keyring,
//! KWallet).

use crate::linux_pure::keys::Keyring;
use std::{collections::HashMap, time::Duration};
use zbus::{
    blocking::{connection::Builder, Connection, MessageIterator},
    message::Type,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
    MatchRule,
};
use zeroize::Zeroizing;

const SERVICE: &str = "org.freedesktop.secrets";
const PATH: &str = "/org/freedesktop/secrets";
const INTERFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const ITEM: &str = "org.freedesktop.Secret.Item";
const PROMPT: &str = "org.freedesktop.Secret.Prompt";
const ATTRIBUTES: [(&str, &str); 2] = [("application", "livecapsule"), ("purpose", "face-unlock")];

pub struct Store {
    bus: Connection,
    session: OwnedObjectPath,
}

/// Why the keyring did not do what was asked.
pub fn state(error: &zbus::Error) -> Keyring {
    match error {
        zbus::Error::Failure(reason) if reason == DISMISSED => Keyring::Refused,
        _ => Keyring::Unavailable,
    }
}

const DISMISSED: &str = "dismissed";

impl Store {
    pub fn open() -> zbus::Result<Self> {
        let bus = Builder::session()?
            .method_timeout(Duration::from_secs(20))
            .build()?;
        // Unencrypted: the bytes only cross the user's own session bus.
        let reply = bus.call_method(
            Some(SERVICE),
            PATH,
            Some(INTERFACE),
            "OpenSession",
            &("plain", Value::from("")),
        )?;
        let (_, session): (OwnedValue, OwnedObjectPath) = reply.body().deserialize()?;
        Ok(Self { bus, session })
    }

    /// Our items: those open now, and those behind a locked keyring.
    fn search(&self) -> zbus::Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)> {
        let attributes: HashMap<&str, &str> = ATTRIBUTES.into();
        self.bus
            .call_method(
                Some(SERVICE),
                PATH,
                Some(INTERFACE),
                "SearchItems",
                &attributes,
            )?
            .body()
            .deserialize()
    }

    /// Shows the keyring's own dialog and waits for it.
    fn prompt(&self, prompt: &ObjectPath<'_>) -> zbus::Result<()> {
        if prompt.as_str() == "/" {
            return Ok(());
        }
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(PROMPT)?
            .member("Completed")?
            .path(prompt)?
            .build();
        // Listening before asking, so that the answer cannot be missed.
        let mut answers = MessageIterator::for_match_rule(rule, &self.bus, None)?;
        self.bus
            .call_method(Some(SERVICE), prompt, Some(PROMPT), "Prompt", &"")?;
        let answer = answers
            .next()
            .ok_or_else(|| zbus::Error::Failure("the keyring went away".into()))??;
        let (dismissed, _): (bool, OwnedValue) = answer.body().deserialize()?;
        if dismissed {
            return Err(zbus::Error::Failure(DISMISSED.into()));
        }
        Ok(())
    }

    fn unlock(&self, object: &OwnedObjectPath) -> zbus::Result<()> {
        let reply =
            self.bus
                .call_method(Some(SERVICE), PATH, Some(INTERFACE), "Unlock", &[object])?;
        let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = reply.body().deserialize()?;
        self.prompt(&prompt)
    }

    /// The key, `None` if the keyring holds none.
    pub fn read(&self) -> zbus::Result<Option<Zeroizing<Vec<u8>>>> {
        let (open, locked) = self.search()?;
        let item = match (open.first(), locked.first()) {
            (Some(item), _) => item,
            (None, Some(item)) => {
                self.unlock(item)?;
                item
            }
            (None, None) => return Ok(None),
        };
        let reply =
            self.bus
                .call_method(Some(SERVICE), item, Some(ITEM), "GetSecret", &self.session)?;
        let (_, _, value, _): (OwnedObjectPath, Vec<u8>, Vec<u8>, String) =
            reply.body().deserialize()?;
        Ok(Some(Zeroizing::new(value)))
    }

    pub fn write(&self, key: &[u8]) -> zbus::Result<()> {
        let reply = self.bus.call_method(
            Some(SERVICE),
            PATH,
            Some(INTERFACE),
            "ReadAlias",
            &"default",
        )?;
        let collection: OwnedObjectPath = reply.body().deserialize()?;
        if collection.as_str() == "/" {
            return Err(zbus::Error::Failure("there is no default keyring".into()));
        }
        self.unlock(&collection)?;
        let attributes: HashMap<&str, &str> = ATTRIBUTES.into();
        let properties: HashMap<&str, Value<'_>> = [
            (
                "org.freedesktop.Secret.Item.Label",
                Value::from("LiveCapsule face unlock"),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Value::from(attributes),
            ),
        ]
        .into();
        let secret = (
            &self.session,
            Vec::<u8>::new(),
            key,
            "application/octet-stream",
        );
        let reply = self.bus.call_method(
            Some(SERVICE),
            &collection,
            Some(COLLECTION),
            "CreateItem",
            &(properties, secret, true),
        )?;
        let (_, prompt): (OwnedObjectPath, OwnedObjectPath) = reply.body().deserialize()?;
        self.prompt(&prompt)
    }

    pub fn delete(&self) -> zbus::Result<()> {
        let (open, locked) = self.search()?;
        for item in open.iter().chain(&locked) {
            let reply = self
                .bus
                .call_method(Some(SERVICE), item, Some(ITEM), "Delete", &())?;
            let prompt: OwnedObjectPath = reply.body().deserialize()?;
            self.prompt(&prompt)?;
        }
        Ok(())
    }
}
