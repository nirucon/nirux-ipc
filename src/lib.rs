//! Versioned X11 root-window state with a live, observable owner.
//!
//! Readers must watch both the root property and the returned owner window.
//! When either changes or the owner is destroyed, read the state again.

use std::error::Error;
use x11rb::{
    connection::Connection,
    protocol::xproto::{
        Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, CreateWindowAux, EventMask,
        Window, WindowClass,
    },
    wrapper::ConnectionExt as _,
    CURRENT_TIME, NONE,
};

pub const DND: &str = "DND";
const MAX_PAYLOAD: usize = 4096;
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// A value verified against its live X11 selection owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fresh {
    pub owner: Window,
    pub payload: String,
}

fn names(key: &str) -> Result<(String, String)> {
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err("invalid NIRUX state key".into());
    }
    Ok((format!("_NIRUX_{key}"), format!("_NIRUX_{key}_OWNER")))
}

fn atom<C: Connection>(conn: &C, name: &str) -> Result<Atom> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

fn parse(value: &[u8]) -> Option<Fresh> {
    let value = std::str::from_utf8(value).ok()?;
    let mut parts = value.splitn(3, ';');
    if parts.next()? != "v1" {
        return None;
    }
    let owner = parts.next()?.parse::<Window>().ok()?;
    let payload = parts.next()?;
    if owner == NONE || payload.len() > MAX_PAYLOAD {
        return None;
    }
    Some(Fresh {
        owner,
        payload: payload.to_owned(),
    })
}

/// Owns one key; keep this value alive for as long as the state is valid.
pub struct Publisher<'a, C: Connection> {
    conn: &'a C,
    root: Window,
    owner: Window,
    property: Atom,
    selection: Atom,
    utf8: Atom,
    last: Option<String>,
}

impl<'a, C: Connection> Publisher<'a, C> {
    pub fn new(conn: &'a C, root: Window, key: &str) -> Result<Self> {
        let (property_name, selection_name) = names(key)?;
        let property = atom(conn, &property_name)?;
        let selection = atom(conn, &selection_name)?;
        let utf8 = atom(conn, "UTF8_STRING")?;
        let owner = conn.generate_id()?;
        conn.create_window(
            0,
            owner,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )?
        .check()?;
        // The server grab makes checking and acquiring ownership atomic between
        // competing publishers. A disconnected client automatically releases it.
        conn.grab_server()?.check()?;
        let acquired = (|| -> Result<bool> {
            if conn.get_selection_owner(selection)?.reply()?.owner != NONE {
                return Ok(false);
            }
            conn.set_selection_owner(owner, selection, CURRENT_TIME)?
                .check()?;
            Ok(conn.get_selection_owner(selection)?.reply()?.owner == owner)
        })();
        conn.ungrab_server()?.check()?;
        match acquired {
            Ok(true) => Ok(Self {
                conn,
                root,
                owner,
                property,
                selection,
                utf8,
                last: None,
            }),
            other => {
                let _ = conn.destroy_window(owner);
                match other {
                    Err(e) => Err(e),
                    _ => Err("state key already owned".into()),
                }
            }
        }
    }

    /// Publish only changes; an empty payload is valid.
    pub fn publish(&mut self, payload: &str) -> Result<()> {
        if payload.len() > MAX_PAYLOAD {
            return Err("NIRUX state payload too large".into());
        }
        self.conn.grab_server()?.check()?;
        let result = (|| -> Result<()> {
            if self
                .conn
                .get_selection_owner(self.selection)?
                .reply()?
                .owner
                != self.owner
            {
                return Err("NIRUX state ownership lost".into());
            }
            if self.last.as_deref() != Some(payload) {
                let value = format!("v1;{};{}", self.owner, payload);
                self.conn
                    .change_property8(
                        x11rb::protocol::xproto::PropMode::REPLACE,
                        self.root,
                        self.property,
                        self.utf8,
                        value.as_bytes(),
                    )?
                    .check()?;
                self.last = Some(payload.to_owned());
            }
            Ok(())
        })();
        self.conn.ungrab_server()?.check()?;
        result
    }
}

impl<C: Connection> Drop for Publisher<'_, C> {
    fn drop(&mut self) {
        // Serialize cleanup with new publishers, so an old owner cannot delete
        // a replacement owner's freshly published property.
        if self
            .conn
            .grab_server()
            .ok()
            .and_then(|c| c.check().ok())
            .is_some()
        {
            if self
                .conn
                .get_selection_owner(self.selection)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.owner)
                == Some(self.owner)
            {
                let _ = self.conn.delete_property(self.root, self.property);
                let _ = self
                    .conn
                    .set_selection_owner(NONE, self.selection, CURRENT_TIME);
            }
            let _ = self.conn.ungrab_server();
        }
        let _ = self.conn.destroy_window(self.owner);
        let _ = self.conn.flush();
    }
}

/// Read fresh state and subscribe to destruction of its owner on this connection.
/// The caller must also subscribe to PropertyChange on the root window.
pub fn read<C: Connection>(conn: &C, root: Window, key: &str) -> Result<Option<Fresh>> {
    let (property_name, selection_name) = names(key)?;
    let property = atom(conn, &property_name)?;
    let selection = atom(conn, &selection_name)?;
    let utf8 = atom(conn, "UTF8_STRING")?;
    let reply = conn
        .get_property(
            false,
            root,
            property,
            AtomEnum::ANY,
            0,
            (MAX_PAYLOAD + 32).div_ceil(4) as u32,
        )?
        .reply()?;
    if reply.type_ != utf8 || reply.format != 8 || reply.bytes_after != 0 {
        return Ok(None);
    }
    let Some(value) = parse(&reply.value) else {
        return Ok(None);
    };
    if conn.get_selection_owner(selection)?.reply()?.owner != value.owner {
        return Ok(None);
    }
    let Ok(attributes) = conn.get_window_attributes(value.owner)?.reply() else {
        return Ok(None);
    };
    if conn
        .change_window_attributes(
            value.owner,
            &ChangeWindowAttributesAux::new()
                .event_mask(attributes.your_event_mask | EventMask::STRUCTURE_NOTIFY),
        )?
        .check()
        .is_err()
    {
        return Ok(None);
    }
    // Verify again after subscribing, closing the read/subscribe race.
    if conn.get_selection_owner(selection)?.reply()?.owner != value.owner {
        return Ok(None);
    }
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_keys_and_versioned_payloads() {
        assert!(names("DND").is_ok());
        assert!(names("bad;key").is_err());
        assert_eq!(
            parse(b"v1;123;on;extra"),
            Some(Fresh {
                owner: 123,
                payload: "on;extra".into()
            })
        );
        for input in [
            b"v2;123;on".as_slice(),
            b"v1;0;on",
            b"v1;abc;on",
            b"v1;123",
            b"\xff",
        ] {
            assert_eq!(parse(input), None);
        }
    }
}
